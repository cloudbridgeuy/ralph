use crate::chat_status::truncate_to_width;
use crate::chat_thread::{AutoMode, ThreadId, ThreadMeta};
use crate::chat_thread_id::ThreadLabel;
use crate::worker::{Report, ReportKind, Sender};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub struct ThreadClosedNotice {
    pub merge: &'static str,
    pub drop: &'static str,
}

pub const THREAD_CLOSED_NOTICE: ThreadClosedNotice = ThreadClosedNotice {
    merge: " closed \u{b7} Enter to merge or keep it",
    drop: " closed \u{b7} Enter to drop or keep it",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseEvent {
    Closed,
    Switched,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosePlan {
    Nothing,
    MarkOnly,
    MarkAndReport,
}

pub fn close_plan(event: CloseEvent, meta: &ThreadMeta) -> ClosePlan {
    if meta.auto.is_none() || meta.merged.is_some() || meta.parked.is_some() {
        return ClosePlan::Nothing;
    }
    match event {
        CloseEvent::Closed => ClosePlan::MarkAndReport,
        CloseEvent::Switched => ClosePlan::MarkOnly,
        CloseEvent::Other => ClosePlan::Nothing,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseChoice {
    RefusedInMain,
    Close(AutoMode),
}

pub fn close_choice(
    stored: Option<AutoMode>,
    flag: Option<AutoMode>,
    is_main: bool,
) -> CloseChoice {
    match is_main {
        true => CloseChoice::RefusedInMain,
        false => CloseChoice::Close(flag.or(stored).unwrap_or(AutoMode::Merge)),
    }
}

pub fn thread_closed_notice(name: &impl std::fmt::Display, auto: AutoMode) -> String {
    let suffix = match auto {
        AutoMode::Merge => THREAD_CLOSED_NOTICE.merge,
        AutoMode::Drop => THREAD_CLOSED_NOTICE.drop,
    };
    format!("{name}{suffix}")
}

pub fn thread_closed_report(name: &ThreadId, auto: AutoMode, at: DateTime<Utc>) -> Report {
    Report::thread_closed(name, at, thread_closed_notice(name, auto))
}

pub fn with_auto(meta: &ThreadMeta, auto: Option<AutoMode>) -> Option<ThreadMeta> {
    auto.filter(|auto| meta.auto != Some(*auto))
        .map(|auto| ThreadMeta {
            auto: Some(auto),
            ..meta.clone()
        })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub reason: RefusalReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusalReason(String);

impl RefusalReason {
    pub fn new(message: &str) -> Self {
        Self(message.to_string())
    }

    pub fn headline(&self) -> &str {
        self.0.lines().next().unwrap_or_default()
    }
}

pub fn with_refusal(meta: &ThreadMeta, refusal: Refusal) -> ThreadMeta {
    ThreadMeta {
        closed: false,
        refused: Some(refusal),
        ..meta.clone()
    }
}

pub fn clear_closed(meta: &ThreadMeta) -> Option<ThreadMeta> {
    (meta.closed || meta.refused.is_some()).then(|| ThreadMeta {
        closed: false,
        refused: None,
        ..meta.clone()
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingClose {
    pub name: ThreadId,
    pub label: ThreadLabel,
    pub auto: AutoMode,
}

pub fn pending_closes(threads: &[(ThreadId, ThreadMeta)]) -> Vec<PendingClose> {
    threads
        .iter()
        .filter(|(_, meta)| meta.closed && meta.merged.is_none() && meta.parked.is_none())
        .filter_map(|(name, meta)| {
            meta.auto.map(|auto| PendingClose {
                name: name.clone(),
                label: meta.label(name),
                auto,
            })
        })
        .collect()
}

pub fn close_footer(closes: &[PendingClose], width: usize) -> Option<String> {
    let first = closes.first()?;
    let notice = thread_closed_notice(&first.label, first.auto);
    let line = match closes.len() {
        1 => notice,
        count => format!("{count} threads closed \u{b7} {notice}"),
    };
    Some(truncate_to_width(&line, width))
}

pub fn fresh_closes(pending: &[PendingClose], shown: &[ThreadId]) -> Vec<PendingClose> {
    pending
        .iter()
        .filter(|close| !shown.contains(&close.name))
        .cloned()
        .collect()
}

pub fn close_names(pending: &[PendingClose]) -> Vec<ThreadId> {
    pending.iter().map(|close| close.name.clone()).collect()
}

fn verb(auto: AutoMode) -> &'static str {
    match auto {
        AutoMode::Merge => "merge",
        AutoMode::Drop => "drop",
    }
}

pub fn close_question(name: &impl std::fmt::Display, auto: AutoMode) -> String {
    format!("{} {name}? [y/n]", verb(auto))
}

pub fn close_answer(line: Option<&str>) -> bool {
    line.is_some_and(|line| matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}

pub fn is_close_report(report: &Report) -> bool {
    report.status == ReportKind::ThreadClosed && matches!(report.from, Sender::Thread(_))
}

pub fn split_close_reports(reports: Vec<Report>) -> (Vec<Report>, Vec<Report>) {
    reports.into_iter().partition(is_close_report)
}

pub fn close_refusal(label: &ThreadLabel, id: &ThreadId, auto: AutoMode, reason: &str) -> String {
    format!(
        "{reason}\nthread {label} is kept; `ralph thread {} {id}` retries it.",
        verb(auto)
    )
}

pub fn settle_ask(named: &str, auto: AutoMode) -> String {
    close_question(&named, auto)
}

pub fn settle_busy(named: &str, auto: AutoMode) -> String {
    format!(
        "{}ing {named} (one paid curator call, up to 3 if the digest is refused)...",
        verb(auto)
    )
}

pub fn settle_done(named: &str, auto: AutoMode, body: &str) -> String {
    match auto {
        AutoMode::Merge => format!("merged thread {named}; the digest is in main's log\n{body}"),
        AutoMode::Drop => body.to_string(),
    }
}

pub fn settle_kept(named: &str) -> String {
    format!("thread {named} is kept.")
}

pub fn settle_refused(
    named: &str,
    id: &ThreadId,
    auto: AutoMode,
    reason: &RefusalReason,
) -> String {
    format!(
        "{}\nthread {named} is kept; `ralph thread {} {id}` retries it.",
        reason.headline(),
        verb(auto)
    )
}

pub fn settle_unsettled(named: &str) -> String {
    format!("thread {named} stays closed, unsettled; the next main chat asks again")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta_with(auto: Option<AutoMode>, closed: bool) -> ThreadMeta {
        ThreadMeta {
            name: None,
            base: 1,
            created: "t".to_string(),
            merged: None,
            parked: None,
            auto,
            model: None,
            closed,
            refused: None,
        }
    }

    #[test]
    fn reopening_a_thread_clears_its_refusal() {
        let refused = ThreadMeta {
            refused: Some(Refusal {
                reason: RefusalReason::new("in use\nsecond line"),
            }),
            ..meta_with(Some(AutoMode::Merge), false)
        };
        assert_eq!(
            clear_closed(&refused),
            Some(meta_with(Some(AutoMode::Merge), false))
        );
    }

    #[test]
    fn with_auto_sets_or_replaces_the_choice_and_ignores_none() {
        let fresh = meta_with(None, false);
        assert_eq!(
            with_auto(&fresh, Some(AutoMode::Merge)),
            Some(meta_with(Some(AutoMode::Merge), false))
        );
        let stored = meta_with(Some(AutoMode::Merge), false);
        assert_eq!(
            with_auto(&stored, Some(AutoMode::Drop)),
            Some(meta_with(Some(AutoMode::Drop), false))
        );
        assert_eq!(with_auto(&stored, Some(AutoMode::Merge)), None);
        assert_eq!(with_auto(&stored, None), None);
    }

    #[test]
    fn clear_closed_keeps_auto_and_skips_an_open_thread() {
        assert_eq!(
            clear_closed(&meta_with(Some(AutoMode::Drop), true)),
            Some(meta_with(Some(AutoMode::Drop), false))
        );
        assert_eq!(clear_closed(&meta_with(None, false)), None);
    }

    fn name() -> ThreadId {
        ThreadId::parse("side").unwrap()
    }

    fn live(auto: Option<AutoMode>) -> ThreadMeta {
        meta_with(auto, false)
    }

    #[test]
    fn close_plan_table() {
        let merge = live(Some(AutoMode::Merge));
        assert_eq!(
            close_plan(CloseEvent::Closed, &merge),
            ClosePlan::MarkAndReport
        );
        assert_eq!(
            close_plan(CloseEvent::Switched, &merge),
            ClosePlan::MarkOnly
        );
        assert_eq!(close_plan(CloseEvent::Other, &merge), ClosePlan::Nothing);
        for event in [CloseEvent::Closed, CloseEvent::Switched] {
            assert_eq!(close_plan(event, &live(None)), ClosePlan::Nothing);
            let merged = ThreadMeta {
                name: None,
                merged: Some(crate::chat_thread::Merged {
                    at: "t".to_string(),
                    digest: "d".to_string(),
                    landed: None,
                }),
                ..merge.clone()
            };
            assert_eq!(close_plan(event, &merged), ClosePlan::Nothing);
            let parked = ThreadMeta {
                name: None,
                parked: Some(crate::chat_thread::Parked {
                    at: "t".to_string(),
                }),
                ..merge.clone()
            };
            assert_eq!(close_plan(event, &parked), ClosePlan::Nothing);
        }
    }

    #[test]
    fn notice_text_is_exact_for_both_modes() {
        assert_eq!(
            thread_closed_notice(&name(), AutoMode::Merge),
            "side closed \u{b7} Enter to merge or keep it"
        );
        assert_eq!(
            thread_closed_notice(&name(), AutoMode::Drop),
            "side closed \u{b7} Enter to drop or keep it"
        );
    }

    #[test]
    fn report_carries_the_notice_under_a_per_thread_worker() {
        let report = thread_closed_report(
            &name(),
            AutoMode::Drop,
            "2026-01-01T00:00:00Z".parse().unwrap(),
        );
        assert_eq!(report.from.to_string(), "thread:side");
        assert_eq!(
            report.at,
            "2026-01-01T00:00:00Z"
                .parse::<chrono::DateTime<chrono::Utc>>()
                .unwrap()
        );
        assert_eq!(report.status.as_str(), "thread-closed");
        assert_eq!(report.text, "side closed \u{b7} Enter to drop or keep it");
    }

    fn pending(name: &str, auto: AutoMode) -> PendingClose {
        PendingClose {
            name: ThreadId::parse(name).unwrap(),
            label: ThreadLabel::parse(name).unwrap(),
            auto,
        }
    }

    #[test]
    fn close_footer_is_the_notice_for_one_pending_close_in_both_modes() {
        assert_eq!(
            close_footer(&[pending("auth", AutoMode::Merge)], 200).unwrap(),
            "auth closed \u{b7} Enter to merge or keep it"
        );
        assert_eq!(
            close_footer(&[pending("auth", AutoMode::Drop)], 200).unwrap(),
            "auth closed \u{b7} Enter to drop or keep it"
        );
    }

    #[test]
    fn the_closed_footer_names_the_label() {
        let close = PendingClose {
            label: ThreadLabel::parse("Auth work").unwrap(),
            ..pending("t4", AutoMode::Merge)
        };
        assert_eq!(
            close_footer(&[close], 200).unwrap(),
            "Auth work closed \u{b7} Enter to merge or keep it"
        );
    }

    #[test]
    fn close_footer_counts_several_and_names_the_first() {
        let closes = [
            pending("auth", AutoMode::Merge),
            pending("db", AutoMode::Drop),
        ];
        assert_eq!(
            close_footer(&closes, 200).unwrap(),
            "2 threads closed \u{b7} auth closed \u{b7} Enter to merge or keep it"
        );
    }

    #[test]
    fn fresh_closes_lists_an_unshown_close_once() {
        let pending = [pending("auth", AutoMode::Merge)];
        let fresh = fresh_closes(&pending, &[]);
        assert_eq!(fresh, pending);
        assert!(fresh_closes(&pending, &close_names(&fresh)).is_empty());
    }

    #[test]
    fn fresh_closes_keeps_only_the_new_names() {
        let pending = [
            pending("auth", AutoMode::Merge),
            pending("db", AutoMode::Drop),
        ];
        let shown = [ThreadId::parse("auth").unwrap()];
        assert_eq!(
            close_footer(&fresh_closes(&pending, &shown), 200).unwrap(),
            "db closed \u{b7} Enter to drop or keep it"
        );
    }

    #[test]
    fn fresh_closes_of_two_threads_is_the_counted_footer() {
        let pending = [
            pending("auth", AutoMode::Merge),
            pending("db", AutoMode::Drop),
        ];
        assert_eq!(
            close_footer(&fresh_closes(&pending, &[]), 200).unwrap(),
            "2 threads closed \u{b7} auth closed \u{b7} Enter to merge or keep it"
        );
    }

    #[test]
    fn a_name_no_longer_pending_is_forgotten_and_announces_again() {
        let both = [
            pending("auth", AutoMode::Merge),
            pending("db", AutoMode::Merge),
        ];
        let settled = [pending("db", AutoMode::Merge)];
        let shown = close_names(&settled);
        assert_eq!(shown, [ThreadId::parse("db").unwrap()]);
        assert_eq!(
            fresh_closes(&both, &shown),
            [pending("auth", AutoMode::Merge)]
        );
    }

    #[test]
    fn close_footer_is_absent_with_nothing_pending_and_fits_the_width() {
        assert_eq!(close_footer(&[], 200), None);
        let one = [pending("auth", AutoMode::Merge)];
        assert!((1..60).all(|w| close_footer(&one, w).unwrap().chars().count() <= w));
    }

    fn closed_meta(auto: Option<AutoMode>) -> ThreadMeta {
        ThreadMeta {
            closed: true,
            ..meta_with(auto, false)
        }
    }

    #[test]
    fn pending_closes_table() {
        let side = name();
        let other = ThreadId::parse("other").unwrap();
        let merged = ThreadMeta {
            name: None,
            merged: Some(crate::chat_thread::Merged {
                at: "t".to_string(),
                digest: "d".to_string(),
                landed: None,
            }),
            ..closed_meta(Some(AutoMode::Merge))
        };
        let parked = ThreadMeta {
            name: None,
            parked: Some(crate::chat_thread::Parked {
                at: "t".to_string(),
            }),
            ..closed_meta(Some(AutoMode::Merge))
        };
        let threads = vec![
            (side.clone(), closed_meta(Some(AutoMode::Drop))),
            (other.clone(), closed_meta(Some(AutoMode::Merge))),
            (
                ThreadId::parse("open").unwrap(),
                live(Some(AutoMode::Merge)),
            ),
            (ThreadId::parse("plain").unwrap(), closed_meta(None)),
            (ThreadId::parse("done").unwrap(), merged),
            (ThreadId::parse("away").unwrap(), parked),
        ];
        assert_eq!(
            pending_closes(&threads),
            vec![
                PendingClose {
                    label: ThreadLabel::of(&side),
                    name: side,
                    auto: AutoMode::Drop
                },
                PendingClose {
                    label: ThreadLabel::of(&other),
                    name: other,
                    auto: AutoMode::Merge
                },
            ]
        );
        assert!(pending_closes(&[]).is_empty());
    }

    #[test]
    fn close_question_is_exact_for_both_modes() {
        assert_eq!(
            close_question(&name(), AutoMode::Merge),
            "merge side? [y/n]"
        );
        assert_eq!(close_question(&name(), AutoMode::Drop), "drop side? [y/n]");
    }

    #[test]
    fn only_an_explicit_yes_is_yes() {
        for yes in ["y", "yes", " Y\n", "YES"] {
            assert!(close_answer(Some(yes)), "{yes}");
        }
        for no in ["n", "no", "", "\n", "maybe", "yy"] {
            assert!(!close_answer(Some(no)), "{no}");
        }
        assert!(!close_answer(None));
    }

    #[test]
    fn close_reports_split_from_digests_and_workers() {
        let closed = thread_closed_report(&name(), AutoMode::Merge, chrono::DateTime::UNIX_EPOCH);
        let digest = Report::merged(&name(), chrono::DateTime::UNIX_EPOCH, "x".to_string());
        let worker = Report::from_worker(
            &crate::worker::WorkerId::parse("w1").unwrap(),
            chrono::DateTime::UNIX_EPOCH,
            crate::worker::ReportStatus::Done,
            "x".to_string(),
        );
        assert!(is_close_report(&closed));
        assert!(!is_close_report(&digest));
        let (closes, rest) =
            split_close_reports(vec![digest.clone(), closed.clone(), worker.clone()]);
        assert_eq!(closes, vec![closed]);
        assert_eq!(rest, vec![digest, worker]);
    }

    #[test]
    fn a_refusal_names_the_reason_and_the_manual_command() {
        let merge = close_refusal(
            &ThreadLabel::of(&name()),
            &name(),
            AutoMode::Merge,
            "thread side is in use",
        );
        assert!(merge.contains("thread side is in use"), "{merge}");
        assert!(merge.contains("ralph thread merge side"), "{merge}");
        let drop = close_refusal(
            &ThreadLabel::of(&name()),
            &name(),
            AutoMode::Drop,
            "no thread side",
        );
        assert!(drop.contains("ralph thread drop side"), "{drop}");
    }

    const CHOICES: [Option<AutoMode>; 3] = [None, Some(AutoMode::Merge), Some(AutoMode::Drop)];

    #[test]
    fn close_in_main_is_refused_whatever_the_flag_or_stored_choice() {
        for stored in CHOICES {
            for flag in CHOICES {
                assert_eq!(close_choice(stored, flag, true), CloseChoice::RefusedInMain);
            }
        }
    }

    #[test]
    fn a_close_flag_replaces_the_stored_choice() {
        for stored in CHOICES {
            for flag in [AutoMode::Merge, AutoMode::Drop] {
                assert_eq!(
                    close_choice(stored, Some(flag), false),
                    CloseChoice::Close(flag),
                    "{stored:?}"
                );
            }
        }
    }

    #[test]
    fn a_close_with_no_flag_keeps_the_stored_choice() {
        for stored in [AutoMode::Merge, AutoMode::Drop] {
            assert_eq!(
                close_choice(Some(stored), None, false),
                CloseChoice::Close(stored)
            );
        }
    }

    #[test]
    fn a_close_with_no_flag_and_nothing_stored_means_merge() {
        assert_eq!(
            close_choice(None, None, false),
            CloseChoice::Close(AutoMode::Merge)
        );
    }

    fn telemetry() -> String {
        ThreadLabel::parse("telemetry").unwrap().with_id("t8")
    }

    #[test]
    fn the_ask_names_label_and_id_and_the_cost() {
        assert_eq!(
            settle_ask(&telemetry(), AutoMode::Merge),
            "merge telemetry (t8) into main? 1 curator call, up to 3 [y/n]"
        );
        assert_eq!(
            settle_ask(&telemetry(), AutoMode::Drop),
            "drop telemetry (t8)? [y/n]"
        );
    }

    #[test]
    fn an_unnamed_thread_shows_its_id_once() {
        let unnamed = ThreadLabel::parse("t8").unwrap().with_id("t8");
        assert_eq!(unnamed, "t8");
        assert_eq!(settle_kept(&unnamed), "kept t8");
    }

    #[test]
    fn the_busy_line_has_no_cost_note() {
        assert_eq!(
            settle_busy(&telemetry(), AutoMode::Merge),
            "merging telemetry (t8)\u{2026}"
        );
        assert_eq!(
            settle_busy(&telemetry(), AutoMode::Drop),
            "dropping telemetry (t8)\u{2026}"
        );
    }

    #[test]
    fn the_merge_result_is_one_line_then_the_digest() {
        assert_eq!(
            settle_done(&telemetry(), AutoMode::Merge, "[digest] x #t8:0"),
            "merged telemetry (t8) into main\n[digest] x #t8:0"
        );
    }

    #[test]
    fn a_kept_thread_is_one_line() {
        assert_eq!(settle_kept(&telemetry()), "kept telemetry (t8)");
    }

    #[test]
    fn a_refusal_is_one_line_and_a_retry_by_id() {
        let id = ThreadId::parse("t8").unwrap();
        let reason = RefusalReason::new("thread telemetry has workers (w1)\nsecond line");
        assert_eq!(
            settle_refused(&telemetry(), &id, AutoMode::Merge, &reason),
            "merge of telemetry (t8) refused: thread telemetry has workers (w1)\nretry: ralph thread merge t8"
        );
        assert_eq!(
            settle_refused(&telemetry(), &id, AutoMode::Drop, &reason),
            "drop of telemetry (t8) refused: thread telemetry has workers (w1)\nretry: ralph thread drop t8"
        );
    }

    #[test]
    fn a_connect_unsettled_line_names_label_and_id() {
        assert_eq!(
            settle_unsettled(&telemetry()),
            "telemetry (t8) stays closed; the next main chat asks again"
        );
    }

    #[test]
    fn the_footer_names_label_and_id() {
        let close = PendingClose {
            name: ThreadId::parse("t8").unwrap(),
            label: ThreadLabel::parse("telemetry").unwrap(),
            auto: AutoMode::Merge,
        };
        assert_eq!(
            close_footer(&[close], 80).unwrap(),
            "telemetry (t8) closed \u{b7} Enter to merge or keep it"
        );
    }
}
