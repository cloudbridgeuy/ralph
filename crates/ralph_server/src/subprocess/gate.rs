use crate::config::confirm_answer;
use ralph_core::chat_denied::Denied;
use ralph_core::worker::{
    encode_summary_detail, extract_summary_detail, gate_options, permission_card,
    permission_response, sanitize_inline, split_summary_detail, BlockedContent, CardContext,
    Choice, Classes, ClaudePermission, Grants, PermissionCard, PermissionMode, Refusal,
};
use std::fmt;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

pub type AskPush = Arc<dyn Fn(&BlockedContent) -> bool + Send + Sync>;
pub type AskFormat = Arc<dyn Fn(&PermissionCard) -> String + Send + Sync>;

#[derive(Clone, Default)]
enum Notify {
    #[default]
    Stdout,
    Push(AskPush),
}

impl fmt::Debug for Notify {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Notify::Stdout => f.write_str("Stdout"),
            Notify::Push(_) => f.write_str("Push"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Chunk {
    stream: Stream,
    text: String,
}

#[derive(Debug, Default)]
pub(super) struct Held {
    chunks: Vec<Chunk>,
}

impl Held {
    pub(super) fn push(&mut self, stream: Stream, text: &str) {
        self.chunks.push(Chunk {
            stream,
            text: text.to_string(),
        });
    }

    pub(super) fn take(&mut self) -> Vec<Chunk> {
        std::mem::take(&mut self.chunks)
    }
}

#[derive(Default)]
struct GateState {
    paused: bool,
    settled: bool,
    held: Held,
    listening: bool,
    tty: bool,
    format: Option<AskFormat>,
    permissions: Vec<PendingPermission>,
    denied: Vec<Denied>,
    grants: Grants,
    notify: Notify,
}

impl fmt::Debug for GateState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GateState")
            .field("paused", &self.paused)
            .field("settled", &self.settled)
            .field("listening", &self.listening)
            .field("tty", &self.tty)
            .field("permissions", &self.permissions.len())
            .finish()
    }
}

#[derive(Debug)]
struct PendingPermission {
    shown: BlockedContent,
    ask: ClaudePermission,
    missing: Classes,
    answer: Option<Result<Choice, Refusal>>,
}

#[derive(Debug)]
pub enum Outcome {
    Refused(String),
    Answered { choice: Choice, classes: Classes },
}

impl Outcome {
    pub fn report(self, store_dir: &Path) -> String {
        match self {
            Outcome::Refused(message) => message,
            Outcome::Answered { choice, classes } => confirm_answer(store_dir, choice, classes),
        }
    }
}

const NO_MATCH: &str = "No matching main chat permission request.";

fn invalid_option(pending: &PendingPermission) -> Outcome {
    let options = pending
        .shown
        .options
        .iter()
        .map(|option| option.option_id.as_str())
        .collect::<Vec<_>>()
        .join("|");
    Outcome::Refused(format!("Invalid option. Use {options}."))
}

fn apply(state: &mut GateState, index: usize, choice: Choice) -> Outcome {
    let Some(pending) = state.permissions.get_mut(index) else {
        return Outcome::Refused(NO_MATCH.into());
    };
    if !pending
        .shown
        .options
        .iter()
        .any(|option| option.option_id == choice.option_id())
    {
        return invalid_option(pending);
    }
    let classes = pending.missing;
    pending.answer = Some(Ok(choice));
    if choice == Choice::Deny {
        state.denied.push(Denied {
            tool: pending.shown.tool.clone(),
            summary: split_summary_detail(&pending.shown.summary).0.to_string(),
        });
    }
    if choice == Choice::AllowAlways {
        state.grants = state.grants.union(classes.into());
    }
    Outcome::Answered { choice, classes }
}

#[derive(Debug, Default)]
pub struct OutputGate {
    state: Mutex<GateState>,
    mode: PermissionMode,
}

pub(super) fn write_direct(stream: Stream, text: &str) {
    match stream {
        Stream::Stdout => {
            let mut out = io::stdout();
            let _ = out.write_all(text.as_bytes());
            let _ = out.flush();
        }
        Stream::Stderr => {
            let mut err = io::stderr();
            let _ = err.write_all(text.as_bytes());
            let _ = err.flush();
        }
    }
}

