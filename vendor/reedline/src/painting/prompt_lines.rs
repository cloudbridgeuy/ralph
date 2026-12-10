use super::utils::{
    coerce_crlf, estimate_required_lines, line_width, resolve_wrap, soft_wrap_with_hidden,
    visible_text, wrap_position,
};
use crate::{
    menu::{Menu, ReedlineMenu},
    prompt::PromptEditMode,
    InputPrefixDisplay, Prompt, PromptHistorySearch,
};
use std::borrow::Cow;

/// Aggregate of prompt and input string used by `Painter`
#[derive(Debug)]
pub(crate) struct PromptLines<'prompt> {
    pub(crate) prefixes: Prefixes,
    pub(crate) prompt_str_left: Cow<'prompt, str>,
    pub(crate) prompt_str_right: Cow<'prompt, str>,
    pub(crate) prompt_indicator: Cow<'prompt, str>,
    pub(crate) before_cursor: Cow<'prompt, str>,
    pub(crate) after_cursor: Cow<'prompt, str>,
    pub(crate) hint: Cow<'prompt, str>,
    pub(crate) right_prompt_on_last_line: bool,
    /// What the exit path reprints after the cursor, when that is not
    /// `after_cursor`: a history hint drawn in place of trailing auto-pair
    /// closers leaves `after_cursor` empty, but the closers are still in the
    /// buffer.
    pub(crate) exit_after_cursor: Option<Cow<'prompt, str>>,
}

#[derive(Debug, Default)]
pub(crate) struct Prefixes {
    display: InputPrefixDisplay,
    search: bool,
    multiline: Option<String>,
}

impl Prefixes {
    fn hidden(&self, parts: [&str; 4]) -> Vec<std::ops::Range<usize>> {
        if self.display == InputPrefixDisplay::Visible {
            return Vec::new();
        }
        let mut hidden = Vec::new();
        let mut offset = 0;
        for (part, text) in parts.into_iter().enumerate() {
            let text = visible_text(text);
            if part == 0 && self.display == InputPrefixDisplay::HideLeftAndIndicators
                || part == 1 && !self.search && self.display != InputPrefixDisplay::Visible
            {
                hidden.push(offset..offset + text.len());
            }
            if part >= 2 && self.display != InputPrefixDisplay::Visible {
                if let Some(prefix) = &self.multiline {
                    hidden.extend(
                        text.match_indices('\n')
                            .map(|(at, _)| offset + at + 1..offset + at + 1 + prefix.len()),
                    );
                }
            }
            offset += text.len();
        }
        hidden
    }
}

impl<'prompt> PromptLines<'prompt> {
    /// Splits the strings before and after the cursor as well as the hint
    /// This vector with the str are used to calculate how many lines are
    /// required to print after the prompt
    pub fn new(
        prompt: &'prompt dyn Prompt,
        prompt_mode: PromptEditMode,
        history_indicator: Option<PromptHistorySearch>,
        before_cursor: &'prompt str,
        after_cursor: &'prompt str,
        hint: &'prompt str,
    ) -> Self {
        let prompt_str_left = prompt.render_prompt_left();
        let prompt_str_right = prompt.render_prompt_right();
        let prefixes = Prefixes {
            display: prompt.input_prefix_display(),
            search: history_indicator.is_some(),
            multiline: None,
        };

        let prompt_indicator = match history_indicator {
            Some(prompt_search) => prompt.render_prompt_history_search_indicator(prompt_search),
            None => prompt.render_prompt_indicator(prompt_mode),
        };

        let before_cursor = coerce_crlf(before_cursor);
        let after_cursor = coerce_crlf(after_cursor);
        let hint = coerce_crlf(hint);
        let right_prompt_on_last_line = prompt.right_prompt_on_last_line();

        Self {
            prefixes,
            prompt_str_left,
            prompt_str_right,
            prompt_indicator,
            before_cursor,
            after_cursor,
            hint,
            right_prompt_on_last_line,
            exit_after_cursor: None,
        }
    }

    /// Set what the exit path reprints after the cursor in place of
    /// `after_cursor`. See [`Self::exit_after_cursor`].
    pub(crate) fn with_exit_after_cursor(mut self, after_cursor: &'prompt str) -> Self {
        self.exit_after_cursor = Some(coerce_crlf(after_cursor));
        self
    }

