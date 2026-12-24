use super::bar::RemoteBar;
use super::display::Redraw;
use super::early::EarlyKeys;
use super::history::RemoteHistory;
use super::hold::fill_prompt;
use super::idle::{self, lock, Wire};
use super::local::colored;
use super::prompt::ConnectPrompt;
use super::{greet, RemoteSession};
use crate::chat::editor::{
    build_editor, connect_edit_mode, edit_draft_with_reply, ChatCompleter, OPEN_EDITOR, STASH_DRAFT,
};
use crate::chat::prompt::screen_columns;
use crate::chat::queue::draft_with_typed;
use crate::chat::recap::write_lines;
use crate::chat::sent::SentStyle;
use crate::chat::suggestion::SuggestionHighlighter;
use crate::chat::PROMPT_ROWS;
use crate::clipboard::{read_image_bytes, PASTE_IMAGE};
use crate::highlight::ThemeConfig;
use crate::input_theme::{suggestion_color, to_reedline};
use crate::signal;
use crate::theme_slots::ResolveColors;
use crate::warn::print_above_prompt;
use ralph_core::attachment::{next_number, placeholder};
use ralph_core::chat_edit_mode::resolve_edit_mode;
use ralph_core::chat_help::Command;
use ralph_core::chat_recap::render_recap;
use ralph_core::chat_status::Status;
use ralph_core::chat_thread::{resolve, Accepts, ThreadRef};
use ralph_core::inbox::listed_positions;
use ralph_core::serve_access::ConnectTarget;
use ralph_core::serve_remote::{chunk_bytes, BlobChunk, RemotePath, Sha256Hex};
use ralph_server::chat::serve_proto::{
    encode_frame, AttachmentMsg, ClientMsg, HistoryOp, ServerMsg,
};
use ralph_server::chat::suggestion::SuggestionCell;
use ralph_server::warn::{notice, warn, warn_if_err, warn_once};
use reedline::{EditCommand, ExternalPrinter, FileBackedHistory, History, Reedline, Signal};
use std::error::Error;
use std::io;
use std::num::NonZeroUsize;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub(in crate::chat) struct PromptSetup {
    pub(in crate::chat) prefixes: bool,
    pub(in crate::chat) recap: bool,
    pub(in crate::chat) wrap_cap: Option<usize>,
    pub(in crate::chat) thinking: ralph_core::chat_thinking::ThinkingMode,
    pub(in crate::chat) pair: Option<ralph_core::chat_pair::PairId>,
}

pub(super) struct PromptEditor<'a> {
    remote: &'a RemoteSession,
    line: Reedline,
    prompt: ConnectPrompt,
    early: EarlyKeys,
    above: SyncSender<String>,
    thread: Option<ThreadRef>,
    saves_history: bool,
    submitted: bool,
    redraw: Option<Redraw>,
}

pub(super) fn remote_completer(
    wire: Arc<Mutex<Wire>>,
    target: ConnectTarget,
    thread: Option<ThreadRef>,
) -> ChatCompleter {
    let inbox_target = target.clone();
    let inbox_thread = thread.clone();
    ChatCompleter {
        inbox: Box::new(move || {
            let request = ClientMsg::Command {
                thread: inbox_thread.clone(),
                line: "/inbox list".into(),
                width: 80,
                links: Default::default(),
            };
            let positions = match RemoteSession::side(&inbox_target, &request) {
                Ok(ServerMsg::Screen(screen)) => listed_positions(&screen.text),
                Ok(ServerMsg::Error { message }) => {
                    return Err(format!("Could not list inbox: {message}"))
                }
                Ok(_) => None,
                Err(error) => return Err(format!("Could not list inbox: {error}")),
            };
            positions.ok_or_else(|| "Could not list inbox: unexpected reply".into())
        }),
        status: Box::new(move || {
            lock(&wire)
                .bar()
                .cloned()
                .map(Status::from)
                .unwrap_or_default()
        }),
        threads: Box::new(move || {
            let rows = match RemoteSession::side(&target, &ClientMsg::Threads) {
                Ok(ServerMsg::Threads { rows }) => rows,
                Ok(ServerMsg::Error { message }) => {
                    return Err(format!("Could not list threads: {message}"))
                }
                Ok(_) => return Err("Could not list threads: unexpected reply".into()),
                Err(error) => return Err(format!("Could not list threads: {error}")),
            };
            let current = thread
                .as_ref()
                .and_then(|typed| resolve(typed, &rows, Accepts::OPEN).ok());
            Ok((current, rows))
        }),
    }
}

