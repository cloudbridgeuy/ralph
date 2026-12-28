use crate::chat::sent::SentStyle;
use crate::chat::suggestion::SuggestionHighlighter;
use crate::chat::thread::fork_of;
use crate::clipboard::PASTE_IMAGE;
use ralph_core::chat_direct::direct_completions;
use ralph_core::chat_draft::{draft_below_separator, editor_prefill, Draft, NO_EDITOR};
use ralph_core::chat_edit_mode::{esc_clears_draft, esc_twice, EditMode as EditModeConfig};
use ralph_core::chat_hold::{hold_completions, HoldCompletion};
use ralph_core::chat_memory::Role;
use ralph_core::chat_nudge::nudge_completions;
use ralph_core::chat_path::{path_completion, path_word, PathRoot, MAX_READ};
use ralph_core::chat_spec::{
    completing_inbox_drop, spec_completions, thread_completion_names, CompletionFacts,
    SpecCompletion,
};
use ralph_core::chat_status::Status;
use ralph_core::chat_thread::ThreadId;
use ralph_core::chat_thread_id::ThreadRow;
use ralph_core::chat_view::{view_path_completion, view_path_query, DirEntry};
use ralph_core::inbox::{inbox_positions, Position};
use ralph_server::chat::memory::Store;
use ralph_server::chat::suggestion::SuggestionCell;
use ralph_server::disk_files::resolve;
use ralph_server::worker_mcp::Inbox;
use reedline::{
    default_emacs_keybindings, default_vi_insert_keybindings, default_vi_normal_keybindings,
    default_vi_visual_keybindings, Color, ColumnarMenu, Completer, CompletionResult, EditCommand,
    EditMode, Emacs, FileBackedHistory, KeyCode, KeyModifiers, Keybindings, MenuBuilder,
    PromptEditMode, PromptViMode, Reedline, ReedlineEvent, ReedlineMenu, ReedlineRawEvent, Span,
    Suggestion, Vi,
};
use std::ffi::{CStr, OsStr};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

pub(super) const OPEN_EDITOR: &str = "open-editor";
pub(super) const BACK_OUT: &str = "back-out-queue";
pub(super) const QUEUE_CTRL_C: &str = "queue-ctrl-c";
pub(super) const IDLE_CTRL_C: &str = "idle-ctrl-c";
pub(super) const STASH_DRAFT: &str = "stash-draft";
const HISTORY_FILE: &str = "history.txt";
const EDITOR_FILE: &str = "editor.md";
const HISTORY_CAPACITY: usize = 1000;
const COMPLETION_MENU: &str = "completion_menu";

pub(super) type ThreadSource =
    Box<dyn Fn() -> Result<(Option<ThreadId>, Vec<ThreadRow>), String> + Send>;

pub(super) struct ChatCompleter {
    pub(super) status: Box<dyn Fn() -> Status + Send>,
    pub(super) threads: ThreadSource,
    pub(super) inbox: Box<dyn Fn() -> Result<Vec<Position>, String> + Send>,
}

impl ChatCompleter {
    pub(super) fn local(
        status: Box<dyn Fn() -> Status + Send>,
        store: Option<PathBuf>,
        inbox: Arc<Inbox>,
    ) -> Self {
        Self {
            status,
            inbox: Box::new(move || {
                inbox
                    .ledger()
                    .map(|ledger| inbox_positions(ledger.entries().len()))
                    .map_err(|error| format!("Could not list inbox: {error}"))
            }),
            threads: Box::new(move || {
                let (main, current) = match store.as_deref().and_then(fork_of) {
                    Some((main, name)) => (Some(main), Some(name)),
                    None => (store.clone(), None),
                };
                let rows = main
                    .map(|main| ralph_server::chat::thread::rows(&main))
                    .unwrap_or_default();
                Ok((current, rows))
            }),
        }
    }
}

