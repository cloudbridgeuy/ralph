use super::draw::lines_area;
use super::history;
use super::keys::KeyRoute;
use crate::chat::editor::{edit_mode, ChatEditMode, OPEN_EDITOR};
use crate::chat::prompt::mode_for;
use crate::clipboard::PASTE_IMAGE;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ralph_core::chat_edit_mode::{EditMode as ConfigMode, PromptMode};
use ralph_core::chat_pane::Recall;
use ratatui_textarea::{CursorMove, TextArea};
use reedline::{EditCommand, EditMode, Editor, ReedlineEvent, ReedlineRawEvent, UndoBehavior};

type Position = (u16, u16);

pub(super) struct Input {
    config: ConfigMode,
    mode: ChatEditMode,
    editor: Editor,
    view: TextArea<'static>,
    projection: Option<(Position, Option<Position>)>,
}

impl Input {
    pub(super) fn new(config: ConfigMode) -> Self {
        let mut input = Self {
            config,
            mode: edit_mode(config),
            editor: Editor::default(),
            view: lines_area(vec![String::new()]),
            projection: None,
        };
        input.refresh();
        input
    }

    pub(super) fn text(&self) -> &str {
        self.editor.get_buffer()
    }

    pub(super) fn mode(&self) -> PromptMode {
        mode_for(&self.mode.edit_mode())
    }

