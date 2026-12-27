use crate::chat::mute::Alerts;
use crate::frame::strip_ansi;
use crate::status_theme::StatusColors;
use ralph_core::chat_status::Status;
use ralph_core::status_mode::{busy, holding};
use ralph_core::status_queue::QueueCell;
use ralph_core::status_segments::{compose, layout, segments, Context, Separator, Span};
use ralph_server::chat::serve_proto::Bar;
use termimad::crossterm::style::Color;

pub(in crate::chat) struct StatusLine {
    pub(in crate::chat) colors: StatusColors,
    pub(in crate::chat) separator: Separator,
    pub(in crate::chat) alerts: Alerts,
    pub(in crate::chat) leading: Color,
}

pub(super) enum Running {
    Turn { queued: usize },
    Busy { seconds: u64 },
    Hold { seconds: u64 },
}

impl StatusLine {
    pub(super) fn line(
        &self,
        bar: Option<&Bar>,
        running: Option<Running>,
        columns: u16,
    ) -> Vec<Span> {
        if bar.is_none() && !matches!(running, Some(Running::Busy { .. } | Running::Hold { .. })) {
            return Vec::new();
        }
        let columns = usize::from(columns);
        let context = Context {
            mute: self.alerts.marker(),
            ..bar
                .map(|bar| Context::from(bar.label.clone()))
                .unwrap_or_default()
        };
        let mut status = bar.cloned().map(Status::from).unwrap_or_default();
        if let Some(Running::Turn { queued }) = running {
            status.queue = Some(QueueCell {
                running: true,
                count: queued,
                held: false,
            });
        }
        let all = segments(&status, &context);
        let all = match running {
            Some(Running::Hold { seconds }) => holding(all, seconds),
            Some(Running::Busy { seconds }) => busy(all, seconds),
            Some(Running::Turn { .. }) | None => all,
        };
        let placed = layout(&all, columns, self.separator);
        compose(&all, &placed, columns, self.separator)
    }
}

#[derive(Default)]
pub(super) struct Boxed(Option<Vec<String>>);

impl Boxed {
    pub(super) fn row(&mut self, row: &str) -> Option<String> {
        let plain = strip_ansi(row);
        let plain = plain.trim();
        if plain.starts_with('\u{256d}') {
            self.0 = Some(Vec::new());
            return None;
        }
        if plain.starts_with('\u{2570}') {
            return self.0.take().map(|rows| rows.join("\n"));
        }
        let body = plain
            .strip_prefix('\u{2502}')
            .map(|inner| inner.trim_end_matches('\u{2502}').trim());
        match (&mut self.0, body) {
            (Some(rows), Some(body)) => {
                rows.push(body.to_string());
                None
            }
            _ => Some(plain.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_process::{Cache, Ctx, ProcessCell, SessionCost};
    use ralph_core::inbox_alert::AlertConfig;
    use ralph_core::status_segments::bar as segments_bar;
    use unicode_width::UnicodeWidthStr;

    fn width(spans: &[Span]) -> usize {
        spans.iter().map(|span| span.text.width()).sum()
    }

    fn status_line() -> StatusLine {
        StatusLine {
            colors: StatusColors::default(),
            separator: Separator::Block,
            alerts: Alerts::new(AlertConfig {
                sound: false,
                notification: false,
                unknown_focus: Default::default(),
                terminal_status: None,
            }),
            leading: Color::Magenta,
        }
    }

    #[test]
    fn one_line_is_the_local_bar_at_the_full_pane_width() {
        let status = Status {
            unread: 2,
            process: Some(ProcessCell {
                turn: 2,
                max_turns: 30,
                ctx: Ctx::Percent(65),
                cache: Cache::Left {
                    minutes: 59,
                    write_heavy: false,
                },
                reset: None,
                shift: Some(50),
                cost: Some(SessionCost {
                    total: 0.8,
                    delta: None,
                    missing: false,
                }),
            }),
            ..Status::default()
        };
        let pane = status_line();
        for columns in [44, 80, 120] {
            let shown = pane.line(Some(&Bar::from(&status)), None, columns);
            assert_eq!(width(&shown), usize::from(columns));
            let local = segments_bar(
                &status,
                &Context::default(),
                usize::from(columns),
                Separator::Block,
            );
            assert_eq!(shown, local, "{columns}");
        }
        assert_eq!(pane.line(None, None, 44), Vec::new());
    }

    #[test]
    fn active_hold_status_line_beats_work_and_inbox_at_all_widths() {
        use ralph_core::chat_status::WatchState;
        use ralph_core::status_segments::Shade;

        let pane = status_line();
        let statuses = [
            Status {
                unread: 2,
                ..Status::default()
            },
            Status {
                watches: vec![WatchState {
                    id: "watch:w1".into(),
                    left: None,
                }],
                ..Status::default()
            },
        ];
        for status in statuses {
            let bar = Bar::from(&status);
            for columns in [44, 80, 120] {
                for (seconds, expected) in
                    [(45, "HOLD 45s"), (540, "HOLD 9m"), (3900, "HOLD 1h05m")]
                {
                    let shown = pane.line(Some(&bar), Some(Running::Hold { seconds }), columns);
                    assert_eq!(width(&shown), usize::from(columns));
                    assert!(
                        shown.iter().any(|span| span.text.trim() == expected
                            && span.fg == Shade::ModeHoldFg
                            && span.bg == Shade::ModeHoldBg),
                        "{columns} {expected}: {shown:?}"
                    );
                    assert!(!shown
                        .iter()
                        .any(|span| span.text.contains("site-additions")));
                }
            }
        }
    }

    fn unboxed(rows: &[&str]) -> Vec<String> {
        let mut boxed = Boxed::default();
        rows.iter().filter_map(|row| boxed.row(row)).collect()
    }

    #[test]
    fn a_boxed_notice_becomes_one_message_without_its_frame() {
        let rows = [
            "\x1b[32m\u{256d}\u{2500}\u{2500}\u{256e}",
            "\u{2502} \x1b[1m\u{2713}\x1b[0m saved \u{2502}",
            "\u{2502}   more  \u{2502}",
            "\u{2570}\u{2500}\u{2500}\u{256f}",
        ];
        assert_eq!(unboxed(&rows), ["\u{2713} saved\nmore"]);
    }

    #[test]
    fn a_plain_row_passes_through_alone() {
        assert_eq!(
            unboxed(&["\u{2713} saved", "Warning: x"]),
            ["\u{2713} saved", "Warning: x"]
        );
    }
}
