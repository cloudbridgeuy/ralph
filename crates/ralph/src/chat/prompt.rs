use crate::ansi::{DIM, RESET};
use crate::chat::editor::{edit_draft, IDLE_CTRL_C, OPEN_EDITOR, STASH_DRAFT};
use crate::chat::keys::answer_oldest_worker;
use crate::chat::resize::Resize;
use crate::chat::sent::SentStyle;
use crate::chat::stash::DraftStash;
use crate::chat::statusbar::StatusBar;
use crate::chat::switch::ChatExit;
use crate::clipboard::{paste_image, PASTE_IMAGE};
use crate::highlight::{ThemeConfig, ThemeError};
use crate::render::wrap_width;
use crate::signal::is_terminated;
use crate::spinner::SpinnerSessionInfo;
use crate::turn_sink::TerminalSink;
use ralph_core::chat_close::{idle_step, IdleSignal, IdleStep};
use ralph_core::chat_edit_mode::{prompt_indicator, PromptMode};
use ralph_core::chat_hold::hold_targets;
use ralph_core::chat_status::{
    footer, mode_label, priority_footer, route_input, EmptySubmit, Route,
};
use ralph_core::chat_thread_auto::close_footer;
use ralph_core::status_queue::QueueCell;
use ralph_core::turn_event::TurnSink;
use ralph_core::worker::{Choice, Grants, ATTACHMENTS_DIR};
use ralph_server::chat::monitor::Monitor;
use ralph_server::subprocess::OutputGate;
use reedline::{
    EditCommand, InputPrefixDisplay, Prompt, PromptEditMode, PromptHistorySearch,
    PromptHistorySearchStatus, PromptViMode, Reedline, Signal, DEFAULT_MULTILINE_INDICATOR,
};
use std::borrow::Cow;
use std::cell::RefCell;
use std::io::{self, ErrorKind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const DEFAULT_TERMINAL_WIDTH: usize = 80;

pub(super) struct ChatPrompt {
    pub(super) monitor: Arc<Monitor>,
    pub(super) color: bool,
    pub(super) bar: StatusBar,
    pub(super) notice: RefCell<Option<String>>,
    pub(super) editor: Vec<String>,
    pub(super) empty_submit: EmptySubmit,
    pub(super) sent_style: SentStyle,
    pub(super) prompt_prefixes: bool,
}

impl ChatPrompt {
    pub(super) fn dim(&self, line: &str) -> String {
        dim_line(line, self.color)
    }
}

pub(super) fn dim_line(line: &str, color: bool) -> String {
    if color {
        format!("{DIM}{line}{RESET}\n")
    } else {
        format!("{line}\n")
    }
}

pub(super) type Columns = fn() -> usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct HoldSize {
    pub width: usize,
    pub dimensions: ralph_core::chat_hold_progress::Dimensions,
}

pub(super) fn hold_size() -> HoldSize {
    let (columns, height) = crossterm::terminal::size()
        .map(|(width, height)| (usize::from(width), std::num::NonZeroU16::new(height)))
        .unwrap_or((DEFAULT_TERMINAL_WIDTH, None));
    HoldSize {
        width: wrap_width(columns),
        dimensions: ralph_core::chat_hold_progress::Dimensions { columns, height },
    }
}

pub(super) fn terminal_columns() -> usize {
    crossterm::terminal::size()
        .map(|(w, _)| usize::from(w))
        .unwrap_or(DEFAULT_TERMINAL_WIDTH)
}

pub(super) fn screen_columns() -> usize {
    wrap_width(terminal_columns())
}

fn chat_session_info() -> SpinnerSessionInfo {
    SpinnerSessionInfo {
        persona: Some("chat".into()),
    }
}

pub(super) fn turn_output(
    theme: &ThemeConfig,
    reply_width: Arc<Resize>,
    grants: Grants,
    spec_ui: bool,
    thinking: ralph_core::chat_thinking::ThinkingMode,
) -> Result<(Arc<OutputGate>, Arc<dyn TurnSink>), ThemeError> {
    let gate = Arc::new(OutputGate::with_grants(grants));
    let sink = TerminalSink::new(Some(Arc::clone(&gate)), theme, screen_columns)?
        .with_session(chat_session_info())
        .with_reply_width(reply_width)
        .with_thinking(thinking)
        .with_spec_ui(spec_ui);
    Ok((gate, Arc::new(sink)))
}

impl ChatPrompt {
    pub(super) fn echo(&self, text: &str) -> String {
        sent_echo(
            &self.bar.line(&self.monitor.status(), screen_columns()),
            if self.prompt_prefixes {
                indicator_for(PromptEditMode::Default)
            } else {
                ""
            },
            if self.prompt_prefixes {
                DEFAULT_MULTILINE_INDICATOR
            } else {
                ""
            },
            text,
            self.sent_style,
        )
    }
}

pub(super) fn mode_for(edit_mode: &PromptEditMode) -> PromptMode {
    match edit_mode {
        PromptEditMode::Vi(PromptViMode::Insert) => PromptMode::ViInsert,
        PromptEditMode::Vi(PromptViMode::Normal) => PromptMode::ViNormal,
        _ => PromptMode::Emacs,
    }
}

fn indicator_for(edit_mode: PromptEditMode) -> &'static str {
    prompt_indicator(mode_for(&edit_mode))
}