fn load_remote_history(
    remote: &RemoteSession,
    thread: Option<ThreadRef>,
) -> Result<RemoteHistory, Box<dyn Error>> {
    let request = ClientMsg::History {
        thread: thread.clone(),
        op: HistoryOp::Load,
    };
    let Some(reply) = remote.ask(&request)? else {
        return Err("the client is stopping".into());
    };
    match reply {
        ServerMsg::History { lines } => Ok(RemoteHistory::for_socket(
            remote.target.clone(),
            thread,
            lines,
        )),
        ServerMsg::Error { message } => Err(message.into()),
        _ => Err("ralph serve did not answer the history request".into()),
    }
}

pub(super) fn sent_style(theme: &ThemeConfig, color: bool) -> SentStyle {
    SentStyle::new(color.then(|| to_reedline(theme.ui().ask_header)))
}

pub(super) fn recap(remote: &RemoteSession) -> Result<(), Box<dyn Error>> {
    let mut out = Vec::new();
    let recapped = recap_to(remote, &mut out);
    remote.printer.text(&String::from_utf8_lossy(&out));
    recapped
}

pub(super) fn recap_to(
    remote: &RemoteSession,
    out: &mut dyn io::Write,
) -> Result<(), Box<dyn Error>> {
    let thread = remote.attached.borrow().clone();
    let Some(reply) = remote.ask(&ClientMsg::Recap { thread })? else {
        return Ok(());
    };
    let data = match reply {
        ServerMsg::Recap { data } => data,
        ServerMsg::Error { message } => return Err(message.into()),
        _ => return Err("ralph serve did not answer the recap request".into()),
    };
    let Some(data) = data else {
        return Ok(());
    };
    let theme = ThemeConfig::from_config_and_env();
    let lines = render_recap(&data, chrono::Utc::now(), screen_columns());
    Ok(write_lines(
        &lines,
        sent_style(&theme, colored(remote.stdout_is_tty)),
        out,
    )?)
}

pub(super) fn upload_image_bytes(
    target: &ConnectTarget,
    thread: Option<ThreadRef>,
    bytes: &[u8],
) -> Result<RemotePath, String> {
    let mut wire = greet(target, signal::is_terminated)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "upload cancelled".to_string())?;
    let mut next_id = 2u64;
    let mut exchange = |msg: &ClientMsg| -> Result<ServerMsg, String> {
        let id = next_id;
        next_id += 1;
        wire.send(&encode_frame(id, msg))
            .map_err(|error| error.to_string())?;
        loop {
            match wire.next().map_err(|error| error.to_string())? {
                Some(ServerMsg::Error { message }) => return Err(message),
                Some(reply) if super::read_push(&reply).is_none() => return Ok(reply),
                Some(_) | None => {}
            }
        }
    };
    let begin = ClientMsg::Attachment(AttachmentMsg::Begin {
        thread,
        bytes: bytes.len(),
        sha256: Sha256Hex::of_bytes(bytes),
    });
    exchange(&begin)?;
    for chunk in chunk_bytes(bytes) {
        let BlobChunk::Base64(data_b64) = chunk else {
            continue;
        };
        exchange(&ClientMsg::Attachment(AttachmentMsg::Chunk { data_b64 }))?;
    }
    match exchange(&ClientMsg::Attachment(AttachmentMsg::Commit))? {
        ServerMsg::Attachment { path } => Ok(path),
        _ => Err("ralph serve did not return an attachment path".to_string()),
    }
}

#[derive(Debug)]
pub(in crate::chat) enum PasteError {
    NoImage,
    Clipboard(io::Error),
    Upload(String),
}

impl std::fmt::Display for PasteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoImage => f.write_str("No image on the clipboard."),
            Self::Clipboard(error) => write!(f, "Image paste failed: {error}"),
            Self::Upload(error) => write!(f, "Image paste failed: {error}"),
        }
    }
}

pub(in crate::chat) fn pasted_text(
    read: impl FnOnce() -> io::Result<Option<Vec<u8>>>,
    upload: impl FnOnce(&[u8]) -> Result<RemotePath, String>,
    draft: &str,
) -> Result<String, PasteError> {
    let bytes = read()
        .map_err(PasteError::Clipboard)?
        .ok_or(PasteError::NoImage)?;
    let path = upload(&bytes).map_err(PasteError::Upload)?;
    Ok(placeholder(next_number(draft), path.as_str()))
}

fn pasted_image_text(
    target: &ConnectTarget,
    thread: Option<ThreadRef>,
    draft: &str,
) -> Result<String, PasteError> {
    pasted_text(
        read_image_bytes,
        |bytes| upload_image_bytes(target, thread, bytes),
        draft,
    )
}

fn paste_remote_image(
    line: &mut Reedline,
    target: &ConnectTarget,
    thread: Option<ThreadRef>,
) -> Option<String> {
    match pasted_image_text(target, thread, line.current_buffer_contents()) {
        Ok(text) => {
            line.run_edit_commands(&[EditCommand::InsertString(text)]);
            None
        }
        Err(error) => Some(error.to_string()),
    }
}

