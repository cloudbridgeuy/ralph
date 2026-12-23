use super::spinner::{spawn_piped, Display, Pump, Readers, SpinnerSubprocessConfig, Step};
use super::types::{
    StreamingSubprocessResult, SubprocessError, EXIT_CODE_INTERRUPTED, EXIT_CODE_KILLED,
};
use super::OutputGate;
use super::{exited_unreaped, signal_group};
use ralph_core::cancel::CancelToken;
use ralph_core::chat_memory::{model_usage_since, writes_usage_row};
use ralph_core::stream::{
    interrupt_line, result_is_error, user_line, IterationCosts, ModelName, ModelTotals,
};
use ralph_core::worker::{
    chat_approval, permission_response, ChatApproval, ClaudeLine, Grants, PermissionMode, Refusal,
    ALLOW_ONCE,
};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::process::{Child, ChildStdin, ExitStatus, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const INTERRUPT_GRACE: Duration = Duration::from_secs(3);
const EXIT_GRACE: Duration = Duration::from_secs(3);
const INTERRUPT_REQUEST_ID: &str = "int-1";

struct ClearPermission(Option<Arc<OutputGate>>);

impl Drop for ClearPermission {
    fn drop(&mut self) {
        if let Some(gate) = &self.0 {
            gate.cancel_permission(None);
        }
    }
}

pub(super) fn control_reply(
    control: ClaudeLine,
    line: &str,
    interrupted: bool,
    gate: Option<&OutputGate>,
) -> Result<Option<String>, ()> {
    match control {
        ClaudeLine::Permission(ask) => {
            let id = &ask.content.request_id;
            if gate.is_some_and(|gate| gate.retire_duplicate(id)) {
                return Ok(Some(Refusal::Duplicate.response(id)));
            }
            if interrupted {
                return Ok(Some(Refusal::Interrupted.response(id)));
            }
            let grants = gate.map_or_else(Grants::default, OutputGate::grants);
            let mode = gate.map_or(PermissionMode::Ask, OutputGate::mode);
            let missing = match chat_approval(mode, grants, &ask) {
                ChatApproval::Allow => {
                    return Ok(Some(permission_response(id, ALLOW_ONCE, &ask.input)));
                }
                ChatApproval::Refuse(reason) => return Ok(Some(reason.response(id))),
                ChatApproval::Ask(missing) => missing,
            };
            let Some(gate) = gate else {
                return Ok(Some(Refusal::NoGate.response(id)));
            };
            let id = id.clone();
            Ok(gate
                .enqueue(ask, missing)
                .err()
                .map(|reason| reason.response(&id)))
        }
        ClaudeLine::Malformed => {
            let value: serde_json::Value = serde_json::from_str(line).map_err(|_| ())?;
            let id = value
                .get("request_id")
                .and_then(serde_json::Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or(())?;
            if let Some(gate) = gate {
                gate.retire_duplicate(id);
            }
            Ok(Some(Refusal::Malformed.response(id)))
        }
        ClaudeLine::Cancel(id) => {
            if let Some(gate) = gate {
                gate.cancel_permission(Some(&id));
            }
            Ok(None)
        }
        ClaudeLine::Init(_) | ClaudeLine::Signal(_) | ClaudeLine::Other => Ok(None),
    }
}

fn leftover_is_stale(lines: &[String]) -> bool {
    lines.iter().any(|line| result_is_error(line).is_some())
}

fn drain_after_exit(
    deadline: Instant,
    mut step: impl FnMut() -> Result<Step, SubprocessError>,
) -> Result<Option<bool>, SubprocessError> {
    while Instant::now() < deadline {
        match step()? {
            Step::Pending | Step::Control(_, _) => {}
            Step::Result { is_error } => return Ok(Some(is_error)),
            Step::Closed => return Ok(None),
        }
    }
    Ok(None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildState {
    Running,
    ExitedUnreaped,
    Reaped,
}

/// After the child is reaped its pid may belong to another process, so the
/// group must not be signalled again.
fn group_signal_safe(state: ChildState) -> bool {
    state != ChildState::Reaped
}

#[derive(Debug, Clone, Copy)]
enum Interrupts<'a> {
    Honor(&'a CancelToken),
    Ignore,
}

impl Interrupts<'_> {
    fn cancelled(self) -> bool {
        matches!(self, Interrupts::Honor(cancel) if cancel.is_cancelled())
    }
}

fn interrupt_requested(policy: Interrupts, terminated: bool) -> bool {
    match policy {
        Interrupts::Honor(cancel) => cancel.is_cancelled() || terminated,
        Interrupts::Ignore => false,
    }
}

pub struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    readers: Readers,
    alive: bool,
    reaped: bool,
    config: SpinnerSubprocessConfig,
    model_usage: BTreeMap<ModelName, ModelTotals>,
    /// Seen and logged running totals of this process. Both start at 0, so the first call pays its whole total.
    running: RunningCosts,
}

impl Session {
    pub fn spawn(config: &SpinnerSubprocessConfig) -> Result<Session, SubprocessError> {
        let mut child = spawn_piped(&config.command, Stdio::piped())?;
        let stdin = child.stdin.take();
        let readers = Readers::start(&mut child)?;
        Ok(Session {
            child,
            stdin,
            readers,
            alive: true,
            reaped: false,
            config: config.clone(),
            model_usage: BTreeMap::new(),
            running: RunningCosts::start(),
        })
    }

    fn send(&mut self, line: &str) -> io::Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        writeln!(stdin, "{line}")?;
        stdin.flush()
    }

    fn state(&self) -> ChildState {
        if self.reaped {
            ChildState::Reaped
        } else if exited_unreaped(&self.child) {
            ChildState::ExitedUnreaped
        } else {
            ChildState::Running
        }
    }

    /// Kills the process group while the child still holds its pid, then
    /// reaps the child. Later calls only return the cached status.
    fn reap(&mut self) -> Option<ExitStatus> {
        if group_signal_safe(self.state()) {
            signal_group(&self.child);
        }
        self.reaped = true;
        self.child.wait().ok()
    }

    fn close(&mut self) -> i32 {
        self.stdin.take();
        let deadline = Instant::now() + EXIT_GRACE;
        while self.state() == ChildState::Running && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        self.reap()
            .and_then(|status| status.code())
            .unwrap_or(EXIT_CODE_KILLED)
    }

    pub fn is_alive(&mut self) -> bool {
        self.alive = self.alive && self.state() == ChildState::Running;
        self.alive
    }

    pub fn turn(
        &mut self,
        prompt: &str,
        cancel: &CancelToken,
    ) -> Result<StreamingSubprocessResult, SubprocessError> {
        let result = self.drive(prompt, Display::Shown, None, Interrupts::Honor(cancel));
        if matches!(&result, Err(e) if !matches!(e, SubprocessError::Interrupted { .. })) {
            self.alive = false;
        }
        result
    }

    pub fn ping(
        &mut self,
        prompt: &str,
        timeout: Duration,
    ) -> Result<StreamingSubprocessResult, SubprocessError> {
        self.drive(prompt, Display::Silent, Some(timeout), Interrupts::Ignore)
    }

    pub fn discard(&mut self) {
        self.reap();
        self.alive = false;
    }

    fn drive(
        &mut self,
        prompt: &str,
        display: Display,
        timeout: Option<Duration>,
        interrupts: Interrupts,
    ) -> Result<StreamingSubprocessResult, SubprocessError> {
        let mut result = self.exchange(prompt, display, timeout, interrupts);
        match &mut result {
            Ok(done) => self.advance_usage(done),
            Err(
                SubprocessError::Timeout { partial_result, .. }
                | SubprocessError::Interrupted { partial_result },
            ) => self.advance_usage(partial_result),
            Err(_) => {}
        }
        result
    }

    fn advance_usage(&mut self, run: &mut StreamingSubprocessResult) {
        run.cost_before = self.running.seen;
        run.logged_before = self.running.logged;
        self.running = self.running.advance(&run.stream_result.costs);
        self.advance_model_usage(run);
    }

    fn advance_model_usage(&mut self, run: &mut StreamingSubprocessResult) {
        let running = std::mem::take(&mut run.stream_result.costs.model_usage);
        if running.is_empty() {
            return;
        }
        run.stream_result.costs.model_usage = model_usage_since(&self.model_usage, &running);
        self.model_usage = running;
    }

    fn exchange(
        &mut self,
        prompt: &str,
        display: Display,
        timeout: Option<Duration>,
        interrupts: Interrupts,
    ) -> Result<StreamingSubprocessResult, SubprocessError> {
        let gate = (display == Display::Shown)
            .then(|| self.config.gate.clone())
            .flatten();
        let _clear = ClearPermission(gate.clone());
        if leftover_is_stale(&self.readers.take_queued()) {
            return Err(SubprocessError::LeftoverResult);
        }
        let mut pump = Pump::start(&self.config, display);
        let deadline = timeout.map(|limit| Instant::now() + limit);
        self.send(&user_line(prompt))
            .map_err(|_| SubprocessError::Stale)?;
        let mut interrupt: Option<(Instant, bool)> = None;
        let outcome = loop {
            if self.state() != ChildState::Running {
                self.alive = false;
                let status = self.reap();
                let drained = drain_after_exit(Instant::now() + EXIT_GRACE, || {
                    pump.step(&self.readers, true)
                })?;
                let exit_code = match drained {
                    Some(is_error) => i32::from(is_error),
                    None => status
                        .and_then(|status| status.code())
                        .ok_or(SubprocessError::Signaled)?,
                };
                break pump.finish(&self.readers, exit_code, true);
            }
            let cancelled = interrupts.cancelled();
            if interrupt.is_none() && interrupt_requested(interrupts, (self.config.terminated)()) {
                pump.close_thinking();
                let _ = self.send(&interrupt_line(INTERRUPT_REQUEST_ID));
                interrupt = Some((Instant::now(), cancelled));
            }
            if interrupt.is_some_and(|(sent, _)| sent.elapsed() >= INTERRUPT_GRACE) {
                self.reap();
                self.alive = false;
                break pump.finish(&self.readers, EXIT_CODE_KILLED, false);
            }
            if let (Some(limit), Some(at)) = (timeout, deadline) {
                if Instant::now() >= at {
                    self.reap();
                    self.alive = false;
                    return Err(SubprocessError::Timeout {
                        timeout_secs: limit.as_secs(),
                        partial_result: Box::new(pump.finish(
                            &self.readers,
                            EXIT_CODE_KILLED,
                            false,
                        )),
                    });
                }
            }
            match pump.step(&self.readers, pump.gate_paused())? {
                Step::Pending => {}
                Step::Control(control, line) => {
                    let interrupted = interrupt.is_some()
                        || interrupt_requested(interrupts, (self.config.terminated)());
                    match control_reply(*control, &line, interrupted, gate.as_deref()) {
                        Ok(Some(reply)) if self.send(&reply).is_err() => {
                            self.discard();
                            return Err(SubprocessError::Stale);
                        }
                        Err(()) => {
                            self.discard();
                            return Err(SubprocessError::OutputCaptureFailed(
                                "permission request has no request id".to_string(),
                            ));
                        }
                        _ => {}
                    }
                }
                Step::Result { is_error } => {
                    break pump.finish(&self.readers, i32::from(is_error), true);
                }
                Step::Closed => {
                    self.alive = false;
                    let exit_code = self.close();
                    break pump.finish(&self.readers, exit_code, true);
                }
            }
            if let Some(reply) = gate.as_ref().and_then(|gate| {
                gate.permission_reply(
                    interrupt.is_some()
                        || interrupt_requested(interrupts, (self.config.terminated)()),
                )
            }) {
                if self.send(&reply).is_err() {
                    self.discard();
                    return Err(SubprocessError::Stale);
                }
            }
        };
        match interrupt {
            None => Ok(outcome),
            Some((_, cancelled)) => {
                let partial = StreamingSubprocessResult {
                    exit_code: EXIT_CODE_INTERRUPTED,
                    ..outcome
                };
                if cancelled {
                    Ok(partial)
                } else {
                    Err(SubprocessError::Interrupted {
                        partial_result: Box::new(partial),
                    })
                }
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

/// `seen` is the last total claude reported, for the live spend. `logged` is the total of the last row written, so a call that writes no row leaves its spend to the next row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunningCosts {
    pub seen: Option<f64>,
    pub logged: Option<f64>,
}

impl RunningCosts {
    pub fn start() -> RunningCosts {
        RunningCosts {
            seen: Some(0.0),
            logged: Some(0.0),
        }
    }

    pub fn advance(self, costs: &IterationCosts) -> RunningCosts {
        let seen = next_running(self.seen, costs.cost_usd);
        let logged = if writes_usage_row(costs) {
            next_running(self.logged, costs.cost_usd)
        } else {
            self.logged
        };
        RunningCosts { seen, logged }
    }
}

pub fn next_running(previous: Option<f64>, reported: Option<f64>) -> Option<f64> {
    reported.or(previous)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_backend::CLAUDE;
    use ralph_core::chat_memory::{usage_record, CallSite, Trigger};
    use ralph_core::chat_process::{normalize_costs, UsageLine};
    use ralph_core::stream::{IterationMetadata, Usage};
    use serde_json::json;

    const ELEVATED: &str = r#"{"type":"control_request","request_id":"e","request":{"subtype":"can_use_tool","tool_name":"mcp__mcptools__execute","input":{"allowWrites":true,"allowSpend":true}}}"#;

    fn permission_line(id: &str, tool: &str, input: &serde_json::Value) -> String {
        serde_json::json!({
            "type": "control_request",
            "request_id": id,
            "request": {"subtype": "can_use_tool", "tool_name": tool, "input": input}
        })
        .to_string()
    }

    fn reply(
        line: &str,
        interrupted: bool,
        gate: Option<&OutputGate>,
    ) -> Result<Option<String>, ()> {
        control_reply(
            ralph_core::worker::decode_line(line),
            line,
            interrupted,
            gate,
        )
    }

    fn response(reply: Option<String>, id: &str) -> serde_json::Value {
        let Some(reply) = reply else {
            panic!("no permission response for {id}");
        };
        let Ok(line) = serde_json::from_str::<serde_json::Value>(&reply) else {
            panic!("invalid permission response for {id}: {reply}");
        };
        assert_eq!(line["response"]["request_id"], id);
        line["response"]["response"].clone()
    }

    fn assert_refused(reply: Option<String>, id: &str, reason: &str) {
        let decision = response(reply, id);
        assert_eq!(decision["behavior"], "deny");
        let Some(message) = decision["message"].as_str() else {
            panic!("no refusal message for {id}: {decision}");
        };
        let message = message.to_ascii_lowercase();
        assert!(message.contains("ralph refused"), "{message}");
        assert!(
            message.contains(reason),
            "expected {reason:?} in {message:?}"
        );
    }

    fn question_denied(mode: PermissionMode, grants: Grants) {
        const REASON: &str = "ralph chat cannot return answers through this form. Ask the question in your reply text instead.";
        let gate = OutputGate::pushing(grants, Arc::new(|_| true)).with_mode(mode);
        let line = permission_line("question", "AskUserQuestion", &json!({}));
        let decision = response(reply(&line, false, Some(&gate)).ok().flatten(), "question");
        assert_eq!(decision["behavior"], "deny");
        assert!(
            decision["message"]
                .as_str()
                .is_some_and(|message| message.eq_ignore_ascii_case(REASON)),
            "{decision}"
        );
        assert!(gate.held().is_empty());
    }

    #[test]
    fn question_yolo_is_denied() {
        let mode = PermissionMode::Yolo;
        question_denied(mode, Grants::for_mode(mode));
    }

    #[test]
    fn question_ask_is_denied() {
        question_denied(PermissionMode::Ask, Grants::default());
    }

    #[test]
    fn question_ask_with_saved_grants_is_denied() {
        let saved = Grants::for_mode(PermissionMode::Yolo);
        question_denied(PermissionMode::Ask, saved);
    }

    fn assert_exit_plan_held(gate: &OutputGate) {
        let line = permission_line("exit", "ExitPlanMode", &json!({}));
        assert!(matches!(reply(&line, false, Some(gate)), Ok(None)));
        let held = gate.held();
        let [ask] = held.as_slice() else {
            panic!("expected one request: {held:?}");
        };
        assert_eq!(ask.tool, "ExitPlanMode");
        let [allow, deny] = ask.options.as_slice() else {
            panic!("expected two options: {:?}", ask.options);
        };
        assert_eq!([&allow.option_id, &deny.option_id], ["allow_once", "deny"]);
    }

    #[test]
    fn exit_plan_mode_ask_is_held_with_or_without_saved_grants() {
        for grants in [Grants::default(), Grants::for_mode(PermissionMode::Yolo)] {
            assert_exit_plan_held(&OutputGate::pushing(grants, Arc::new(|_| true)));
        }
    }

    #[test]
    fn exit_plan_mode_yolo_is_held() {
        let mode = PermissionMode::Yolo;
        let gate = OutputGate::pushing(Grants::for_mode(mode), Arc::new(|_| true)).with_mode(mode);
        assert_exit_plan_held(&gate);
    }

    #[test]
    fn exit_plan_mode_yolo_without_client_is_refused() {
        let mode = PermissionMode::Yolo;
        let gate = OutputGate::pushing(Grants::for_mode(mode), Arc::new(|_| false)).with_mode(mode);
        let line = permission_line("exit", "ExitPlanMode", &json!({}));
        let result = reply(&line, false, Some(&gate)).unwrap();
        assert_refused(result, "exit", "no client");
        assert!(gate.held().is_empty());
    }

    #[test]
    fn similar_exit_plan_tool_is_allowed_in_yolo() {
        let gate = yolo_gate();
        let input = json!({"value": 1});
        let line = permission_line("similar", "ExitPlanModeExtra", &input);
        let decision = response(reply(&line, false, Some(&gate)).unwrap(), "similar");
        assert_eq!(decision["behavior"], "allow");
        assert_eq!(decision["updatedInput"], input);
    }

    fn yolo_gate() -> OutputGate {
        let mode = PermissionMode::Yolo;
        OutputGate::with_grants(Grants::for_mode(mode)).with_mode(mode)
    }

    #[test]
    fn yolo_gate_allows_elevated_calls_without_a_notice() {
        let gate = yolo_gate();
        gate.listen(true);
        let decision = response(reply(ELEVATED, false, Some(&gate)).unwrap(), "e");
        assert_eq!(decision["behavior"], "allow");
        assert!(gate.permission_reply(false).is_none());
    }

    #[test]
    fn yolo_allows_other_tools_once_with_original_input() {
        let input = serde_json::json!({"command":"echo hello", "description":"Say hello"});
        let line = permission_line("other", "Bash", &input);
        let gate = yolo_gate();
        let decision = response(reply(&line, false, Some(&gate)).unwrap(), "other");
        assert_eq!(decision["behavior"], "allow");
        assert_eq!(decision["updatedInput"], input);
    }

    #[test]
    fn ask_prompts_for_other_tools_with_or_without_saved_grants() {
        use super::super::gate::Outcome;
        use ralph_core::worker::Choice;

        let input = serde_json::json!({"command":"echo hello", "description":"Say hello"});
        let line = permission_line("other", "Bash", &input);
        for grants in [Grants::default(), Grants::for_mode(PermissionMode::Yolo)] {
            let gate = OutputGate::pushing(grants, Arc::new(|_| true));
            assert!(reply(&line, false, Some(&gate)).unwrap().is_none());
            let held = gate.held();
            let [ask] = held.as_slice() else {
                panic!("expected one pending request, got {held:?}");
            };
            assert_eq!(ask.tool, "Bash");
            assert!(ask.summary.contains("echo hello"));
            assert!(ask.summary.contains("Say hello"));
            let options = ask
                .options
                .iter()
                .map(|option| option.option_id.as_str())
                .collect::<Vec<_>>();
            assert_eq!(options, ["allow_once", "deny"]);

            assert!(matches!(
                gate.answer_oldest(Choice::AllowAlways),
                Some(Outcome::Refused(_))
            ));
            assert_eq!(gate.grants(), grants);
            assert!(matches!(
                gate.answer_permission(&ask.request_id, "allow_always"),
                Outcome::Refused(_)
            ));
            assert_eq!(gate.grants(), grants);
            assert_eq!(gate.held(), held);

            assert!(matches!(
                gate.answer_oldest(Choice::Deny),
                Some(Outcome::Answered { .. })
            ));
            let decision = response(gate.permission_reply(false), "other");
            assert_eq!(decision["behavior"], "deny");
            assert_eq!(decision["message"], "The person denied this tool call.");
        }
    }

    #[test]
    fn mcptools_reads_pass_without_a_gate() {
        for (tool, input) in [
            ("mcp__mcptools__execute", serde_json::json!({"code":"read"})),
            (
                "mcp__mcptools__call_tool",
                serde_json::json!({"allowWrites":false,"allowSpend":false}),
            ),
        ] {
            let line = permission_line("read", tool, &input);
            let decision = response(reply(&line, false, None).unwrap(), "read");
            assert_eq!(decision["behavior"], "allow");
            assert_eq!(decision["updatedInput"], input);
        }
    }

    #[test]
    fn other_tools_and_elevated_mcptools_calls_are_refused_without_a_gate() {
        let other = permission_line("other", "Bash", &serde_json::json!({}));
        let writes = permission_line(
            "writes",
            "mcp__mcptools__execute",
            &serde_json::json!({"allowWrites":true}),
        );
        let spend = permission_line(
            "spend",
            "mcp__mcptools__execute",
            &serde_json::json!({"allowSpend":true}),
        );
        for (line, id) in [
            (other.as_str(), "other"),
            (writes.as_str(), "writes"),
            (spend.as_str(), "spend"),
        ] {
            assert_refused(reply(line, false, None).unwrap(), id, "no gate");
        }
    }

    #[test]
    fn invalid_mcptools_flags_are_refused_even_in_yolo() {
        let gate = yolo_gate();
        for (tool, input) in [
            (
                "mcp__mcptools__execute",
                serde_json::json!({"allowSpend":null}),
            ),
            (
                "mcp__mcptools__call_tool",
                serde_json::json!({"allowWrites":"false"}),
            ),
        ] {
            let line = permission_line("invalid", tool, &input);
            for gate in [None, Some(&gate)] {
                assert_refused(reply(&line, false, gate).unwrap(), "invalid", "invalid");
            }
        }
    }

    #[test]
    fn malformed_permission_requests_are_refused_when_identifiable() {
        let malformed = r#"{"type":"control_request","request_id":"r2","request":{"subtype":"can_use_tool","input":null}}"#;
        assert_refused(reply(malformed, false, None).unwrap(), "r2", "malformed");

        let anonymous =
            r#"{"type":"control_request","request":{"subtype":"can_use_tool","input":{}}}"#;
        assert!(reply(anonymous, false, None).is_err());
        let cancel = r#"{"type":"control_cancel_request","request_id":"r2"}"#;
        assert!(reply(cancel, false, None).unwrap().is_none());
    }

    #[test]
    fn duplicate_permission_request_is_refused_and_retires_the_pending_request() {
        let gate = OutputGate::pushing(Grants::default(), Arc::new(|_| true));
        assert!(reply(ELEVATED, false, Some(&gate)).unwrap().is_none());
        assert_refused(
            reply(ELEVATED, false, Some(&gate)).unwrap(),
            "e",
            "duplicate",
        );
        assert!(gate.held().is_empty());
        assert!(gate.permission_reply(false).is_none());
    }

    #[test]
    fn interruption_refuses_new_and_pending_permission_requests() {
        let read = permission_line("read", "mcp__mcptools__execute", &serde_json::json!({}));
        assert_refused(reply(&read, true, None).unwrap(), "read", "interrupt");

        let gate = OutputGate::pushing(Grants::default(), Arc::new(|_| true));
        assert!(reply(ELEVATED, false, Some(&gate)).unwrap().is_none());
        assert_refused(gate.permission_reply(true), "e", "interrupt");
        assert!(gate.take_denied().is_empty());
    }

    #[test]
    fn unavailable_permission_listeners_report_why_the_request_was_refused() {
        let not_listening = OutputGate::new();
        assert_refused(
            reply(ELEVATED, false, Some(&not_listening)).unwrap(),
            "e",
            "not listening",
        );

        let no_client = OutputGate::pushing(Grants::default(), Arc::new(|_| false));
        assert_refused(
            reply(ELEVATED, false, Some(&no_client)).unwrap(),
            "e",
            "no client",
        );
        assert!(no_client.held().is_empty());

        let stopped = OutputGate::pushing(Grants::default(), Arc::new(|_| true));
        assert!(reply(ELEVATED, false, Some(&stopped)).unwrap().is_none());
        stopped.listen(false);
        assert_refused(stopped.permission_reply(false), "e", "listener stopped");
        assert!(stopped.take_denied().is_empty());
    }

    fn exchange(total: f64, with_usage: bool) -> IterationCosts {
        IterationCosts {
            cost_usd: Some(total),
            usage: with_usage.then(Usage::default),
            ..Default::default()
        }
    }

    fn written_rows(site: &CallSite, exchanges: &[IterationCosts]) -> Vec<UsageLine> {
        let mut running = RunningCosts::start();
        let mut rows = Vec::new();
        for (index, costs) in exchanges.iter().enumerate() {
            let before = running;
            running = running.advance(costs);
            if !writes_usage_row(costs) {
                continue;
            }
            let row = usage_record(
                site.clone(),
                "t".into(),
                costs,
                &IterationMetadata::new(),
                &CLAUDE,
            )
            .unwrap()
            .with_turn_cost(before.logged)
            .with_process_turn(index as u64 + 1);
            rows.push(serde_json::from_value(serde_json::to_value(row).unwrap()).unwrap());
        }
        rows
    }

    fn sum(rows: &[UsageLine]) -> f64 {
        rows.iter().filter_map(|row| row.cost_usd).sum()
    }

    #[test]
    fn a_skipped_exchange_between_two_turns_stays_in_the_written_total() {
        let site = CallSite::Turn {
            trigger: Trigger::User,
        };
        let rows = written_rows(
            &site,
            &[
                exchange(1.0, true),
                exchange(1.5, false),
                exchange(1.75, true),
            ],
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(sum(&rows), 1.75);
        assert_eq!(sum(&normalize_costs(rows)), 1.75);
    }

    #[test]
    fn a_ping_without_usage_between_two_turns_stays_in_the_written_total() {
        let rows = written_rows(
            &CallSite::Ping,
            &[
                exchange(1.0, true),
                exchange(1.5, false),
                exchange(1.75, true),
            ],
        );
        assert_eq!(sum(&rows), 1.75);
        assert_eq!(sum(&normalize_costs(rows)), 1.75);
    }

    #[test]
    fn a_ping_that_reports_no_cost_leaves_its_spend_to_the_next_turn() {
        let ping = IterationCosts {
            usage: Some(Usage::default()),
            ..Default::default()
        };
        let after_turn = RunningCosts::start().advance(&exchange(1.0, true));
        let after_ping = after_turn.advance(&ping);
        assert_eq!(after_ping.seen, Some(1.0));
        assert_eq!(after_ping.logged, Some(1.0));
    }

    #[test]
    fn a_timed_out_partial_with_cost_advances_the_seen_total() {
        let after_turn = RunningCosts::start().advance(&exchange(1.0, true));
        let after_timeout = after_turn.advance(&exchange(1.5, false));
        assert_eq!(after_timeout.seen, Some(1.5));
        assert_eq!(after_timeout.logged, Some(1.0));
    }

    #[test]
    fn a_timed_out_partial_with_usage_is_written_and_keeps_the_total_whole() {
        let exchanges = [exchange(1.0, true), exchange(1.5, true)];
        let rows = written_rows(&CallSite::Ping, &exchanges);
        let running = exchanges
            .iter()
            .fold(RunningCosts::start(), |running, costs| {
                running.advance(costs)
            });
        assert_eq!(rows.len(), 2);
        assert_eq!(sum(&rows), 1.5);
        assert_eq!(running.logged, Some(1.5));
    }

    #[test]
    fn the_logged_total_starts_at_zero_and_follows_written_rows() {
        let start = RunningCosts::start();
        assert_eq!(start.logged, Some(0.0));
        assert_eq!(start.advance(&exchange(0.5, true)).logged, Some(0.5));
    }

    #[test]
    fn a_reported_total_replaces_the_running_total() {
        assert_eq!(next_running(Some(1.0), Some(1.5)), Some(1.5));
        assert_eq!(next_running(None, Some(2.0)), Some(2.0));
    }

    #[test]
    fn no_reported_total_keeps_the_running_total() {
        assert_eq!(next_running(Some(1.0), None), Some(1.0));
        assert_eq!(next_running(None, None), None);
    }

    fn lines(raw: &[&str]) -> Vec<String> {
        raw.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn honored_interrupts_follow_the_turn_token_or_termination() {
        let cancelled = CancelToken::default();
        cancelled.cancel();
        let running = CancelToken::default();
        assert!(interrupt_requested(Interrupts::Honor(&cancelled), false));
        assert!(interrupt_requested(Interrupts::Honor(&running), true));
        assert!(!interrupt_requested(Interrupts::Honor(&running), false));
    }

    #[test]
    fn ignored_interrupts_never_request() {
        assert!(!interrupt_requested(Interrupts::Ignore, true));
    }

    #[test]
    fn a_reused_session_honors_the_token_of_the_turn_it_runs() {
        let first_turn = CancelToken::default();
        let second_turn = CancelToken::default();
        second_turn.cancel();
        assert!(!Interrupts::Honor(&first_turn).cancelled());
        assert!(Interrupts::Honor(&second_turn).cancelled());
        assert!(interrupt_requested(Interrupts::Honor(&second_turn), false));
    }

    #[test]
    fn running_child_group_is_safe_to_signal() {
        assert!(group_signal_safe(ChildState::Running));
    }

    #[test]
    fn exited_unreaped_child_group_is_safe_to_signal() {
        assert!(group_signal_safe(ChildState::ExitedUnreaped));
    }

    #[test]
    fn reaped_child_group_is_not_signalled_again() {
        assert!(!group_signal_safe(ChildState::Reaped));
    }

    #[test]
    fn no_leftover_is_not_stale() {
        assert!(!leftover_is_stale(&[]));
    }

    #[test]
    fn leftover_system_and_assistant_lines_are_not_stale() {
        assert!(!leftover_is_stale(&lines(&[
            r#"{"type":"system","subtype":"status"}"#,
            r#"{"type":"assistant","message":{"content":[]}}"#,
        ])));
    }

    #[test]
    fn leftover_result_is_stale() {
        assert!(leftover_is_stale(&lines(&[
            r#"{"type":"system","subtype":"status"}"#,
            r#"{"type":"result","subtype":"success","is_error":false}"#,
        ])));
    }

    #[test]
    fn leftover_nested_result_text_is_not_stale() {
        assert!(!leftover_is_stale(&lines(&[
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","input":{"type":"result"}}]}}"#,
        ])));
    }

    fn scripted(
        steps: Vec<Result<Step, SubprocessError>>,
    ) -> impl FnMut() -> Result<Step, SubprocessError> {
        let mut queue = std::collections::VecDeque::from(steps);
        move || queue.pop_front().unwrap_or(Ok(Step::Closed))
    }

    fn far() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    #[test]
    fn drain_returns_result_after_pending() {
        let step = scripted(vec![
            Ok(Step::Pending),
            Ok(Step::Pending),
            Ok(Step::Result { is_error: true }),
        ]);
        assert_eq!(drain_after_exit(far(), step).unwrap(), Some(true));
    }

    #[test]
    fn drain_returns_none_when_closed() {
        let step = scripted(vec![Ok(Step::Pending), Ok(Step::Closed)]);
        assert_eq!(drain_after_exit(far(), step).unwrap(), None);
    }

    #[test]
    fn drain_past_deadline_never_steps() {
        let mut calls = 0;
        let outcome = drain_after_exit(Instant::now(), || {
            calls += 1;
            Ok(Step::Pending)
        });
        assert_eq!(outcome.unwrap(), None);
        assert_eq!(calls, 0);
    }

    #[test]
    fn drain_propagates_errors() {
        let step = scripted(vec![Err(SubprocessError::OutputCaptureFailed(
            "boom".to_string(),
        ))]);
        assert!(matches!(
            drain_after_exit(far(), step),
            Err(SubprocessError::OutputCaptureFailed(_))
        ));
    }
}