pub(super) fn sent_echo(
    bar: &str,
    indicator: &str,
    continuation: &str,
    text: &str,
    style: SentStyle,
) -> String {
    let text = style.paint(text);
    let body = text
        .split('\n')
        .enumerate()
        .map(|(i, line)| {
            let lead = if i == 0 { indicator } else { continuation };
            format!("{lead}{line}\n")
        })
        .collect::<String>();
    format!("{bar}{body}")
}

pub(super) struct QueuePrompt<'a> {
    pub(super) monitor: &'a Monitor,
    pub(super) bar: &'a StatusBar,
    pub(super) queued: usize,
    pub(super) held: bool,
    pub(super) done: &'a AtomicBool,
    pub(super) prompt_prefixes: bool,
}

impl Prompt for QueuePrompt<'_> {
    fn input_prefix_display(&self) -> InputPrefixDisplay {
        if self.prompt_prefixes {
            InputPrefixDisplay::Visible
        } else {
            InputPrefixDisplay::HideIndicators
        }
    }

    fn render_prompt_footer_for_mode(&self, mode: &PromptEditMode) -> Cow<'_, str> {
        Cow::Borrowed(mode_label(mode_for(mode)))
    }

    fn render_prompt_left(&self) -> Cow<'_, str> {
        let mut status = self.monitor.status();
        status.queue = Some(QueueCell {
            running: !self.done.load(Ordering::SeqCst),
            count: self.queued,
            held: self.held,
        });
        Cow::Owned(self.bar.line(&status, screen_columns()))
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        Cow::Borrowed("")
    }

    fn render_prompt_indicator(&self, edit_mode: PromptEditMode) -> Cow<'_, str> {
        Cow::Borrowed(indicator_for(edit_mode))
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Borrowed(DEFAULT_MULTILINE_INDICATOR)
    }

    fn render_prompt_history_search_indicator(
        &self,
        history_search: PromptHistorySearch,
    ) -> Cow<'_, str> {
        Cow::Owned(format!("(reverse-search: {}) ", history_search.term))
    }
}

impl Prompt for ChatPrompt {
    fn input_prefix_display(&self) -> InputPrefixDisplay {
        if self.prompt_prefixes {
            InputPrefixDisplay::Visible
        } else {
            InputPrefixDisplay::HideIndicators
        }
    }

    fn render_prompt_footer(&self) -> Cow<'_, str> {
        self.render_prompt_footer_for_mode(&PromptEditMode::Emacs)
    }

    fn render_prompt_left(&self) -> Cow<'_, str> {
        Cow::Owned(self.bar.line(&self.monitor.status(), screen_columns()))
    }

    fn render_prompt_footer_for_mode(&self, edit_mode: &PromptEditMode) -> Cow<'_, str> {
        let mode = mode_for(edit_mode);
        if let Some(notice) = self.notice.borrow().as_deref() {
            return Cow::Owned(self.dim(&priority_footer(notice, screen_columns(), mode)));
        }
        let status = self.monitor.status();
        if let Some(closed) = close_footer(&status.closes, screen_columns()) {
            return Cow::Owned(self.dim(&priority_footer(&closed, screen_columns(), mode)));
        }
        let hints = footer(status.unread, screen_columns(), mode);
        Cow::Owned(self.dim(hints.trim_end_matches('\n')))
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        Cow::Borrowed("")
    }

    fn render_prompt_indicator(&self, edit_mode: PromptEditMode) -> Cow<'_, str> {
        Cow::Borrowed(indicator_for(edit_mode))
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Borrowed(DEFAULT_MULTILINE_INDICATOR)
    }

    fn render_prompt_history_search_indicator(
        &self,
        history_search: PromptHistorySearch,
    ) -> Cow<'_, str> {
        let prefix = match history_search.status {
            PromptHistorySearchStatus::Passing => "",
            PromptHistorySearchStatus::Failing => "failing ",
        };
        Cow::Owned(format!(
            "({prefix}reverse-search: {}) ",
            history_search.term
        ))
    }
}