impl Completer for ChatCompleter {
    fn complete(&mut self, line: &str, pos: usize) -> CompletionResult {
        let suggestions = self.suggest(line, pos).unwrap_or_else(|error| {
            vec![Suggestion {
                description: Some(error),
                span: Span::new(pos, pos),
                ..Suggestion::default()
            }]
        });
        CompletionResult::fresh(suggestions)
    }
}

impl ChatCompleter {
    pub(super) fn suggest(&self, line: &str, pos: usize) -> Result<Vec<Suggestion>, String> {
        self.suggest_in(line, pos, &ralph_server::config::config_dir())
    }

    pub(super) fn suggest_in(
        &self,
        line: &str,
        pos: usize,
        config: &Path,
    ) -> Result<Vec<Suggestion>, String> {
        let status = (self.status)();
        let found = hold_completions(line, pos, &status)
            .or_else(|| nudge_completions(line, pos, &status))
            .or_else(|| direct_completions(line, pos, &status))
            .or_else(|| view_completions(line, pos))
            .map(SpecCompletion::from);
        let found = match found {
            Some(completion) => Some(completion),
            None => self
                .keyword_completions(line, pos, &status, config)?
                .or_else(|| {
                    if ralph_core::chat_help::Command::Tour
                        .args(line.trim_start())
                        .is_some()
                    {
                        return None;
                    }
                    path_completions(line, pos).map(SpecCompletion::from)
                }),
        };
        Ok(found
            .map(|completion| {
                let span = Span::new(completion.span.start, completion.span.end);
                completion
                    .values
                    .into_iter()
                    .map(|value| Suggestion {
                        value: value.text,
                        span,
                        append_whitespace: value.append_space,
                        ..Suggestion::default()
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn keyword_completions(
        &self,
        line: &str,
        pos: usize,
        status: &Status,
        config: &Path,
    ) -> Result<Option<SpecCompletion>, String> {
        let Some(before) = line.get(..pos).map(str::trim_start) else {
            return Ok(None);
        };
        if !before.starts_with('/') {
            return Ok(None);
        }
        let positions = if completing_inbox_drop(before) {
            (self.inbox)()?
        } else {
            Vec::new()
        };
        let (current, rows) = if ralph_core::chat_help::Command::Thread
            .args(before)
            .is_some()
        {
            (self.threads)()?
        } else {
            (None, Vec::new())
        };
        let threads = thread_completion_names(&rows, current.as_ref());
        let mut tours = Vec::new();
        let mut tour_workers = Vec::new();
        if let Some((typed, _)) = before
            .strip_prefix("/tour ")
            .and_then(|args| args.rsplit_once(char::is_whitespace))
        {
            let store = super::tour::store::Store::new(config);
            let error = |e| format!("Cannot list saved tours: {e}");
            match typed.split_whitespace().collect::<Vec<_>>().as_slice() {
                ["open" | "delete"] => tours = store.ids().map_err(error)?,
                ["list"] => tour_workers = store.workers().map_err(error)?,
                _ => {}
            }
        }
        let facts = CompletionFacts {
            tours: &tours,
            tour_workers: &tour_workers,
            current: current.as_ref(),
            threads: &threads,
            workers: &status.workers,
            inbox_positions: &positions,
        };
        Ok(spec_completions(line, pos, &facts))
    }
}

fn view_completions(line: &str, pos: usize) -> Option<HoldCompletion> {
    let query = view_path_query(line, pos)?;
    let dir = match query.dir.as_str() {
        "" => Path::new(".").to_path_buf(),
        typed => resolve(typed),
    };
    let entries: Vec<DirEntry> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| DirEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            is_dir: std::fs::metadata(entry.path()).is_ok_and(|meta| meta.is_dir()),
        })
        .collect();
    Some(view_path_completion(&query, &entries))
}

fn home_dir() -> Option<PathBuf> {
    let mut buffer = vec![0u8; 4096];
    let mut passwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let status = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            passwd.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut found,
        )
    };
    if status != 0 || found.is_null() {
        return None;
    }
    #[allow(
        unsafe_code,
        reason = "getpwuid_r succeeded, so passwd and pw_dir are valid"
    )]
    let dir = unsafe {
        let passwd = passwd.assume_init();
        if passwd.pw_dir.is_null() {
            return None;
        }
        CStr::from_ptr(passwd.pw_dir).to_bytes().to_vec()
    };
    Some(PathBuf::from(OsStr::from_bytes(&dir)))
}