impl<'a> PromptEditor<'a> {
    pub(super) fn new(
        remote: &'a RemoteSession,
        setup: &PromptSetup,
        break_flag: &Arc<AtomicBool>,
    ) -> Self {
        let config = &remote.config;
        let (mode, mode_warning) = resolve_edit_mode(config.chat.edit_mode.as_deref());
        mode_warning.iter().for_each(warn);
        let color = colored(remote.stdout_is_tty);
        let theme = ThemeConfig::from_config_and_env();
        let sent = sent_style(&theme, color);
        let highlighter = suggestion_color(&config.theme.input.resolve().0, color)
            .map(|shade| SuggestionHighlighter::new(SuggestionCell::default(), shade, sent));
        let printer = ExternalPrinter::new(PROMPT_ROWS);
        let above = printer.sender();
        let wire = Arc::clone(&remote.stream);
        let (target, alert) = (remote.target.clone(), remote.alert.clone());
        let mut line = build_editor(
            FileBackedHistory::default(),
            connect_edit_mode(mode),
            highlighter,
            remote_completer(Arc::clone(&remote.stream), remote.target.clone(), None),
        )
        .with_submit_highlighter(Box::new(sent))
        .with_wrap_width(
            setup
                .wrap_cap
                .map(|cap| u16::try_from(cap).unwrap_or(u16::MAX)),
        )
        .with_break_signal(Arc::clone(break_flag))
        .with_external_printer(printer);
        let repaint = line.repaint_signal();
        let early = EarlyKeys::new(break_flag);
        let painted = early.clone();
        let term = Arc::clone(&remote.shown.term);
        let line = line.with_idle_callback(Box::new(move || {
            painted.collect_once_painted();
            let before = lock(&wire).bar().cloned();
            idle::listen(&wire, &target, &alert);
            let fresh = lock(&wire).fresh_bar().cloned();
            term.follow(fresh.as_ref());
            let mut changed = alert.sync();
            if let Some(bar) = fresh {
                changed |= alert.sync_remote(bar.mute);
            }
            if changed || lock(&wire).bar() != before.as_ref() {
                repaint.request_repaint();
            }
        }));
        let mut prompt = Self {
            remote,
            line,
            prompt: ConnectPrompt::new(setup.prefixes).with_bar(RemoteBar::new(remote)),
            early,
            above,
            thread: None,
            saves_history: false,
            submitted: false,
            redraw: None,
        };
        prompt.open_store();
        prompt
    }

    fn open_store(&mut self) {
        let _ = self.line.sync_history();
        self.thread = self.remote.attached.borrow().clone();
        let color = colored(self.remote.stdout_is_tty);
        self.redraw = self.remote.pair.is_none().then(|| {
            self.remote.shown.redraw(
                self.remote.target.clone(),
                self.thread.clone(),
                color,
                self.above.clone(),
            )
        });
        let opened = load_remote_history(self.remote, self.thread.clone());
        self.saves_history = opened.is_ok();
        let saved: Box<dyn History> = match opened {
            Ok(history) => Box::new(history),
            Err(error) => {
                let text = format!("Using a prompt without saved history: {error}");
                warn_once("connect-history", text);
                Box::new(FileBackedHistory::default())
            }
        };
        let completer = remote_completer(
            Arc::clone(&self.remote.stream),
            self.remote.target.clone(),
            self.thread.clone(),
        );
        let line = std::mem::replace(&mut self.line, Reedline::create());
        self.line = line.with_history(saved).with_completer(Box::new(completer));
    }

    pub(super) fn read(&mut self) -> io::Result<Signal> {
        self.remote.typing.save_sent(self.line.history_mut());
        if *self.remote.attached.borrow() != self.thread {
            self.open_store();
        }
        lock(&self.remote.stream)
            .live
            .watch(self.thread.clone(), Instant::now());
        self.remote.queued_to_draft();
        let was_empty = self.line.current_buffer_contents().is_empty();
        let prefill = self.remote.prefill.take();
        fill_prompt(&mut self.line, prefill.as_deref());
        let answers = prefill.as_deref().and_then(|l| Command::Answer.args(l));
        if std::mem::take(&mut self.submitted) && answers.is_none() {
            self.remote.stash.restore(&mut self.line);
        }
        self.early
            .arm(was_empty && !self.line.current_buffer_contents().is_empty());
        warn_if_err(self.line.sync_history(), "Failed to save chat history");
        print_above_prompt(Some(self.above.clone()));
        let remote = self.remote;
        let read = remote.shown.at_prompt(|| loop {
            match self.line.read_line(&self.prompt) {
                Ok(Signal::HostCommand(command)) => self.run_key(&command),
                Ok(Signal::ExternalBreak(draft)) if !signal::is_terminated() => {
                    match self.early.take() {
                        Some(typed) => self.give_back(draft, prefill.as_ref(), &typed),
                        None => break Ok(Signal::ExternalBreak(draft)),
                    }
                }
                read => break read,
            }
        });
        print_above_prompt(None);
        self.submitted = matches!(read, Ok(Signal::Success(_)));
        read
    }