    pub(super) fn view(&self) -> &TextArea<'static> {
        &self.view
    }

    pub(super) fn reset(&mut self, text: &str) {
        self.mode = edit_mode(self.config);
        self.editor = Editor::default();
        if !text.is_empty() {
            self.editor
                .apply_command(&EditCommand::InsertString(text.to_string()));
        }
        self.editor.set_edit_mode(self.mode.edit_mode());
        self.refresh();
    }

    pub(super) fn insert(&mut self, text: &str) {
        if let Ok(raw) = ReedlineRawEvent::try_from(Event::Paste(text.to_string())) {
            let event = self.mode.parse_event(raw);
            self.editor.sync_edit_mode(self.mode.edit_mode());
            self.dispatch(event, &mut Recall::new(vec![]));
            self.editor.set_edit_mode(self.mode.edit_mode());
            self.refresh();
        }
    }

    pub(super) fn key(&mut self, key: KeyEvent, recall: &mut Recall) -> KeyRoute {
        if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('t') {
            return KeyRoute::None;
        }
        let Ok(raw) = ReedlineRawEvent::try_from(Event::Key(key)) else {
            return KeyRoute::None;
        };
        let event = self.mode.parse_event(raw);
        self.editor.sync_edit_mode(self.mode.edit_mode());
        let route = if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c') {
            KeyRoute::Interrupt
        } else if key.modifiers == KeyModifiers::CONTROL
            && key.code == KeyCode::Char('d')
            && self.text().chars().all(|ch| ch == '\n')
        {
            KeyRoute::Eof
        } else {
            self.dispatch(event, recall).1
        };
        self.editor.set_edit_mode(self.mode.edit_mode());
        self.refresh();
        if route == KeyRoute::None && key.code == KeyCode::Esc && self.text().is_empty() {
            KeyRoute::DismissToast
        } else {
            route
        }
    }

    fn dispatch(&mut self, event: ReedlineEvent, recall: &mut Recall) -> (bool, KeyRoute) {
        let none = KeyRoute::None;
        match event {
            ReedlineEvent::Edit(commands) => {
                let mut applied = false;
                for command in commands {
                    applied |= self.editor.apply_command(&command);
                }
                (applied, none)
            }
            ReedlineEvent::Multiple(events) => {
                let mut applied = false;
                for event in events {
                    let (handled, route) = self.dispatch(event, recall);
                    applied |= handled;
                    if route != none {
                        return (true, route);
                    }
                }
                (applied, none)
            }
            ReedlineEvent::UntilFound(events) => {
                for event in events {
                    let result = self.dispatch(event, recall);
                    if result.0 {
                        return result;
                    }
                }
                (false, none)
            }
            ReedlineEvent::Up | ReedlineEvent::PreviousHistory => {
                let moves = self.view.cursor().0 > 0;
                (history::up(recall, self) || moves, none)
            }
            ReedlineEvent::Down | ReedlineEvent::NextHistory => {
                let moves = self.view.cursor().0 + 1 < self.view.lines().len();
                (history::down(recall, self) || moves, none)
            }
            ReedlineEvent::Left => (
                self.editor
                    .apply_command(&EditCommand::MoveLeft { select: false }),
                none,
            ),
            ReedlineEvent::Right => (
                self.editor
                    .apply_command(&EditCommand::MoveRight { select: false }),
                none,
            ),
            ReedlineEvent::ToStart => (
                self.editor
                    .apply_command(&EditCommand::MoveToStart { select: false }),
                none,
            ),
            ReedlineEvent::ToEnd => (
                self.editor
                    .apply_command(&EditCommand::MoveToEnd { select: false }),
                none,
            ),
            ReedlineEvent::Esc => {
                if self.editor.get_selection().is_some() {
                    self.editor.edit_buffer(
                        |buffer| buffer.set_selection_anchor(None),
                        UndoBehavior::NoOp,
                    );
                    (true, none)
                } else {
                    (false, none)
                }
            }
            ReedlineEvent::CtrlD => (self.editor.apply_command(&EditCommand::Delete), none),
            ReedlineEvent::Enter | ReedlineEvent::Submit | ReedlineEvent::SubmitOrNewline => {
                (true, KeyRoute::Submit)
            }
            ReedlineEvent::Menu(_) | ReedlineEvent::MenuNext => (true, KeyRoute::Complete),
            ReedlineEvent::ExecuteHostCommand(command) if command == OPEN_EDITOR => {
                (true, KeyRoute::OpenEditor)
            }
            ReedlineEvent::ExecuteHostCommand(command) if command == PASTE_IMAGE => {
                (true, KeyRoute::PasteImage)
            }
            _ => (false, none),
        }
    }

    pub(super) fn replace_history(&mut self, text: &str) {
        self.editor.edit_buffer(
            |buffer| buffer.set_buffer(text.to_string()),
            UndoBehavior::NoOp,
        );
        self.editor
            .edit_buffer(|_| {}, UndoBehavior::HistoryNavigation);
        self.editor.set_edit_mode(self.mode.edit_mode());
        self.refresh();
    }

    pub(super) fn move_line(&mut self, up: bool) -> bool {
        let command = if up {
            EditCommand::MoveLineUp { select: false }
        } else {
            EditCommand::MoveLineDown { select: false }
        };
        let applied = self.editor.apply_command(&command);
        self.refresh();
        applied
    }

    pub(super) fn replace_line(&mut self, row: usize, line: &str, column: usize) {
        let lines: Vec<&str> = self.text().split('\n').collect();
        let Some(old) = lines.get(row) else {
            return;
        };
        let start = lines
            .iter()
            .take(row)
            .map(|line| line.len() + 1)
            .sum::<usize>();
        let end = start + old.len();
        self.editor.apply_command(&EditCommand::MoveToPosition {
            position: start,
            select: false,
        });
        self.editor.apply_command(&EditCommand::MoveToPosition {
            position: end,
            select: true,
        });
        self.editor
            .apply_command(&EditCommand::InsertString(line.to_string()));
        self.editor.apply_command(&EditCommand::MoveToPosition {
            position: start + column,
            select: false,
        });
        self.refresh();
    }

    fn refresh(&mut self) {
        let text = self.editor.get_buffer();
        let offset = self.editor.line_buffer().insertion_point();
        let cursor = position(text, offset);
        let anchor = self
            .editor
            .line_buffer()
            .selection_anchor()
            .map(|at| position(text, at));
        let changed = !self
            .view
            .lines()
            .iter()
            .map(String::as_str)
            .eq(text.split('\n'));
        if !changed && self.projection == Some((cursor, anchor)) {
            return;
        }
        if changed {
            self.view = lines_area(text.split('\n').map(str::to_string).collect());
        }
        self.projection = Some((cursor, anchor));
        self.view.cancel_selection();
        if let Some((row, col)) = anchor {
            self.view.move_cursor(CursorMove::Jump(row, col));
            self.view.start_selection();
        }
        self.view.move_cursor(CursorMove::Jump(cursor.0, cursor.1));
    }
}

