use crate::chat::mute::Alerts;
use crate::frame::strip_ansi;
use crate::status_theme::StatusColors;
use ralph_core::chat_pair::{status_segment, PairId};
use ralph_core::chat_status::Status;
use ralph_core::status_queue::QueueCell;
use ralph_core::status_segments::{lines, Context, Lines, Separator, Shade, Span, Widths};
use ralph_server::chat::serve_proto::Bar;
use unicode_width::UnicodeWidthStr;

pub(in crate::chat) struct StatusLine {
    pub(in crate::chat) colors: StatusColors,
    pub(in crate::chat) separator: Separator,
    pub(in crate::chat) pair: PairId,
    pub(in crate::chat) alerts: Alerts,
}

pub(super) struct Running {
    pub(super) queued: usize,
}

impl StatusLine {
    pub(super) fn lines(&self, bar: Option<&Bar>, running: Option<Running>, columns: u16) -> Lines {
        let pair = status_segment(&self.pair, bar.and_then(|bar| bar.pair.as_ref()));
        let lead = Span {
            text: format!("{pair} "),
            fg: Shade::StoreFg,
            bg: Shade::BaseBg,
            bold: false,
        };
        let widths = Widths {
            prefix: usize::from(columns).saturating_sub(lead.text.width()),
            suffix: usize::from(columns),
        };
        let Some(bar) = bar else {
            return Lines {
                prefix: vec![lead],
                suffix: Vec::new(),
            };
        };
        let context = Context {
            mute: self.alerts.marker(),
            ..Context::from(bar.label.clone())
        };
        let mut status = Status::from(bar.clone());
        if let Some(Running { queued }) = running {
            status.queue = Some(QueueCell {
                running: true,
                count: queued,
                held: false,
            });
        }
        let mut shown = lines(&status, &context, widths, self.separator);
        shown.prefix.insert(0, lead);
        shown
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
    use ralph_core::inbox_alert::AlertConfig;

    fn width(spans: &[Span]) -> usize {
        spans.iter().map(|span| span.text.width()).sum()
    }

    #[test]
    fn both_bars_fill_the_pane_width() {
        let status = StatusLine {
            colors: StatusColors::default(),
            separator: Separator::Block,
            pair: PairId::parse("calm-otter").unwrap(),
            alerts: Alerts::new(AlertConfig {
                sound: false,
                notification: false,
                unknown_focus: Default::default(),
                terminal_status: None,
            }),
        };
        for columns in [44, 80] {
            let shown = status.lines(Some(&Bar::default()), None, columns);
            assert_eq!(width(&shown.prefix), usize::from(columns));
            assert_eq!(width(&shown.suffix), usize::from(columns));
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