fn path_completions(line: &str, pos: usize) -> Option<HoldCompletion> {
    let word = path_word(line, pos)?;
    let dir = match word.root {
        PathRoot::Cwd if word.dir().is_empty() => PathBuf::from("."),
        PathRoot::Cwd | PathRoot::Root => PathBuf::from(word.dir()),
        PathRoot::Home => home_dir()?.join(word.dir()),
    };
    let entries: Vec<DirEntry> = std::fs::read_dir(dir)
        .ok()?
        .take(MAX_READ)
        .filter_map(Result::ok)
        .map(|entry| DirEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            is_dir: std::fs::metadata(entry.path()).is_ok_and(|meta| meta.is_dir()),
        })
        .collect();
    Some(path_completion(&word, &entries))
}

pub(super) struct ChatEditMode {
    inner: Box<dyn EditMode>,
    esc_clears: bool,
    esc_pending: bool,
}

pub(super) fn esc_esc(esc_pending: bool, event: ReedlineEvent) -> (bool, ReedlineEvent) {
    let (pending, clear) = esc_twice(esc_pending, matches!(event, ReedlineEvent::Esc));
    match clear {
        true => (pending, ReedlineEvent::Edit(vec![EditCommand::Clear])),
        false => (pending, event),
    }
}

/// Vi visual mode is off: a key that entered it is answered with a switch
/// back to normal mode, before reedline reads the mode or paints.
pub(super) fn visual_reset(mode: PromptEditMode) -> Option<ReedlineEvent> {
    matches!(mode, PromptEditMode::Vi(PromptViMode::Visual)).then_some(ReedlineEvent::SwitchMode(
        PromptEditMode::Vi(PromptViMode::Normal),
    ))
}

impl EditMode for ChatEditMode {
    fn parse_event(&mut self, event: ReedlineRawEvent) -> ReedlineEvent {
        let event = self.inner.parse_event(event);
        if let Some(reset) = visual_reset(self.inner.edit_mode()) {
            self.inner.handle_mode_specific_event(reset);
            return ReedlineEvent::None;
        }
        if !self.esc_clears {
            return event;
        }
        let (esc_pending, event) = esc_esc(self.esc_pending, event);
        self.esc_pending = esc_pending;
        event
    }

    fn edit_mode(&self) -> PromptEditMode {
        self.inner.edit_mode()
    }
}

fn add_chat_bindings(keybindings: &mut Keybindings) {
    for (modifier, key_code) in [
        (KeyModifiers::ALT, KeyCode::Enter),
        (KeyModifiers::CONTROL, KeyCode::Char('j')),
    ] {
        keybindings.add_binding(
            modifier,
            key_code,
            ReedlineEvent::Edit(vec![EditCommand::InsertNewline]),
        );
    }
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('v'),
        ReedlineEvent::ExecuteHostCommand(PASTE_IMAGE.to_string()),
    );
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('g'),
        ReedlineEvent::ExecuteHostCommand(OPEN_EDITOR.to_string()),
    );
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('o'),
        ReedlineEvent::Edit(vec![EditCommand::Redo]),
    );
    keybindings.add_binding(
        KeyModifiers::NONE,
        KeyCode::Tab,
        ReedlineEvent::UntilFound(vec![
            ReedlineEvent::Menu(COMPLETION_MENU.to_string()),
            ReedlineEvent::MenuNext,
        ]),
    );
    keybindings.add_binding(
        KeyModifiers::SHIFT,
        KeyCode::BackTab,
        ReedlineEvent::MenuPrevious,
    );
}

