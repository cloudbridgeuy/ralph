use crate::frame::worker_header;
use crate::markdown::MarkdownTheme;
use crate::render::{render_markdown, RenderContext};
use crate::ui_theme::UiColors;
use ralph_core::chat_status::{Listing, INBOX_USAGE};
use ralph_core::inbox::{self, Pick, Position, Selection, UnreadTurn};
use ralph_core::inbox_history::{self, RECENT_LEFT};
use ralph_core::worker::Report;
use ralph_server::chat::ask::{yes_no, Ask};
use ralph_server::chat::monitor::Monitor;
use ralph_server::chat::scheduled_reports::ScheduledReports;
use ralph_server::worker_mcp::Inbox;
use std::io::{self, Write};

pub struct Display<'a> {
    pub ctx: RenderContext<'a>,
    pub theme: &'a MarkdownTheme,
    pub color: bool,
    pub ui: UiColors,
}

pub fn read(
    selection: Selection,
    reports: &[Report],
    display: &Display,
    width: usize,
    out: &mut dyn Write,
) -> io::Result<Option<UnreadTurn>> {
    match inbox::unread_turn(selection, reports) {
        Err(message) => {
            writeln!(out, "{message}")?;
            Ok(None)
        }
        Ok(turn) => {
            let shown: Vec<String> = reports
                .iter()
                .map(|report| render_report(report, display, width))
                .collect();
            write!(out, "{}", shown.join("\n\n"))?;
            Ok(Some(turn))
        }
    }
}

pub fn list(inbox: &Inbox, listing: Listing, out: &mut dyn Write) -> io::Result<()> {
    let text = match listing {
        Listing::Unread => inbox::list(inbox.ledger()?.entries(), chrono::Utc::now()),
        Listing::Recent => {
            let (ledger, left) = inbox.with_history()?;
            let rows = inbox_history::recent(ledger.entries(), &left);
            inbox_history::table(&rows, chrono::Utc::now())
        }
    };
    writeln!(out, "{text}")
}

pub fn peek(
    inbox: &Inbox,
    pick: Pick,
    display: &Display,
    width: usize,
    out: &mut dyn Write,
) -> io::Result<()> {
    let found = match pick {
        Pick::At(_) => inbox.ledger()?.find(pick).map(|e| e.report.clone()),
        Pick::Id(id) => {
            let (ledger, left) = inbox.with_history()?;
            inbox_history::recent(ledger.entries(), &left)
                .into_iter()
                .find(|row| row.id == id)
                .map(|row| row.report.clone())
        }
    };
    match (found, pick) {
        (Some(report), _) => writeln!(out, "{}", render_report(&report, display, width)),
        (None, Pick::At(position)) => {
            writeln!(out, "No report {position}. /inbox list shows the queue.")
        }
        (None, Pick::Id(id)) => writeln!(
            out,
            "No report id {id} in the last {RECENT_LEFT}. /inbox list --all shows them."
        ),
    }
}

pub fn drop_report(
    scheduled: &ScheduledReports,
    inbox: &Inbox,
    position: Position,
) -> io::Result<String> {
    Ok(match scheduled.drop_report(inbox, Pick::At(position))? {
        Some(_) => format!("Dropped report {position}."),
        None => format!("No report {position}. /inbox list shows the queue."),
    })
}

pub(crate) fn drop_all(monitor: &Monitor, ask: &mut dyn Ask) -> io::Result<String> {
    let plan = match inbox::DropAll::plan(monitor.inbox.ledger()?.entries()) {
        Ok(plan) => plan,
        Err(message) => return Ok(message),
    };
    if yes_no(ask, || plan.question()) != Some(true) {
        return Ok("cancelled, nothing dropped".to_string());
    }
    let mut dropped = 0;
    for &id in plan.ids() {
        if monitor
            .scheduled_reports
            .drop_report(&monitor.inbox, Pick::Id(id))?
            .is_some()
        {
            dropped += 1;
        }
    }
    Ok(plan.result(dropped))
}

pub fn usage(out: &mut dyn Write) -> io::Result<()> {
    writeln!(out, "{INBOX_USAGE}")
}