    pub(crate) fn with_generated_multiline_prefixes(mut self, prefix: &str) -> Self {
        self.prefixes.multiline = Some(visible_text(prefix));
        self
    }

    pub(crate) fn soft_wrapped(&self, columns: u16, prefix: &str) -> Self {
        let hidden = self.prefixes.hidden([
            &self.prompt_str_left,
            &self.prompt_indicator,
            &self.before_cursor,
            &self.after_cursor,
        ]);
        let hide_continuation = self.prefixes.display != InputPrefixDisplay::Visible;
        let [prompt_str_left, prompt_indicator, before_cursor, after_cursor, hint] =
            soft_wrap_with_hidden(
                [
                    &self.prompt_str_left,
                    &self.prompt_indicator,
                    &self.before_cursor,
                    &self.after_cursor,
                    &self.hint,
                ],
                2,
                columns,
                prefix,
                &hidden,
                hide_continuation,
            );
        Self {
            prefixes: Prefixes::default(),
            prompt_str_left: Cow::Owned(prompt_str_left),
            prompt_str_right: self.prompt_str_right.clone(),
            prompt_indicator: Cow::Owned(prompt_indicator),
            before_cursor: Cow::Owned(before_cursor),
            after_cursor: Cow::Owned(after_cursor),
            hint: Cow::Owned(hint),
            right_prompt_on_last_line: self.right_prompt_on_last_line,
            exit_after_cursor: self.exit_after_cursor.as_ref().map(|text| {
                let hidden = self.prefixes.hidden([
                    &self.prompt_str_left,
                    &self.prompt_indicator,
                    &self.before_cursor,
                    text,
                ]);
                let [_, _, _, exit_after_cursor] = soft_wrap_with_hidden(
                    [
                        &self.prompt_str_left,
                        &self.prompt_indicator,
                        &self.before_cursor,
                        text,
                    ],
                    2,
                    columns,
                    prefix,
                    &hidden,
                    hide_continuation,
                );
                Cow::Owned(exit_after_cursor)
            }),
        }
    }

    /// Rows to reserve for the prompt and buffer, laid out end to end.
    ///
    /// Floored at [`Self::distance_from_prompt`] plus one: the cursor can rest
    /// on a row no glyph reaches, since a filled row or a trailing newline
    /// leaves it one past the last drawn one, and `menu_start_row` opens the
    /// menu below *that*. Reserving only the rows text occupies runs the menu
    /// past the reservation.
    pub(crate) fn required_lines(
        &self,
        terminal_columns: u16,
        before_cursor: bool,
        menu: Option<&ReedlineMenu>,
    ) -> u16 {
        let mut input =
            self.prompt_str_left.to_string() + &self.prompt_indicator + &self.before_cursor;

        if !before_cursor {
            input += &self.after_cursor;
            if menu.is_none() {
                input += &self.hint;
            }
        }

        let lines = estimate_required_lines(&input, terminal_columns)
            .max(self.distance_from_prompt(terminal_columns) as usize + 1);

        if let Some(menu) = menu {
            lines as u16 + menu.menu_required_lines(terminal_columns)
        } else {
            lines as u16
        }
    }

    /// Rows from the prompt's first row to the row the cursor rests on.
    ///
    /// Places a cursor, so a filled row resolves to the next one. That row is
    /// what `menu_start_row` opens the menu below.
    pub(crate) fn distance_from_prompt(&self, terminal_columns: u16) -> u16 {
        let Some(end) = wrap_position(
            [
                &*self.prompt_str_left,
                &self.prompt_indicator,
                &self.before_cursor,
            ],
            terminal_columns,
        ) else {
            return 0;
        };

        resolve_wrap(end, terminal_columns).1
    }

    /// Calculate the cursor pos, based on the buffer and prompt.
    /// The height is relative to the prompt
    pub(crate) fn cursor_pos(&self, terminal_columns: u16) -> (u16, u16) {
        // If we have a multiline prompt (e.g starship), we expect the cursor to be on the last line
        let prompt_str = format!("{}{}", self.prompt_str_left, self.prompt_indicator);
        // The Cursor position will be relative to this
        let last_prompt_str = prompt_str.split('\n').next_back().unwrap_or_default();

        let Some(end) = wrap_position([last_prompt_str, &self.before_cursor], terminal_columns)
        else {
            return (0, 0);
        };

        resolve_wrap(end, terminal_columns)
    }