pub(super) fn emacs_keybindings() -> Keybindings {
    let mut keybindings = default_emacs_keybindings();
    add_chat_bindings(&mut keybindings);
    keybindings
}

/// Insert and normal keymaps for vi mode. Ctrl-U clears the draft in both,
/// since Esc leaves insert mode there.
pub(super) fn vi_keybindings() -> (Keybindings, Keybindings) {
    let clear = ReedlineEvent::Edit(vec![EditCommand::Clear]);
    let mut insert = default_vi_insert_keybindings();
    add_chat_bindings(&mut insert);
    insert.add_binding(KeyModifiers::CONTROL, KeyCode::Char('u'), clear.clone());
    let mut normal = default_vi_normal_keybindings();
    normal.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('g'),
        ReedlineEvent::ExecuteHostCommand(OPEN_EDITOR.to_string()),
    );
    normal.add_binding(KeyModifiers::CONTROL, KeyCode::Char('u'), clear);
    (insert, normal)
}

pub(super) fn edit_mode(mode: EditModeConfig) -> ChatEditMode {
    edit_mode_with(mode, idle_bindings, idle_typing_bindings)
}

pub(super) fn connect_edit_mode(mode: EditModeConfig) -> ChatEditMode {
    edit_mode_with(mode, |_| {}, idle_typing_bindings)
}

pub(super) fn queue_bindings(keybindings: &mut Keybindings) {
    keybindings.remove_binding(KeyModifiers::CONTROL, KeyCode::Char('v'));
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('q'),
        ReedlineEvent::ExecuteHostCommand(BACK_OUT.to_string()),
    );
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('c'),
        ReedlineEvent::ExecuteHostCommand(QUEUE_CTRL_C.to_string()),
    );
}

fn idle_bindings(keybindings: &mut Keybindings) {
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('c'),
        ReedlineEvent::ExecuteHostCommand(IDLE_CTRL_C.to_string()),
    );
}

pub(super) fn idle_typing_bindings(keybindings: &mut Keybindings) {
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('q'),
        ReedlineEvent::ExecuteHostCommand(STASH_DRAFT.to_string()),
    );
}

fn edit_mode_with(
    mode: EditModeConfig,
    every: fn(&mut Keybindings),
    typing: fn(&mut Keybindings),
) -> ChatEditMode {
    let inner: Box<dyn EditMode> = match mode {
        EditModeConfig::Emacs => {
            let mut keybindings = emacs_keybindings();
            every(&mut keybindings);
            typing(&mut keybindings);
            Box::new(Emacs::new(keybindings))
        }
        EditModeConfig::Vi => {
            let (mut insert, mut normal) = vi_keybindings();
            every(&mut insert);
            typing(&mut insert);
            every(&mut normal);
            Box::new(Vi::new(insert, normal, default_vi_visual_keybindings()))
        }
    };
    ChatEditMode {
        inner,
        esc_clears: esc_clears_draft(mode),
        esc_pending: false,
    }
}

pub(super) fn history(store_dir: &Path) -> Result<FileBackedHistory, Box<dyn std::error::Error>> {
    Ok(FileBackedHistory::with_file(
        HISTORY_CAPACITY,
        store_dir.join(HISTORY_FILE),
    )?)
}

pub(super) fn build_editor(
    history: FileBackedHistory,
    mode: ChatEditMode,
    highlighter: Option<SuggestionHighlighter>,
    completer: ChatCompleter,
) -> Reedline {
    let editor = Reedline::create()
        .with_history(Box::new(history))
        .with_edit_mode(Box::new(mode))
        .with_completer(Box::new(completer))
        .with_menu(ReedlineMenu::EngineCompleter(Box::new(
            ColumnarMenu::default().with_name(COMPLETION_MENU),
        )))
        .use_bracketed_paste(true);
    match highlighter {
        Some(highlighter) => editor.with_highlighter(Box::new(highlighter)),
        None => editor,
    }
}