pub fn write_to(gate: Option<&OutputGate>, stream: Stream, text: &str) {
    match gate {
        Some(gate) => gate.write(stream, text),
        None => write_direct(stream, text),
    }
}

fn emit(chunk: &Chunk) {
    write_direct(chunk.stream, &chunk.text);
}

impl OutputGate {
    pub fn new() -> OutputGate {
        OutputGate::default()
    }

    pub fn with_grants(grants: Grants) -> OutputGate {
        OutputGate {
            state: Mutex::new(GateState {
                grants,
                ..GateState::default()
            }),
            mode: PermissionMode::Ask,
        }
    }

    pub fn pushing(grants: Grants, push: AskPush) -> OutputGate {
        OutputGate {
            state: Mutex::new(GateState {
                grants,
                listening: true,
                notify: Notify::Push(push),
                ..GateState::default()
            }),
            mode: PermissionMode::Ask,
        }
    }

    pub fn with_mode(mut self, mode: PermissionMode) -> Self {
        self.mode = mode;
        self
    }

    pub(super) fn mode(&self) -> PermissionMode {
        self.mode
    }

    pub(crate) fn grants(&self) -> Grants {
        self.lock().grants
    }

    pub fn set_display(&self, tty: bool, format: AskFormat) {
        let mut state = self.lock();
        state.tty = tty;
        state.format = Some(format);
    }

    pub fn listen(&self, active: bool) {
        let mut state = self.lock();
        state.listening = active;
        if !active {
            for pending in &mut state.permissions {
                pending.answer = Some(Err(Refusal::ListenerStopped));
            }
        }
    }

    pub fn request_permission(&self, ask: ClaudePermission, missing: Classes) -> bool {
        self.enqueue(ask, Some(missing)).is_ok()
    }

    pub(crate) fn enqueue(
        &self,
        ask: ClaudePermission,
        missing: Option<Classes>,
    ) -> Result<(), Refusal> {
        let mut state = self.lock();
        if !state.listening {
            return Err(Refusal::NotListening);
        }
        let mut bytes = [0u8; 16];
        if getrandom::fill(&mut bytes).is_err() {
            return Err(Refusal::Unavailable);
        }
        let token = bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let (headline, detail) =
            extract_summary_detail(&ask.content.tool, &ask.content.summary, &ask.input);
        let mut content = ask.content.clone();
        content.request_id = token.clone();
        content.tool = sanitize_inline(&content.tool);
        content.summary = encode_summary_detail(&headline, detail.as_deref());
        if let Some(missing) = missing {
            content.options = gate_options(missing);
        }
        let missing = missing.unwrap_or_default();
        let show_fallback = !state.tty || state.permissions.iter().any(|p| p.answer.is_none());
        let card = permission_card(
            &content,
            &CardContext {
                thread: None,
                worker: "@chat",
                missing,
                show_fallback,
            },
        );
        let rendered = state
            .format
            .as_ref()
            .map_or_else(|| card.plain(), |format| format(&card));
        let notice = format!("\n{rendered}\n");
        state.permissions.push(PendingPermission {
            shown: content.clone(),
            ask,
            missing,
            answer: None,
        });
        match state.notify.clone() {
            Notify::Stdout => {
                if state.paused {
                    state.held.push(Stream::Stdout, &notice);
                } else {
                    write_direct(Stream::Stdout, &notice);
                }
                Ok(())
            }
            Notify::Push(push) => {
                drop(state);
                if push(&content) {
                    Ok(())
                } else {
                    self.lock()
                        .permissions
                        .retain(|p| p.shown.request_id != token);
                    Err(Refusal::NoClient)
                }
            }
        }
    }

    pub fn answer_permission(&self, token: &str, option: &str) -> Outcome {
        let state = &mut *self.lock();
        let index = state
            .permissions
            .iter()
            .position(|p| state.listening && p.shown.request_id == token && p.answer.is_none());
        match (index, Choice::from_option(option)) {
            (None, _) => Outcome::Refused(NO_MATCH.into()),
            (Some(index), None) => invalid_option(&state.permissions[index]),
            (Some(index), Some(choice)) => apply(state, index, choice),
        }
    }