pub(super) struct Submitted {
    pub line: String,
    pub route: Route,
}

impl Submitted {
    pub(super) fn internal(route: Route) -> Self {
        Self {
            line: String::new(),
            route,
        }
    }
}

pub(super) fn next_route(
    editor: &mut Reedline,
    prompt: &ChatPrompt,
    stash: &DraftStash,
) -> io::Result<Result<Submitted, ChatExit>> {
    let attachments = prompt.monitor.store_dir.join(ATTACHMENTS_DIR);
    loop {
        match retry_interrupted(|| editor.read_line(prompt))? {
            Signal::Success(line) => {
                prompt.notice.take();
                if let Some(report) = Choice::from_key(&line)
                    .and_then(|choice| answer_oldest_worker(&prompt.monitor, choice))
                {
                    println!("{report}");
                    stash.restore(editor);
                    continue;
                }
                let status = prompt.monitor.status();
                let route = route_input(
                    &line,
                    status.unread,
                    &prompt.empty_submit,
                    &hold_targets(&status),
                );
                return Ok(Ok(Submitted { line, route }));
            }
            Signal::HostCommand(command) if command == STASH_DRAFT => stash.push(editor),
            Signal::HostCommand(command) if command == PASTE_IMAGE => {
                *prompt.notice.borrow_mut() = paste_image(editor, &attachments)
            }
            Signal::HostCommand(command) if command == OPEN_EDITOR => {
                *prompt.notice.borrow_mut() =
                    edit_draft(editor, &prompt.monitor.store_dir, &prompt.editor)
                        .err()
                        .map(|error| format!("Editor failed: {error}"))
            }
            other => {
                let step = idle_signal(&other).map(|signal| {
                    idle_step(
                        signal,
                        editor.current_buffer_contents().is_empty(),
                        is_terminated(),
                    )
                });
                let exit = match step {
                    Some(IdleStep::ClearDraft) => {
                        editor.run_edit_commands(&[EditCommand::Clear]);
                        continue;
                    }
                    Some(IdleStep::Closed) => ChatExit::Closed,
                    Some(IdleStep::Quit) | None => ChatExit::Quit,
                };
                editor.leave_suspended_prompt()?;
                return Ok(Err(exit));
            }
        }
    }
}

pub(super) fn idle_signal(signal: &Signal) -> Option<IdleSignal> {
    match signal {
        Signal::CtrlC => Some(IdleSignal::CtrlC),
        Signal::CtrlD => Some(IdleSignal::CtrlD),
        Signal::HostCommand(command) if command == IDLE_CTRL_C => Some(IdleSignal::CtrlC),
        _ => None,
    }
}