pub(super) fn build_queue_editor(mode: EditModeConfig, sent_style: SentStyle) -> Reedline {
    Reedline::create()
        .with_edit_mode(Box::new(edit_mode_with(mode, queue_bindings, |_| {})))
        .with_highlighter(Box::new(SuggestionHighlighter::new(
            SuggestionCell::default(),
            Color::Default,
            sent_style,
        )))
        .with_submit_highlighter(Box::new(sent_style))
        .with_suspend_on_submit(true)
        .use_bracketed_paste(true)
}

pub(super) fn edit_draft(
    editor: &mut Reedline,
    store_dir: &Path,
    argv: &[String],
) -> io::Result<()> {
    let (entries, _) = Store::new(store_dir.to_path_buf()).load()?;
    let reply = entries
        .iter()
        .rev()
        .find(|entry| entry.role == Role::Assistant)
        .map_or("", |entry| entry.text.as_str());
    let prefill = editor_prefill(reply, editor.current_buffer_contents());
    edit_text(editor, store_dir, argv, &prefill)
}

pub(super) fn edit_queue_draft(
    editor: &mut Reedline,
    store_dir: &Path,
    argv: &[String],
) -> io::Result<()> {
    let draft = editor.current_buffer_contents().to_string();
    edit_text(editor, store_dir, argv, &draft)
}

pub(super) fn edit_draft_with_reply(
    editor: &mut Reedline,
    reply: &str,
    argv: &[String],
) -> io::Result<()> {
    let prefill = editor_prefill(reply, editor.current_buffer_contents());
    edit_temp_into(editor, argv, &prefill)
}

pub(super) fn edit_queue_draft_temp(editor: &mut Reedline, argv: &[String]) -> io::Result<()> {
    let draft = editor.current_buffer_contents().to_string();
    edit_temp_into(editor, argv, &draft)
}

pub(super) fn edit_temp_file(argv: &[String], suffix: &str, content: &str) -> io::Result<String> {
    let mut temp = tempfile::Builder::new()
        .prefix("ralph-edit-")
        .suffix(suffix)
        .tempfile()?;
    io::Write::write_all(&mut temp, content.as_bytes())?;
    let path = temp.into_temp_path();
    open_in_editor(argv, &path)?;
    std::fs::read_to_string(&path)
}

pub(super) fn edited_draft(argv: &[String], prefill: &str) -> io::Result<Option<Draft>> {
    let edited = edit_temp_file(argv, ".md", prefill)?;
    Ok(Draft::parse(&draft_below_separator(&edited)))
}

fn edit_temp_into(editor: &mut Reedline, argv: &[String], prefill: &str) -> io::Result<()> {
    if let Some(draft) = edited_draft(argv, prefill)? {
        editor.run_edit_commands(&[
            EditCommand::Clear,
            EditCommand::InsertString(draft.as_str().to_string()),
        ]);
    }
    Ok(())
}

fn edit_text(
    editor: &mut Reedline,
    store_dir: &Path,
    argv: &[String],
    prefill: &str,
) -> io::Result<()> {
    let path = store_dir.join(EDITOR_FILE);
    std::fs::write(&path, prefill)?;
    open_in_editor(argv, &path)?;
    let draft = draft_below_separator(&std::fs::read_to_string(&path)?);
    if !draft.is_empty() {
        editor.run_edit_commands(&[EditCommand::Clear, EditCommand::InsertString(draft)]);
    }
    Ok(())
}

pub(super) fn open_in_editor(argv: &[String], path: &Path) -> io::Result<()> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::other(NO_EDITOR))?;
    let mut command = Command::new(program);
    command.args(args).arg(path);
    wait_for_editor(&mut command)
}

pub(super) fn wait_for_editor(command: &mut Command) -> io::Result<()> {
    ralph_server::subprocess::default_sigttou_in(command);
    let status = command.status()?;
    if !status.success() {
        return Err(io::Error::other(format!("editor exited with {status}")));
    }
    Ok(())
}