pub(super) fn render_report(report: &Report, display: &Display, width: usize) -> String {
    format!(
        "{}\n{}",
        worker_header(
            &report.from.to_string(),
            report.status,
            width,
            display.color.then_some(&display.theme.palette)
        ),
        render_markdown(&display.ctx, &report.text, display.theme)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::Highlighter;

    fn report(worker: &str) -> Report {
        Report::from_worker(
            &ralph_core::worker::WorkerId::parse(worker).unwrap(),
            "2026-11-17T00:00:00Z".parse().unwrap(),
            ralph_core::worker::ReportStatus::Done,
            format!("{worker} finished"),
        )
    }

    fn with_display<R>(check: impl FnOnce(&Display) -> R) -> R {
        let highlighter = Highlighter::new();
        let theme = MarkdownTheme::default();
        check(&Display {
            ctx: RenderContext::new(&highlighter, false),
            theme: &theme,
            color: false,
            ui: UiColors::default(),
        })
    }

    #[test]
    fn weakened_test_diff_renders_literal_signs_and_label() {
        use ralph_core::changes::red::{compare_interval, render, Interval, Review};
        use ralph_core::snapshot::RedNumber;
        let old = "#[test]\nfn rejects_over_limit() {\n    assert_eq!(limit, 10);\n}\n";
        let new = "#[test]\nfn rejects_over_limit() {\n    assert!(limit >= 10);\n    let _value = 2 * limit;\n}\n";
        let diff = compare_interval(
            Interval::Between(RedNumber(1), RedNumber(2)),
            "tests/limits.rs",
            old,
            new,
        );
        let mut report = report("w1");
        report.text = render(&[Review::Diff(diff)]).join("\n");
        let highlighter = Highlighter::new();
        let theme = MarkdownTheme::default();
        let display = Display {
            ctx: RenderContext::terminal(&highlighter)
                .with_viewport(crate::render::Viewport::fixed(100, 24)),
            theme: &theme,
            color: true,
            ui: UiColors::default(),
        };
        let text = crate::frame::strip_ansi(&render_report(&report, &display, 100));
        println!("{text}");
        assert!(
            text.contains("red 1 → red 2 · tests/limits.rs · rejects_over_limit"),
            "{text}"
        );
        assert!(text.contains("-    assert_eq!(limit, 10);"), "{text}");
        assert!(text.contains("+    assert!(limit >= 10);"), "{text}");
        assert!(text.contains("+    let _value = 2 * limit;"), "{text}");
        assert!(!text.contains('•'), "{text}");
        assert!(!text.contains('\\'), "{text}");
    }

    #[test]
    fn read_with_no_reports_writes_the_refusal_line() {
        let mut out = Vec::new();
        let turn = with_display(|display| read(Selection::Next, &[], display, 40, &mut out));
        assert!(turn.unwrap().is_none());
        assert_eq!(String::from_utf8(out).unwrap(), "No unread reports.\n");
    }

    #[test]
    fn read_writes_each_report_at_the_given_width() {
        let reports = [report("w1"), report("w2")];
        let mut out = Vec::new();
        let (turn, shown) = with_display(|display| {
            let turn = read(Selection::All, &reports, display, 40, &mut out);
            let shown: Vec<String> = reports
                .iter()
                .map(|r| render_report(r, display, 40))
                .collect();
            (turn, shown.join("\n\n"))
        });
        assert!(turn.unwrap().is_some());
        let out = String::from_utf8(out).unwrap();
        assert_eq!(out, shown);
        let header = worker_header(
            "w1",
            ralph_core::worker::ReportKind::Worker(ralph_core::worker::ReportStatus::Done),
            40,
            None,
        );
        assert!(out.starts_with(&format!("{header}\n")), "{out}");
    }

    #[test]
    fn usage_writes_the_usage_line() {
        let mut out = Vec::new();
        usage(&mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), format!("{INBOX_USAGE}\n"));
    }

    fn after_a_send(shown: impl FnOnce(&Inbox, &mut Vec<u8>) -> io::Result<()>) -> String {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::new(dir.path().join("inbox"));
        inbox.post(&report("w1"), 1).unwrap();
        inbox
            .drain(Selection::All, ralph_core::inbox_history::Fate::Sent)
            .unwrap();
        let mut out = Vec::new();
        shown(&inbox, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn list_all_shows_a_sent_report() {
        let text = after_a_send(|inbox, out| list(inbox, Listing::Recent, out));
        assert!(text.contains("id 1") && text.contains("sent"), "{text}");
    }

    #[test]
    fn peek_all_prints_a_sent_report_or_says_it_is_not_there() {
        let text = after_a_send(|inbox, out| {
            with_display(|display| {
                peek(inbox, Pick::Id("1".parse().unwrap()), display, 80, out)?;
                peek(inbox, Pick::Id("9".parse().unwrap()), display, 80, out)
            })
        });
        assert!(text.contains("w1 finished"), "{text}");
        assert!(
            text.contains("No report id 9 in the last 50. /inbox list --all shows them."),
            "{text}"
        );
    }
}