/// Re-runs `read` while it fails with `Interrupted`, which a stop/`fg` resume raises.
pub(super) fn retry_interrupted<T>(mut read: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match read() {
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            outcome => return outcome,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_bar() -> StatusBar {
        StatusBar::new(
            &Default::default(),
            &Default::default(),
            false,
            &crate::chat::statusbar::BarContext {
                name: "test",
                thread: None,
                model_args: &[],
                identity: Arc::default(),
                alerts: crate::chat::mute::Alerts::off(),
            },
        )
    }

    #[test]
    fn queued_echo_preserves_blank_lines_and_literal_prefixes() {
        let dir = tempfile::tempdir().unwrap();
        let mut prompt = ChatPrompt {
            monitor: Arc::new(crate::chat::send_it::tests::held::monitor(dir.path())),
            color: false,
            bar: test_bar(),
            notice: RefCell::new(None),
            editor: vec![],
            empty_submit: EmptySubmit::default(),
            sent_style: SentStyle::new(None),
            prompt_prefixes: false,
        };
        let bar = prompt.bar.line(&prompt.monitor.status(), screen_columns());
        let text = ">>> first\n\n::: last";
        assert_eq!(prompt.echo(text), format!("{bar}{text}\n"));
        use reedline::{History, HistoryItem, SearchDirection, SearchQuery};
        let path = dir.path().join("history.txt");
        let history = reedline::FileBackedHistory::with_file(10, path.clone()).unwrap();
        let mut editor = Reedline::create().with_history(Box::new(history));
        let submitted = crate::chat::session::route_queued(text.to_string(), &mut editor, &prompt);
        assert_eq!(submitted.line, text);
        let normal = "normal\n\n::: literal";
        editor
            .history_mut()
            .save(HistoryItem::from_command_line(normal))
            .unwrap();
        editor.history_mut().sync().unwrap();
        let history = reedline::FileBackedHistory::with_file(10, path).unwrap();
        let items = history
            .search(SearchQuery::everything(SearchDirection::Forward, None))
            .unwrap();
        assert_eq!(
            items
                .iter()
                .map(|item| item.command_line.as_str())
                .collect::<Vec<_>>(),
            [text, normal]
        );
        prompt.prompt_prefixes = true;
        assert_eq!(
            prompt.echo(text),
            format!("{bar}>>> >>> first\n::: \n::: ::: last\n")
        );
    }

    #[test]
    fn both_local_prompts_hide_their_prefixes_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let monitor = Arc::new(crate::chat::send_it::tests::held::monitor(dir.path()));
        let mut prompt = ChatPrompt {
            monitor: Arc::clone(&monitor),
            color: false,
            bar: test_bar(),
            notice: RefCell::new(None),
            editor: vec![],
            empty_submit: EmptySubmit::default(),
            sent_style: SentStyle::new(None),
            prompt_prefixes: false,
        };
        let done = AtomicBool::new(false);
        let mut queue = QueuePrompt {
            monitor: &monitor,
            bar: &prompt.bar,
            queued: 0,
            held: false,
            done: &done,
            prompt_prefixes: false,
        };
        assert_eq!(
            prompt.input_prefix_display(),
            reedline::InputPrefixDisplay::HideIndicators
        );
        assert_eq!(
            queue.input_prefix_display(),
            reedline::InputPrefixDisplay::HideIndicators
        );
        queue.prompt_prefixes = true;
        assert_eq!(queue.input_prefix_display(), InputPrefixDisplay::Visible);
        prompt.prompt_prefixes = true;
        assert_eq!(prompt.input_prefix_display(), InputPrefixDisplay::Visible);
    }

    #[test]
    fn escape_and_i_update_the_vi_footer() {
        let dir = tempfile::tempdir().unwrap();
        let prompt = ChatPrompt {
            monitor: Arc::new(crate::chat::send_it::tests::held::monitor(dir.path())),
            color: false,
            bar: test_bar(),
            notice: RefCell::new(None),
            editor: vec![],
            empty_submit: EmptySubmit::default(),
            sent_style: SentStyle::new(None),
            prompt_prefixes: false,
        };
        use crossterm::event::{Event, KeyEvent};
        use reedline::{EditMode, KeyCode, KeyModifiers, ReedlineRawEvent};
        let mut mode = crate::chat::editor::edit_mode(ralph_core::chat_edit_mode::EditMode::Vi);
        for (key, expected) in [(KeyCode::Esc, "NORMAL"), (KeyCode::Char('i'), "INSERT")] {
            let event =
                ReedlineRawEvent::try_from(Event::Key(KeyEvent::new(key, KeyModifiers::NONE)))
                    .unwrap();
            mode.parse_event(event);
            assert!(prompt
                .render_prompt_footer_for_mode(&mode.edit_mode())
                .contains(expected));
        }
        assert!(!prompt
            .render_prompt_footer_for_mode(&PromptEditMode::Emacs)
            .contains("INSERT"));
        prompt.monitor.status.lock().unwrap().closes.push(
            ralph_core::chat_thread_auto::PendingClose {
                name: ralph_core::chat_thread::ThreadId::parse("auth").unwrap(),
                label: ralph_core::chat_thread_id::ThreadLabel::parse("auth").unwrap(),
                auto: ralph_core::chat_thread::AutoMode::Merge,
            },
        );
        let closed =
            prompt.render_prompt_footer_for_mode(&PromptEditMode::Vi(PromptViMode::Normal));
        assert!(closed.contains("auth closed"));
        assert!(closed.contains("NORMAL"));
        *prompt.notice.borrow_mut() = Some("notice".into());
        let notice =
            prompt.render_prompt_footer_for_mode(&PromptEditMode::Vi(PromptViMode::Normal));
        assert!(notice.contains("notice"));
        assert!(!notice.contains("auth closed"));
        assert!(notice.contains("NORMAL"));
    }

    #[test]
    fn the_queue_shows_the_current_vi_mode() {
        let dir = tempfile::tempdir().unwrap();
        let monitor = crate::chat::send_it::tests::held::monitor(dir.path());
        let bar = test_bar();
        let done = AtomicBool::new(false);
        let prompt = QueuePrompt {
            monitor: &monitor,
            bar: &bar,
            queued: 0,
            held: false,
            done: &done,
            prompt_prefixes: false,
        };
        assert_eq!(
            prompt.render_prompt_footer_for_mode(&PromptEditMode::Vi(PromptViMode::Normal)),
            "NORMAL"
        );
        assert_eq!(
            prompt.render_prompt_footer_for_mode(&PromptEditMode::Vi(PromptViMode::Insert)),
            "INSERT"
        );
        assert_eq!(
            prompt.render_prompt_footer_for_mode(&PromptEditMode::Emacs),
            ""
        );
    }

    #[test]
    fn sent_command_echo_styles_only_the_leading_name() {
        let style = crate::chat::sent::SentStyle::new(Some(reedline::Color::Magenta));
        assert_eq!(
            sent_echo("bar\n", ">>> ", "::: ", " /hold GUZ-1457\n/merge", style),
            format!(
                "bar\n>>>  {} GUZ-1457\n::: /merge\n",
                reedline::Color::Magenta.bold().paint("/hold")
            )
        );
    }

    #[test]
    fn sent_worker_address_echo_styles_only_the_leading_id() {
        let style = crate::chat::sent::SentStyle::new(Some(reedline::Color::Magenta));
        assert_eq!(
            sent_echo("bar\n", ">>> ", "::: ", " @w1 first\n@w2 second", style),
            format!(
                "bar\n>>>  {} first\n::: @w2 second\n",
                reedline::Color::Magenta.bold().paint("@w1")
            )
        );
    }

    #[test]
    fn sent_command_echo_without_color_keeps_the_text() {
        assert_eq!(
            sent_echo(
                "bar\n",
                ">>> ",
                "::: ",
                "/hold name",
                crate::chat::sent::SentStyle::new(None)
            ),
            "bar\n>>> /hold name\n"
        );
    }

    #[test]
    fn echo_of_one_line_shows_bar_indicator_and_text() {
        assert_eq!(
            sent_echo("bar\n", ">>> ", "::: ", "hello", SentStyle::new(None)),
            "bar\n>>> hello\n"
        );
    }

    #[test]
    fn echo_of_many_lines_marks_each_continuation() {
        assert_eq!(
            sent_echo("bar\n", ">>> ", "::: ", "a\n\nb", SentStyle::new(None)),
            "bar\n>>> a\n::: \n::: b\n"
        );
    }

    #[test]
    fn retries_interrupted_until_success() {
        let mut calls = 0;
        let outcome = retry_interrupted(|| {
            calls += 1;
            if calls < 3 {
                Err(io::Error::from(ErrorKind::Interrupted))
            } else {
                Ok(calls)
            }
        });
        assert_eq!(outcome.unwrap(), 3);
    }

    #[test]
    fn returns_other_errors_immediately() {
        let mut calls = 0;
        let outcome: io::Result<()> = retry_interrupted(|| {
            calls += 1;
            Err(io::Error::from(ErrorKind::NotFound))
        });
        assert_eq!(outcome.unwrap_err().kind(), ErrorKind::NotFound);
        assert_eq!(calls, 1);
    }
}