#[cfg(test)]
pub(in crate::chat) fn completion_test_status(id: &str) -> Status {
    use ralph_core::chat_status::{WorkerActivity, WorkerState};
    use ralph_core::workers_view::RowState;
    Status {
        workers: vec![WorkerState {
            id: id.into(),
            state: RowState::Live(WorkerActivity::Idle),
        }],
        ..Status::default()
    }
}

#[cfg(test)]
pub(in crate::chat) fn completion_test_completer(
    selected: Arc<std::sync::Mutex<&'static str>>,
) -> ChatCompleter {
    ChatCompleter {
        status: Box::new(move || completion_test_status(&selected.lock().unwrap())),
        threads: Box::new(|| Err("unexpected thread lookup".into())),
        inbox: Box::new(|| Err("unexpected inbox lookup".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn appending(line: &str) -> Vec<String> {
        ["sh", "-c", &format!("echo '{line}' >> \"$1\""), "sh"]
            .map(String::from)
            .to_vec()
    }

    #[test]
    fn with_no_editor_the_error_names_the_config_key_and_the_variable() {
        let error = open_in_editor(&[], Path::new("draft.md"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("[chat] editor in config.toml"), "{error}");
        assert!(error.contains("$EDITOR"), "{error}");
    }

    #[test]
    fn edited_draft_returns_what_the_editor_left_below_the_separator() {
        let prefill = editor_prefill("reply", "mine\n");
        let edited = edited_draft(&appending("added"), &prefill).unwrap();
        assert_eq!(edited, Draft::parse("mine\nadded"));
    }

    #[test]
    fn edited_draft_is_none_when_nothing_is_below_the_separator() {
        let prefill = editor_prefill("reply", "");
        let edited = edited_draft(&["true".to_string()], &prefill).unwrap();
        assert_eq!(edited, None);
    }

    #[test]
    fn inbox_drop_completion_reads_live_local_inbox() {
        use ralph_core::inbox::Pick;
        use ralph_core::worker::{Report, INBOX_DIR};
        use ralph_server::worker_mcp::Inbox;

        let dir = tempfile::tempdir().unwrap();
        let inbox = std::sync::Arc::new(Inbox::new(dir.path().join(INBOX_DIR)));
        for worker in ["w1", "w2"] {
            let report: Report = serde_json::from_value(serde_json::json!({
                "worker": worker, "at": "2026-01-01T00:00:00Z", "status": "done", "text": "done"
            }))
            .unwrap();
            inbox.post(&report, 1).unwrap();
        }
        let completer = ChatCompleter::local(
            Box::new(Status::default),
            Some(dir.path().to_path_buf()),
            std::sync::Arc::clone(&inbox),
        );
        let values = || {
            completer
                .suggest("/inbox drop ", 12)
                .unwrap()
                .into_iter()
                .map(|v| v.value)
                .collect::<Vec<_>>()
        };
        assert_eq!(values(), ["--all", "1", "2"]);
        inbox.drop_report(Pick::At("1".parse().unwrap())).unwrap();
        assert_eq!(values(), ["--all", "1"]);
    }

    #[test]
    fn local_tab_uses_the_new_threads_workers_after_switching() {
        use std::sync::Mutex;
        let state = Arc::new(Mutex::new("ONE-1"));
        let completer = completion_test_completer(Arc::clone(&state));
        let suggest = |line: &str| completer.suggest(line, line.len()).unwrap();
        let command = suggest("/op");
        assert!(command
            .iter()
            .any(|s| s.value == "/open" && s.append_whitespace && s.span == Span::new(0, 3)));
        assert_eq!(
            suggest("/open ")
                .iter()
                .map(|s| s.value.as_str())
                .collect::<Vec<_>>(),
            ["ONE-1"]
        );
        assert_eq!(suggest("/open ONE")[0].value, "ONE-1");
        assert!(suggest("/open ONE-1 ").is_empty());
        *state.lock().unwrap() = "TWO-2";
        assert_eq!(
            suggest("/open ")
                .iter()
                .map(|s| s.value.as_str())
                .collect::<Vec<_>>(),
            ["TWO-2"]
        );
    }
}