    fn give_back(&mut self, draft: String, prefill: Option<&String>, typed: &str) {
        let is_suggestion = !self.remote.typing.stopped.get() && prefill == Some(&draft);
        let draft = (!is_suggestion).then_some(draft);
        if let Some(text) = draft_with_typed(draft, typed) {
            self.line
                .run_edit_commands(&[EditCommand::Clear, EditCommand::InsertString(text)]);
        }
    }

    fn run_key(&mut self, command: &str) {
        let refusal = match command {
            OPEN_EDITOR => {
                let thread = self.thread.clone();
                let reply = match self.remote.ask(&ClientMsg::Reprint {
                    thread,
                    nth: NonZeroUsize::MIN,
                }) {
                    Ok(Some(ServerMsg::Reprint { reprint })) => reprint.markdown,
                    _ => String::new(),
                };
                edit_draft_with_reply(&mut self.line, &reply, &self.remote.editor)
                    .err()
                    .map(|error| format!("Editor failed: {error}"))
            }
            STASH_DRAFT if !self.saves_history => Some("Ctrl-Q needs saved history.".to_string()),
            STASH_DRAFT => {
                self.remote.stash.push(&mut self.line);
                None
            }
            PASTE_IMAGE => {
                paste_remote_image(&mut self.line, &self.remote.target, self.thread.clone())
            }
            _ => None,
        };
        refusal.iter().for_each(notice);
    }

    pub(super) fn save_unsent(&mut self) {
        self.remote.typing.save_unsent(self.line.history_mut());
        if let Some(saved) = self.remote.stash.save(self.line.history_mut()) {
            notice(saved);
        }
        warn_if_err(self.line.sync_history(), "Failed to save chat history");
    }

    #[cfg(test)]
    pub(super) fn saves_history(&self) -> bool {
        self.saves_history
    }

    #[cfg(test)]
    pub(super) fn trigger_key(&mut self, command: &str) {
        self.run_key(command);
    }

    #[cfg(test)]
    pub(super) fn buffer_mut(&mut self) -> &mut Reedline {
        &mut self.line
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::at;
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn a_failed_thread_lookup_is_an_error_not_an_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        let (client, _server) = UnixStream::pair().unwrap();
        let wire = Arc::new(Mutex::new(Wire::new(client)));
        let completer = remote_completer(wire, at(&dir.path().join("gone.sock")), None);
        let error = completer.suggest("/thread switch ", 15).unwrap_err();
        assert!(error.starts_with("Could not list threads"), "{error}");
    }

    #[test]
    fn inbox_drop_completion_reports_lookup_failure() {
        let dir = tempfile::tempdir().unwrap();
        let (client, _server) = UnixStream::pair().unwrap();
        let wire = Arc::new(Mutex::new(Wire::new(client)));
        let completer = remote_completer(wire, at(&dir.path().join("gone.sock")), None);
        let line = "/inbox drop ";
        let error = completer.suggest(line, line.len()).unwrap_err();
        assert!(error.starts_with("Could not list inbox"), "{error}");
    }

    #[test]
    fn connected_open_completes_without_listing_threads() {
        use crate::chat::editor::completion_test_status;
        use ralph_core::program_status::Phase;
        use ralph_server::chat::serve_proto::{status_frame, BAR_ID};
        let dir = tempfile::tempdir().unwrap();
        let (client, _server) = UnixStream::pair().unwrap();
        let wire = Arc::new(Mutex::new(Wire::new(client)));
        let completer =
            remote_completer(Arc::clone(&wire), at(&dir.path().join("gone.sock")), None);
        let update = |id: &str| {
            let status = completion_test_status(id);
            wire.lock()
                .unwrap()
                .live
                .takes(BAR_ID, &status_frame(&status, 0, Phase::Prompt));
        };
        let suggest = |line: &str| completer.suggest(line, line.len()).unwrap();
        update("ONE-1");
        assert!(suggest("/op")
            .iter()
            .any(|s| s.value == "/open" && s.append_whitespace));
        assert_eq!(
            suggest("/open ")
                .iter()
                .map(|s| s.value.as_str())
                .collect::<Vec<_>>(),
            ["ONE-1"]
        );
        assert_eq!(suggest("/open ONE")[0].value, "ONE-1");
        assert!(suggest("/open ONE-1 ").is_empty());
        update("TWO-2");
        assert_eq!(
            suggest("/open ")
                .iter()
                .map(|s| s.value.as_str())
                .collect::<Vec<_>>(),
            ["TWO-2"]
        );
    }
}