    pub fn held(&self) -> Vec<BlockedContent> {
        let state = self.lock();
        let pushing = state.listening && matches!(state.notify, Notify::Push(_));
        state
            .permissions
            .iter()
            .filter(|p| pushing && p.answer.is_none())
            .map(|p| p.shown.clone())
            .collect()
    }

    pub fn pending_missing(&self) -> Option<Classes> {
        let state = self.lock();
        state
            .permissions
            .iter()
            .find(|p| state.listening && p.answer.is_none())
            .map(|p| p.missing)
    }

    pub fn answer_oldest(&self, choice: Choice) -> Option<Outcome> {
        let state = &mut *self.lock();
        let index = state
            .permissions
            .iter()
            .position(|p| state.listening && p.answer.is_none())?;
        Some(apply(state, index, choice))
    }

    pub fn take_denied(&self) -> Vec<Denied> {
        std::mem::take(&mut self.lock().denied)
    }

    fn take_result(&self, deny: bool) -> Option<(ClaudePermission, Result<Choice, Refusal>)> {
        let mut state = self.lock();
        let position = state
            .permissions
            .iter()
            .position(|p| deny || p.answer.is_some())?;
        let pending = state.permissions.remove(position);
        let answer = if deny {
            Err(Refusal::Interrupted)
        } else {
            pending.answer.unwrap_or(Err(Refusal::ListenerStopped))
        };
        Some((pending.ask, answer))
    }

    pub(crate) fn take_answer(&self, deny: bool) -> Option<(ClaudePermission, Choice)> {
        let (ask, answer) = self.take_result(deny)?;
        Some((ask, answer.unwrap_or(Choice::Deny)))
    }

    pub(super) fn permission_reply(&self, deny: bool) -> Option<String> {
        let (ask, answer) = self.take_result(deny)?;
        Some(match answer {
            Ok(choice) => {
                permission_response(&ask.content.request_id, choice.option_id(), &ask.input)
            }
            Err(reason) => reason.response(&ask.content.request_id),
        })
    }

    pub(crate) fn cancel_permission(&self, id: Option<&str>) {
        let mut state = self.lock();
        state
            .permissions
            .retain(|p| id.is_some_and(|id| p.ask.content.request_id != id));
    }

    pub(super) fn retire_duplicate(&self, id: &str) -> bool {
        let mut state = self.lock();
        let before = state.permissions.len();
        state
            .permissions
            .retain(|pending| pending.ask.content.request_id != id);
        state.permissions.len() != before
    }