    /// Rows the prompt occupies, wrapping included. At least 1, since even an
    /// empty prompt owns the row the buffer starts on.
    pub(crate) fn prompt_height(&self, screen_width: u16) -> u16 {
        let complete_prompt = self.prompt_str_left.to_string() + &self.prompt_indicator;
        estimate_required_lines(&complete_prompt, screen_width).max(1) as u16
    }

    /// Estimated width of the line where right prompt will be rendered
    pub(crate) fn estimate_right_prompt_line_width(&self, terminal_columns: u16) -> u16 {
        let first_line_left_prompt = self.prompt_str_left.lines().next();
        let last_line_left_prompt = self.prompt_str_left.split('\n').next_back();

        let prompt_lines_total = self.before_cursor.to_string() + &self.after_cursor + &self.hint;
        let prompt_lines_first = prompt_lines_total.lines().next();

        let mut estimate = 0; // space in front of the input

        if self.right_prompt_on_last_line {
            if let Some(last_line_left_prompt) = last_line_left_prompt {
                estimate += line_width(last_line_left_prompt);
                estimate += line_width(&self.prompt_indicator);

                if let Some(prompt_lines_first) = prompt_lines_first {
                    estimate += line_width(prompt_lines_first);
                }
            }
        } else {
            // Render right prompt on the first line
            let required_lines = estimate_required_lines(&self.prompt_str_left, terminal_columns);
            if let Some(first_line_left_prompt) = first_line_left_prompt {
                estimate += line_width(first_line_left_prompt);
            }

            // A single line
            if required_lines.max(1) == 1 {
                estimate += line_width(&self.prompt_indicator);

                if let Some(prompt_lines_first) = prompt_lines_first {
                    estimate += line_width(prompt_lines_first);
                }
            }
        }

        if estimate > u16::MAX as usize {
            u16::MAX
        } else {
            estimate as u16
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use rstest::rstest;

    #[test]
    fn an_empty_indicator_leaves_the_cursor_under_the_bar_at_column_zero() {
        let lines = PromptLines {
            prefixes: Default::default(),
            prompt_str_left: Cow::Borrowed("status bar\n"),
            prompt_str_right: Cow::Borrowed(""),
            prompt_indicator: Cow::Borrowed(""),
            before_cursor: Cow::Borrowed(""),
            after_cursor: Cow::Borrowed(""),
            hint: Cow::Borrowed(""),
            right_prompt_on_last_line: false,
            exit_after_cursor: None,
        };
        assert_eq!(lines.cursor_pos(80), (0, 0));
    }

    #[test]
    fn hidden_prefixes_leave_the_draft_the_full_row() {
        for width in [12, 20] {
            let prompt = PrefixPrompt(InputPrefixDisplay::HideIndicators);
            let lines = PromptLines::new(
                &prompt,
                PromptEditMode::Emacs,
                None,
                "abcdefghijklmnop",
                "",
                "",
            )
            .soft_wrapped(width, "::: ");
            assert_eq!(lines.prompt_indicator, "");
            let expected = if width == 12 {
                "abcdefghijkl\r\nmnop"
            } else {
                "abcdefghijklmnop"
            };
            assert_eq!(lines.before_cursor, expected);
        }
    }

    struct PrefixPrompt(InputPrefixDisplay);

    #[test]
    fn hidden_styled_prefixes_preserve_literal_markers_unicode_and_cursor_splits() {
        let hidden_prompt = PrefixPrompt(InputPrefixDisplay::HideIndicators);
        let visible_prompt = PrefixPrompt(InputPrefixDisplay::Visible);
        for text in [
            "::: literal\n\n>>> literal\n日本語 e\u{301} abcdefghijklmnop",
            "abcdefgh ijklmnop",
        ] {
            for cursor in text.char_indices().map(|(at, _)| at).chain([text.len()]) {
                let mut styled = crate::StyledText::new();
                styled.push((nu_ansi_term::Color::Red.normal(), text.to_owned()));
                let (before, after) =
                    styled.render_around_insertion_point(cursor, &hidden_prompt, true, None);
                for width in [12, 18, 24] {
                    let make = |prompt, width| {
                        PromptLines::new(prompt, PromptEditMode::Emacs, None, &before, &after, "")
                            .with_generated_multiline_prefixes("::: ")
                            .soft_wrapped(width, "::: ")
                    };
                    let hidden = make(&hidden_prompt, width);
                    let visible = make(&visible_prompt, width + 4);
                    let legacy = visible_text(&format!(
                        "{}{}{}",
                        visible.prompt_indicator, visible.before_cursor, visible.after_cursor
                    ));
                    let expected = legacy
                        .split('\n')
                        .map(|row| {
                            row.strip_prefix(">>> ")
                                .or_else(|| row.strip_prefix("::: "))
                                .unwrap_or(row)
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    assert_eq!(
                        visible_text(&format!(
                            "{}{}{}",
                            hidden.prompt_indicator, hidden.before_cursor, hidden.after_cursor
                        )),
                        expected,
                        "{text:?} {cursor} {width}"
                    );
                    assert!(
                        hidden.required_lines(width, false, None)
                            > hidden.distance_from_prompt(width)
                    );
                }
            }
        }
    }

    #[test]
    fn hidden_geometry_uses_visible_cells_for_cursor_clock_and_exit_tail() {
        let prompt = PrefixPrompt(InputPrefixDisplay::HideIndicators);
        let lines = PromptLines::new(&prompt, PromptEditMode::Emacs, None, "abcdefgh", "", "hint")
            .with_exit_after_cursor("::: )")
            .soft_wrapped(12, "::: ");
        assert_eq!(lines.cursor_pos(12), (8, 0));
        assert_eq!(lines.distance_from_prompt(12), 1);
        assert_eq!(lines.required_lines(12, false, None), 2);
        assert_eq!(lines.exit_after_cursor.as_deref(), Some("::: \r\n)"));
        assert_eq!(lines.prompt_str_left, "status\n");
        let empty = PromptLines::new(&prompt, PromptEditMode::Emacs, None, "", "", "")
            .soft_wrapped(80, "::: ");
        assert_eq!(empty.estimate_right_prompt_line_width(80), 6);
        assert_eq!(empty.prompt_height(80), 1);
    }

    #[test]
    fn hidden_connected_left_and_search_keep_their_own_visibility() {
        let prompt = PrefixPrompt(InputPrefixDisplay::HideLeftAndIndicators);
        let lines = PromptLines::new(&prompt, PromptEditMode::Emacs, None, "draft", "", "")
            .soft_wrapped(80, "::: ");
        assert_eq!(lines.prompt_str_left, "");
        assert_eq!(lines.cursor_pos(80), (5, 0));
        let search = PromptLines::new(
            &prompt,
            PromptEditMode::Emacs,
            Some(PromptHistorySearch::new(
                crate::PromptHistorySearchStatus::Passing,
                "key".to_owned(),
            )),
            "draft",
            "",
            "",
        )
        .soft_wrapped(80, "::: ");
        assert_eq!(search.prompt_indicator, "search: ");
        assert_eq!(search.prompt_str_right, "clock");
    }

    #[test]
    fn hidden_prefixes_at_narrow_widths_keep_every_draft_grapheme() {
        let prompt = PrefixPrompt(InputPrefixDisplay::HideIndicators);
        for width in 1..=5 {
            let lines = PromptLines::new(
                &prompt,
                PromptEditMode::Emacs,
                None,
                "abc日本e\u{301}",
                "",
                "",
            )
            .soft_wrapped(width, "::: ");
            assert_eq!(
                format!("{}{}", lines.prompt_indicator, lines.before_cursor)
                    .replace(['\r', '\n'], ""),
                "abc日本e\u{301}"
            );
            assert!(lines.cursor_pos(width).0 < width);
            assert!(
                lines.prompt_indicator.is_empty(),
                "width {width}, indicator {:?}",
                lines.prompt_indicator
            );
        }
    }

    impl Prompt for PrefixPrompt {
        fn input_prefix_display(&self) -> InputPrefixDisplay {
            self.0
        }
        fn render_prompt_left(&self) -> Cow<'_, str> {
            Cow::Borrowed("status\n")
        }
        fn render_prompt_right(&self) -> Cow<'_, str> {
            Cow::Borrowed("clock")
        }
        fn render_prompt_indicator(&self, _: PromptEditMode) -> Cow<'_, str> {
            Cow::Borrowed(">>> ")
        }
        fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
            Cow::Borrowed("::: ")
        }
        fn render_prompt_history_search_indicator(&self, _: PromptHistorySearch) -> Cow<'_, str> {
            Cow::Borrowed("search: ")
        }
    }

    #[rstest]
    #[case(
        "~/path/",
        "❯ ",
        "",
        100,
        (9, 0)
    )]
    #[case(
        "~/longer/path/\n",
        "❯ ",
        "test",
        100,
        (6, 0)
    )]
    #[case(
        "~/longer/path/",
        "\n❯ ",
        "test",
        100,
        (6, 0)
    )]
    #[case(
        "~/longer/path/\n",
        "\n❯ ",
        "test",
        100,
        (6, 0)
    )]
    #[case(
        "~/path/",
        "❯ ",
        "very long input that does not fit in a single line",
        40,
        (19, 1)
    )]
    #[case(
        "~/path/\n",
        "\n❯\n ",
        "very long input that does not fit in a single line",
        10,
        (1, 5)
    )]
    #[case(
        "~/path/",
        "❯ ",
        "this is a text that contains newlines\n::: and a multiline prompt",
        40,
        (26, 2)
    )]
    #[case(
        "~/path/",
        "❯ ",
        "this is a text that contains newlines\n::: and very loooooooooooooooong text that wraps",
        40,
        (8, 3)
    )]
    // A mid-resize terminal can report width 0 (#842); the cursor lands on
    // the home column instead of dividing by zero.
    #[case(
        "~/path/",
        "❯ ",
        "input",
        0,
        (0, 0)
    )]
    // A filled row leaves the cursor pending at the margin, which resolves to
    // the home column of the next row (#1141), not of the row it filled.
    #[case(
        "",
        "",
        "hello",
        5,
        (0, 1)
    )]
    // Wide graphemes cannot straddle the margin, so the terminal blanks the
    // trailing column and wraps early. Division read these as exact rows:
    // (1, 1) and (0, 1), the second a whole row adrift.
    #[case(
        "",
        "",
        "日本語日本語",
        11,
        (2, 1)
    )]
    #[case(
        "",
        "",
        "日本語日本語日本語日本",
        11,
        (2, 2)
    )]
    #[case(
        "",
        "",
        "日a日a日a日a",
        7,
        (6, 1)
    )]
    // A ZWJ sequence is one grapheme two columns wide, not three of six.
    #[case(
        "",
        "",
        "👨‍👩‍👧👨‍👩‍👧👨‍👩‍👧",
        5,
        (2, 1)
    )]
    // The prompt tail and the buffer lay out end to end, so the indicator
    // pushes the first wide grapheme off the row it would otherwise fit.
    #[case(
        "",
        "❯ ",
        "日本語",
        5,
        (4, 1)
    )]

    fn test_cursor_pos(
        #[case] prompt_str_left: &str,
        #[case] prompt_indicator: &str,
        #[case] before_cursor: &str,
        #[case] terminal_columns: u16,
        #[case] expected: (u16, u16),
    ) {
        let prompt_lines = PromptLines {
            prefixes: Default::default(),
            prompt_str_left: Cow::Borrowed(prompt_str_left),
            prompt_str_right: Cow::Borrowed(""),
            prompt_indicator: Cow::Borrowed(prompt_indicator),
            before_cursor: Cow::Borrowed(before_cursor),
            after_cursor: Cow::Borrowed(""),
            hint: Cow::Borrowed(""),
            right_prompt_on_last_line: false,
            exit_after_cursor: None,
        };

        let pos = prompt_lines.cursor_pos(terminal_columns);

        assert_eq!(pos, expected);
    }

    /// The reservation has to cover the row the cursor rests on, since
    /// `menu_start_row` opens the menu below it. A filled row and a trailing
    /// newline both put the cursor past the last row any glyph reaches, so
    /// counting drawn rows alone leaves the menu hanging off the end.
    #[rstest]
    #[case("> ", "abc", "", 20, 1)]
    // "> " plus 18 columns fills the row; the cursor is on the next one.
    #[case("> ", &"a".repeat(18), "", 20, 2)]
    // Same buffer, but text after the cursor already reaches that row.
    #[case("> ", &"a".repeat(18), "xyz", 20, 2)]
    #[case("> ", "ab\n", "", 20, 2)]
    // One column short of the margin, so nothing extra is owed.
    #[case("> ", &"a".repeat(17), "", 20, 1)]
    fn test_required_lines_covers_the_cursor_row(
        #[case] prompt_indicator: &str,
        #[case] before_cursor: &str,
        #[case] after_cursor: &str,
        #[case] terminal_columns: u16,
        #[case] expected: u16,
    ) {
        let prompt_lines = PromptLines {
            prefixes: Default::default(),
            prompt_str_left: Cow::Borrowed(""),
            prompt_str_right: Cow::Borrowed(""),
            prompt_indicator: Cow::Borrowed(prompt_indicator),
            before_cursor: Cow::Borrowed(before_cursor),
            after_cursor: Cow::Borrowed(after_cursor),
            hint: Cow::Borrowed(""),
            right_prompt_on_last_line: false,
            exit_after_cursor: None,
        };

        assert_eq!(
            prompt_lines.required_lines(terminal_columns, false, None),
            expected
        );
    }

    /// Rows down to the cursor, not rows the text occupies: a buffer ending on
    /// a newline draws nothing on the row the cursor sits on, and one filling
    /// the width exactly draws nothing on the row the wrap resolves to.
    #[rstest]
    #[case("", "> ", "abc", 20, 0)]
    // `.lines()` drops a trailing newline, so counting lines missed the row
    // the cursor had already moved to.
    #[case("", "> ", "abc\n", 20, 1)]
    #[case("", "> ", "ab\ncd\n", 20, 2)]
    // "> " plus 18 columns fills the row exactly.
    #[case("", "> ", &"a".repeat(18), 20, 1)]
    // A wide grapheme cannot straddle the margin, so the walk spends a row on
    // the one that will not fit where division reads an exact fit: eleven of
    // them on eleven columns is five per row, not five and a half.
    #[case("", "> ", "日本語日本語", 11, 1)]
    #[case("", "", &"日".repeat(11), 11, 2)]
    // A multiline prompt puts its own rows between the two.
    #[case("~/p\n", "> ", "abc", 20, 1)]
    // Mid-resize width (#842).
    #[case("", "> ", "abc", 0, 0)]
    fn test_distance_from_prompt(
        #[case] prompt_str_left: &str,
        #[case] prompt_indicator: &str,
        #[case] before_cursor: &str,
        #[case] terminal_columns: u16,
        #[case] expected: u16,
    ) {
        let prompt_lines = PromptLines {
            prefixes: Default::default(),
            prompt_str_left: Cow::Borrowed(prompt_str_left),
            prompt_str_right: Cow::Borrowed(""),
            prompt_indicator: Cow::Borrowed(prompt_indicator),
            before_cursor: Cow::Borrowed(before_cursor),
            after_cursor: Cow::Borrowed(""),
            hint: Cow::Borrowed(""),
            right_prompt_on_last_line: false,
            exit_after_cursor: None,
        };

        assert_eq!(
            prompt_lines.distance_from_prompt(terminal_columns),
            expected
        );
    }

    #[rstest]
    #[case::empty_prompt_still_owns_its_row("", "", 1)]
    #[case::single_row("~/path/", "> ", 1)]
    #[case::newline_in_the_prompt("~/path/\n", "> ", 2)]
    #[case::wrapped(&"a".repeat(25), "> ", 2)]
    fn test_prompt_height(
        #[case] prompt_str_left: &str,
        #[case] prompt_indicator: &str,
        #[case] expected: u16,
    ) {
        let prompt_lines = PromptLines {
            prefixes: Default::default(),
            prompt_str_left: Cow::Borrowed(prompt_str_left),
            prompt_str_right: Cow::Borrowed(""),
            prompt_indicator: Cow::Borrowed(prompt_indicator),
            before_cursor: Cow::Borrowed(""),
            after_cursor: Cow::Borrowed(""),
            hint: Cow::Borrowed(""),
            right_prompt_on_last_line: false,
            exit_after_cursor: None,
        };

        assert_eq!(prompt_lines.prompt_height(20), expected);
    }

    struct EditorPrompt {
        display: InputPrefixDisplay,
        left: &'static str,
        indicator: &'static str,
    }

    const LOCAL: EditorPrompt = EditorPrompt {
        display: InputPrefixDisplay::HideIndicators,
        left: "status bar\n",
        indicator: ">>> ",
    };
    const CONNECT_WITH_BAR: EditorPrompt = EditorPrompt {
        display: InputPrefixDisplay::HideIndicators,
        left: "remote bar\n",
        indicator: "> ",
    };
    const CONNECT_NO_BAR: EditorPrompt = EditorPrompt {
        display: InputPrefixDisplay::HideLeftAndIndicators,
        left: "~/Projects/ralph",
        indicator: "> ",
    };

    impl Prompt for EditorPrompt {
        fn input_prefix_display(&self) -> InputPrefixDisplay {
            self.display
        }
        fn render_prompt_left(&self) -> Cow<'_, str> {
            Cow::Borrowed(self.left)
        }
        fn render_prompt_right(&self) -> Cow<'_, str> {
            Cow::Borrowed("")
        }
        fn render_prompt_indicator(&self, _: PromptEditMode) -> Cow<'_, str> {
            Cow::Borrowed(self.indicator)
        }
        fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
            Cow::Borrowed("::: ")
        }
        fn render_prompt_history_search_indicator(&self, _: PromptHistorySearch) -> Cow<'_, str> {
            Cow::Borrowed("search: ")
        }
    }

    fn wrapped_draft(prompt: &EditorPrompt, draft: &str, width: u16) -> String {
        PromptLines::new(prompt, PromptEditMode::Emacs, None, draft, "", "")
            .soft_wrapped(width, "::: ")
            .before_cursor
            .into_owned()
    }

    #[rstest]
    #[case::local(LOCAL)]
    #[case::connect_with_bar(CONNECT_WITH_BAR)]
    #[case::connect_no_bar(CONNECT_NO_BAR)]
    fn a_line_that_fits_the_output_width_fits_one_input_row(#[case] prompt: EditorPrompt) {
        let line = "  their details: focus rules, the worker check, and the /";
        assert_eq!(wrapped_draft(&prompt, line, 58), line);
    }

    #[rstest]
    #[case::local(LOCAL)]
    #[case::connect_with_bar(CONNECT_WITH_BAR)]
    #[case::connect_no_bar(CONNECT_NO_BAR)]
    fn a_wrapped_input_row_keeps_the_line_indent(#[case] prompt: EditorPrompt) {
        assert_eq!(
            wrapped_draft(&prompt, "  alpha bravo charlie delta", 20),
            "  alpha bravo \r\n  charlie delta"
        );
    }

    #[test]
    fn a_visible_prefix_row_keeps_the_line_indent_after_the_marker() {
        let prompt = EditorPrompt {
            display: InputPrefixDisplay::Visible,
            ..LOCAL
        };
        assert_eq!(
            wrapped_draft(&prompt, "  alpha bravo charlie delta", 24),
            "  alpha bravo \r\n:::   charlie delta"
        );
    }

    #[test]
    fn a_row_narrower_than_the_shown_marker_does_not_panic() {
        let prompt = EditorPrompt {
            display: InputPrefixDisplay::Visible,
            ..LOCAL
        };
        for width in 0..=4 {
            let wrapped = wrapped_draft(&prompt, "  ab cd\n  ef gh", width);
            assert_eq!(
                wrapped.replace(['\r', '\n', ' ', ':'], ""),
                "abcdefgh",
                "width {width}"
            );
        }
    }

    #[test]
    fn an_indent_that_fills_the_row_is_dropped() {
        assert_eq!(
            wrapped_draft(&LOCAL, "          abc def", 10),
            "          \r\nabc def"
        );
    }
}