fn position(text: &str, offset: usize) -> Position {
    let before = text.get(..offset).unwrap_or(text);
    let row = before.bytes().filter(|byte| *byte == b'\n').count();
    let col = before.rsplit('\n').next().unwrap_or("").chars().count();
    (
        u16::try_from(row).unwrap_or(u16::MAX),
        u16::try_from(col).unwrap_or(u16::MAX),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(
        input: &mut Input,
        recall: &mut Recall,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> KeyRoute {
        input.key(KeyEvent::new(code, modifiers), recall)
    }

    #[test]
    fn ctrl_t_does_not_transpose_emacs_text() {
        let mut input = Input::new(ConfigMode::Emacs);
        let mut recall = Recall::new(vec![]);
        input.insert("ab");
        assert_eq!(
            press(
                &mut input,
                &mut recall,
                KeyCode::Char('t'),
                KeyModifiers::CONTROL
            ),
            KeyRoute::None
        );
        assert_eq!(input.text(), "ab");
    }

    #[test]
    fn ctrl_o_redoes_emacs_edit() {
        let mut input = Input::new(ConfigMode::Emacs);
        let mut recall = Recall::new(vec![]);
        input.insert("ab");
        press(
            &mut input,
            &mut recall,
            KeyCode::Backspace,
            KeyModifiers::NONE,
        );
        press(
            &mut input,
            &mut recall,
            KeyCode::Char('z'),
            KeyModifiers::CONTROL,
        );
        assert_eq!(input.text(), "ab");
        assert_eq!(
            press(
                &mut input,
                &mut recall,
                KeyCode::Char('o'),
                KeyModifiers::CONTROL
            ),
            KeyRoute::None
        );
        assert_eq!(input.text(), "a");
    }

    #[test]
    fn ctrl_o_redoes_vi_insert_edit() {
        let mut input = Input::new(ConfigMode::Vi);
        let mut recall = Recall::new(vec![]);
        input.insert("abc");
        for code in [KeyCode::Esc, KeyCode::Char('0'), KeyCode::Char('x')] {
            press(&mut input, &mut recall, code, KeyModifiers::NONE);
        }
        assert_eq!(input.text(), "bc");
        press(
            &mut input,
            &mut recall,
            KeyCode::Char('u'),
            KeyModifiers::NONE,
        );
        assert_eq!(input.text(), "abc");
        press(
            &mut input,
            &mut recall,
            KeyCode::Char('i'),
            KeyModifiers::NONE,
        );
        assert_eq!(
            press(
                &mut input,
                &mut recall,
                KeyCode::Char('o'),
                KeyModifiers::CONTROL
            ),
            KeyRoute::None
        );
        assert_eq!(input.text(), "bc");
    }

    #[test]
    fn suggested_draft_places_cursor_at_end() {
        for mode in [ConfigMode::Emacs, ConfigMode::Vi] {
            for (text, cursor) in [
                ("push origin main", (0, 16)),
                ("first\nsecond line", (1, 11)),
                ("first\né中", (1, 2)),
            ] {
                for previous in [false, true] {
                    let mut input = Input::new(mode);
                    if previous {
                        let longer = "a longer previous draft";
                        input.insert(longer);
                        assert_eq!(input.text(), longer);
                        input
                            .editor
                            .apply_command(&EditCommand::MoveToStart { select: false });
                        input.refresh();
                        assert_eq!(input.view().cursor(), (0, 0));
                    }
                    input.reset(text);
                    assert_eq!(
                        input.view().cursor(),
                        cursor,
                        "{mode:?} {text:?} previous={previous}"
                    );
                    let mut recall = Recall::new(vec![]);
                    press(
                        &mut input,
                        &mut recall,
                        KeyCode::Char('X'),
                        KeyModifiers::NONE,
                    );
                    assert_eq!(
                        input.text(),
                        format!("{text}X"),
                        "{mode:?} {text:?} previous={previous}"
                    );
                }
            }
        }
    }
}