    fn lock(&self) -> MutexGuard<'_, GateState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn is_paused(&self) -> bool {
        self.lock().paused
    }

    pub fn pause(&self) {
        let mut state = self.lock();
        state.paused = true;
        state.settled = false;
    }

    pub fn is_settled(&self) -> bool {
        self.lock().settled
    }

    pub(super) fn settle(&self) {
        self.lock().settled = true;
    }

    pub fn resume(&self) {
        let mut state = self.lock();
        state.held.take().iter().for_each(emit);
        state.paused = false;
        state.settled = false;
    }

    pub fn write_out(&self, text: &str) {
        self.write(Stream::Stdout, text);
    }

    pub fn write_err(&self, text: &str) {
        self.write(Stream::Stderr, text);
    }

    pub(super) fn write(&self, stream: Stream, text: &str) {
        let mut state = self.lock();
        if state.paused {
            state.held.push(stream, text);
        } else {
            write_direct(stream, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::worker::{mcptools_gate, GateCall};

    fn refused(outcome: Outcome) -> bool {
        matches!(outcome, Outcome::Refused(message) if message.contains("No matching"))
    }

    fn answered(outcome: Outcome) -> bool {
        matches!(outcome, Outcome::Answered { .. })
    }

    fn ask(id: &str, input: serde_json::Value) -> ClaudePermission {
        let line = serde_json::json!({"type":"control_request","request_id":id,"request":{"subtype":"can_use_tool","tool_name":"mcp__mcptools__execute","input":input}}).to_string();
        let ralph_core::worker::ClaudeLine::Permission(ask) =
            ralph_core::worker::decode_line(&line)
        else {
            panic!()
        };
        ask
    }

    fn pushing_gate(sent: bool) -> (OutputGate, Arc<Mutex<Vec<BlockedContent>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let push: AskPush = Arc::new(move |content| {
            sink.lock().unwrap().push(content.clone());
            sent
        });
        (OutputGate::pushing(Grants::default(), push), seen)
    }

    fn elevated(id: &str) -> String {
        serde_json::json!({"type":"control_request","request_id":id,"request":{"subtype":"can_use_tool","tool_name":"mcp__mcptools__execute","input":{"allowWrites":true}}}).to_string()
    }

    fn control(gate: &OutputGate, id: &str) -> Result<Option<String>, ()> {
        let line = elevated(id);
        super::super::session::control_reply(
            ralph_core::worker::decode_line(&line),
            &line,
            false,
            Some(gate),
        )
    }

    #[test]
    fn a_pushing_gate_holds_an_ask_instead_of_denying() {
        let (gate, _) = pushing_gate(true);
        assert_eq!(control(&gate, "r"), Ok(None));
    }

    #[test]
    fn a_held_ask_is_listed_with_the_token_the_answer_must_quote() {
        let (gate, seen) = pushing_gate(true);
        control(&gate, "r").unwrap();
        assert_eq!(gate.held(), *seen.lock().unwrap());
    }

    #[test]
    fn an_answered_ask_is_not_listed_as_held() {
        let (gate, seen) = pushing_gate(true);
        control(&gate, "r").unwrap();
        let token = seen.lock().unwrap()[0].request_id.clone();
        assert!(answered(gate.answer_permission(&token, "allow_once")));
        assert_eq!(gate.held(), []);
    }

    #[test]
    fn a_pushing_gate_sends_the_token_the_answer_must_quote() {
        let (gate, seen) = pushing_gate(true);
        control(&gate, "r").unwrap();
        let token = seen.lock().unwrap().first().map(|c| c.request_id.clone());
        assert!(token.is_some_and(|t| answered(gate.answer_permission(&t, "allow_once"))));
    }

    #[test]
    fn a_push_that_finds_no_client_denies_at_once() {
        let (gate, seen) = pushing_gate(false);
        let reply = control(&gate, "r").unwrap().unwrap();
        assert!(reply.contains("deny"));
        let pushed = seen.lock().unwrap().first().map(|c| c.request_id.clone());
        if let Some(token) = pushed {
            assert!(refused(gate.answer_permission(&token, "allow_once")));
        }
    }

    #[test]
    fn an_interrupted_turn_denies_a_pushed_ask() {
        let (gate, _) = pushing_gate(true);
        control(&gate, "r").unwrap();
        let reply = gate.permission_reply(true).unwrap_or_default();
        assert!(reply.contains("deny"));
    }

    #[test]
    fn gate_chat_ask_options_match_choices_without_json_quotes() {
        let gate = OutputGate::new();
        gate.listen(true);
        gate.pause();
        let ask = ClaudePermission {
            input: serde_json::json!({
                "CommandLine": "git status && git log -n 5",
                "WaitMsBeforeAsync": 5000,
                "toolSummary": "Check git status"
            }),
            content: BlockedContent {
                request_id: "acp-1".into(),
                tool: "run_command".into(),
                summary: "git status && git log -n 5".into(),
                options: vec![
                    ralph_core::worker::PermissionOption {
                        option_id: "allow".into(),
                        name: "Allow".into(),
                        kind: "allow_once".into(),
                    },
                    ralph_core::worker::PermissionOption {
                        option_id: "deny".into(),
                        name: "Deny".into(),
                        kind: "reject_once".into(),
                    },
                ],
                pending: Vec::new(),
            },
        };
        assert!(gate.request_permission(ask, Classes::default()));
        let state = gate.lock();
        let shown = &state.permissions[0].shown;
        let notice = &state.held.chunks[0].text;
        assert_eq!(shown.tool, "run_command");
        assert!(!notice.contains("\"run_command\""), "{notice}");
        assert!(!notice.contains("options allow|deny"), "{notice}");
        assert!(notice.contains("Check git status"), "{notice}");
        assert_eq!(
            notice.matches("git log -n 5").count(),
            1,
            "command should not be duplicated: {notice}"
        );
        let ids: Vec<&str> = shown.options.iter().map(|o| o.option_id.as_str()).collect();
        assert_eq!(ids, vec!["allow_once", "deny", "allow_always"]);
    }

    #[test]
    fn the_notice_lists_allow_always_for_elevated_asks() {
        let gate = OutputGate::new();
        gate.listen(true);
        gate.pause();
        let elevated = serde_json::json!({"allowWrites":true});
        assert!(gate.request_permission(ask("r", elevated), Classes::default()));
        let notice = gate.lock().held.chunks[0].text.clone();
        assert!(notice.contains("[a] always allow"), "{notice}");
        assert!(notice.contains("allow_once|deny|allow_always"), "{notice}");
        assert!(!notice.contains("mcp__mcptools__execute mcp__mcptools__execute"));
    }

    #[test]
    fn permissions_bind_input_once_and_cancel_independently() {
        let gate = OutputGate::new();
        let input = serde_json::json!({"allowWrites":true,"code":"one\n\u{1b}[2J"});
        assert!(!gate.request_permission(ask("same", input.clone()), Classes::default()));
        gate.listen(true);
        gate.pause();
        assert!(gate.request_permission(ask("same", input.clone()), Classes::default()));
        assert!(gate.request_permission(
            ask("other", serde_json::json!({"allowSpend":true})),
            Classes::default()
        ));
        let (first, second, notice) = {
            let state = gate.lock();
            (
                state.permissions[0].shown.request_id.clone(),
                state.permissions[1].shown.request_id.clone(),
                state.held.chunks[0].text.clone(),
            )
        };
        assert!(notice.contains("one\\n\\u001b[2J"));
        assert!(notice.contains(&format!("/answer @chat {first} allow_once")));
        gate.cancel_permission(Some("other"));
        assert!(refused(gate.answer_permission(&second, "allow_once")));
        assert!(answered(gate.answer_permission(&first, "allow_once")));
        assert!(refused(gate.answer_permission(&first, "allow_once")));
        let reply: serde_json::Value =
            serde_json::from_str(&gate.permission_reply(false).unwrap()).unwrap();
        assert_eq!(reply["response"]["response"]["updatedInput"], input);
        assert!(gate.request_permission(
            ask("same", serde_json::json!({"allowSpend":true})),
            Classes::default()
        ));
        let retry = gate.lock().permissions[0].shown.request_id.clone();
        assert_ne!(first, retry);
        assert!(refused(gate.answer_permission(&first, "allow_once")));
        assert!(gate.retire_duplicate("same"));
        assert!(refused(gate.answer_permission(&retry, "allow_once")));
        assert!(gate.request_permission(
            ask("same", serde_json::json!({"allowSpend":true})),
            Classes::default()
        ));
        let retry = gate.lock().permissions[0].shown.request_id.clone();
        gate.answer_permission(&retry, "allow_once");
        gate.listen(false);
        let reply: serde_json::Value =
            serde_json::from_str(&gate.permission_reply(false).unwrap()).unwrap();
        assert_eq!(reply["response"]["response"]["behavior"], "deny");
    }

    fn asking_gate(summary: &str) -> OutputGate {
        let gate = OutputGate::new();
        gate.listen(true);
        gate.pause();
        let mut ask = ask("r", serde_json::json!({"allowWrites":true}));
        ask.content.summary = summary.to_string();
        assert!(gate.request_permission(ask, Classes::default()));
        gate
    }

    fn denied(summary: &str) -> Denied {
        Denied {
            tool: "mcp__mcptools__execute".to_string(),
            summary: summary.to_string(),
        }
    }

    #[test]
    fn a_persons_deny_is_remembered_once() {
        let gate = asking_gate("one");
        assert!(gate.answer_oldest(Choice::Deny).is_some());
        assert_eq!(gate.take_denied(), [denied("one")]);
        assert_eq!(gate.take_denied(), []);
    }

    #[test]
    fn a_deny_by_token_is_remembered() {
        let gate = asking_gate("a\nb");
        let token = gate.lock().permissions[0].shown.request_id.clone();
        assert!(answered(gate.answer_permission(&token, "deny")));
        assert_eq!(gate.take_denied(), [denied("a\\nb")]);
    }

    #[test]
    fn an_auto_deny_is_not_remembered() {
        let left = asking_gate("one");
        left.listen(false);
        assert!(left
            .take_answer(false)
            .is_some_and(|(_, choice)| choice == Choice::Deny));
        assert_eq!(left.take_denied(), []);
        let cancelled = asking_gate("one");
        assert!(cancelled
            .take_answer(true)
            .is_some_and(|(_, choice)| choice == Choice::Deny));
        assert_eq!(cancelled.take_denied(), []);
        let allowed = asking_gate("one");
        assert!(allowed.answer_oldest(Choice::AllowOnce).is_some());
        assert_eq!(allowed.take_denied(), []);
    }

    #[test]
    fn take_answer_returns_the_choice_without_claude_json() {
        let gate = OutputGate::new();
        gate.listen(true);
        gate.pause();
        let input = serde_json::json!({"allowWrites":true});
        assert!(gate.request_permission(ask("r", input.clone()), Classes::default()));
        assert!(gate.take_answer(false).is_none());
        let token = gate.lock().permissions[0].shown.request_id.clone();
        gate.answer_permission(&token, "allow_once");
        let (taken, choice) = gate.take_answer(false).unwrap();
        assert_eq!(choice, Choice::AllowOnce);
        assert_eq!(taken.input, input);
        assert!(gate.take_answer(true).is_none());
    }

    #[test]
    fn take_answer_preserves_allow_always_for_acp() {
        let gate = OutputGate::new();
        gate.listen(true);
        gate.pause();
        let input = serde_json::json!({"command": "ls"});
        assert!(gate.request_permission(ask("r", input), Classes::default()));
        assert!(gate.answer_oldest(Choice::AllowAlways).is_some());
        let (_, choice) = gate.take_answer(false).unwrap();
        assert_eq!(choice, Choice::AllowAlways);
    }

    #[test]
    fn cancellation_overrides_a_recorded_approval() {
        let gate = OutputGate::new();
        gate.listen(true);
        gate.pause();
        assert!(gate.request_permission(
            ask("r", serde_json::json!({"allowWrites":true})),
            Classes::default()
        ));
        let token = gate.lock().permissions[0].shown.request_id.clone();
        gate.answer_permission(&token, "allow_once");
        let reply: serde_json::Value =
            serde_json::from_str(&gate.permission_reply(true).unwrap()).unwrap();
        assert_eq!(reply["response"]["response"]["behavior"], "deny");
    }

    #[test]
    fn held_keeps_order_across_streams() {
        let mut held = Held::default();
        held.push(Stream::Stdout, "a");
        held.push(Stream::Stderr, "b");
        held.push(Stream::Stdout, "c");
        let taken = held.take();
        let seen: Vec<(Stream, &str)> = taken.iter().map(|c| (c.stream, c.text.as_str())).collect();
        assert_eq!(
            seen,
            vec![
                (Stream::Stdout, "a"),
                (Stream::Stderr, "b"),
                (Stream::Stdout, "c")
            ]
        );
    }

    #[test]
    fn paused_write_out_and_write_err_are_held_in_order() {
        let gate = OutputGate::new();
        gate.pause();
        gate.write_out("rule");
        gate.write_err("warning");
        let held = gate.lock().held.take();
        let seen: Vec<(Stream, &str)> = held.iter().map(|c| (c.stream, c.text.as_str())).collect();
        assert_eq!(
            seen,
            vec![(Stream::Stdout, "rule"), (Stream::Stderr, "warning")]
        );
    }

    #[test]
    fn take_empties_the_buffer() {
        let mut held = Held::default();
        held.push(Stream::Stdout, "a");
        assert_eq!(held.take().len(), 1);
        assert!(held.take().is_empty());
    }

    #[test]
    fn writes_while_running_are_not_held() {
        let gate = OutputGate::new();
        gate.write(Stream::Stdout, "");
        assert!(gate.lock().held.take().is_empty());
    }

    #[test]
    fn pause_unsettles_and_settle_marks_until_resume() {
        let gate = OutputGate::new();
        gate.pause();
        assert!(!gate.is_settled());
        gate.settle();
        assert!(gate.is_settled());
        gate.resume();
        assert!(!gate.is_settled());
    }

    #[test]
    fn writes_while_paused_are_held_until_resume() {
        let gate = OutputGate::new();
        gate.pause();
        assert!(gate.is_paused());
        gate.write(Stream::Stdout, "");
        gate.write(Stream::Stderr, "");
        assert_eq!(gate.lock().held.chunks.len(), 2);
        gate.resume();
        assert!(!gate.is_paused());
        assert!(gate.lock().held.take().is_empty());
    }

    const WRITES: Classes = Classes {
        writes: true,
        spend: false,
    };

    #[test]
    fn always_allow_grants_the_classes_for_later_calls() {
        let gate = OutputGate::new();
        gate.listen(true);
        let input = serde_json::json!({"allowWrites":true});
        let first = ask("one", input.clone());
        assert_eq!(
            mcptools_gate(gate.grants(), &first),
            GateCall::Prompt(WRITES)
        );
        assert!(gate.request_permission(first, WRITES));
        let token = gate.lock().permissions[0].shown.request_id.clone();
        assert!(matches!(
            gate.answer_permission(&token, "allow_always"),
            Outcome::Answered {
                choice: Choice::AllowAlways,
                ..
            }
        ));
        assert_eq!(
            mcptools_gate(gate.grants(), &ask("two", input)),
            GateCall::Allow
        );
        let reply: serde_json::Value =
            serde_json::from_str(&gate.permission_reply(false).unwrap()).unwrap();
        assert_eq!(reply["response"]["response"]["behavior"], "allow");
    }

    #[test]
    fn allow_once_and_deny_leave_the_grants_alone() {
        let gate = OutputGate::new();
        gate.listen(true);
        for key in [Choice::AllowOnce, Choice::Deny] {
            assert!(
                gate.request_permission(ask("r", serde_json::json!({"allowWrites":true})), WRITES)
            );
            assert!(gate.answer_oldest(key).is_some());
            gate.permission_reply(false);
        }
        assert_eq!(gate.grants(), Grants::default());
        assert!(gate.answer_oldest(Choice::AllowOnce).is_none());
    }

    #[test]
    fn a_key_answers_the_oldest_unanswered_request() {
        let gate = OutputGate::new();
        gate.listen(true);
        assert!(gate.request_permission(ask("a", serde_json::json!({"allowWrites":true})), WRITES));
        assert!(gate.request_permission(
            ask("b", serde_json::json!({"allowSpend":true})),
            Classes::default()
        ));
        assert!(gate.answer_oldest(Choice::AllowOnce).is_some());
        assert!(gate.answer_oldest(Choice::Deny).is_some());
        assert!(gate.answer_oldest(Choice::Deny).is_none());
        let first: serde_json::Value =
            serde_json::from_str(&gate.permission_reply(false).unwrap()).unwrap();
        assert_eq!(first["response"]["response"]["behavior"], "allow");
    }

    #[test]
    fn the_notice_carries_the_hint_for_the_missing_classes() {
        let gate = OutputGate::new();
        gate.listen(true);
        gate.pause();
        assert!(gate.request_permission(ask("r", serde_json::json!({"allowWrites":true})), WRITES));
        let notice = gate.lock().held.chunks[0].text.clone();
        assert!(notice.contains("[a] always allow writes"), "{notice}");
        assert!(notice.contains("/answer @chat "), "{notice}");
        assert!(!notice.contains("allow_once\n"));
    }

    #[test]
    fn tty_gate_hides_fallback_for_single_ask_and_shows_for_second() {
        let gate = OutputGate::new();
        gate.set_display(true, Arc::new(|card| format!("STYLED:{}", card.plain())));
        gate.listen(true);
        gate.pause();
        assert!(gate.request_permission(ask("r1", serde_json::json!({"allowWrites":true})), WRITES));
        assert!(gate.request_permission(
            ask("r2", serde_json::json!({"allowSpend":true})),
            Classes::default()
        ));
        let state = gate.lock();
        let first = &state.held.chunks[0].text;
        let second = &state.held.chunks[1].text;
        assert!(first.contains("STYLED:"), "{first}");
        assert!(!first.contains("/answer"), "{first}");
        assert!(second.contains("/answer @chat "), "{second}");
    }

    #[test]
    fn an_unknown_option_lists_the_valid_ones() {
        let gate = OutputGate::new();
        gate.listen(true);
        assert!(gate.request_permission(ask("r", serde_json::json!({"allowWrites":true})), WRITES));
        let token = gate.lock().permissions[0].shown.request_id.clone();
        let Outcome::Refused(message) = gate.answer_permission(&token, "once") else {
            panic!()
        };
        assert!(message.contains("allow_once|deny|allow_always"));
    }
}
