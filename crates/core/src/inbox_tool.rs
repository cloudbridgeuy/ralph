use crate::chat_thread_auto::is_close_report;
use crate::inbox::{age, Entry, InboxId};
use crate::inbox_history::DismissReason;
use crate::worker::{Attention, ReportKind};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

pub const INBOX: &str = "inbox";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxQuery {
    List,
    Show(InboxId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboxCall {
    Read(InboxQuery),
    Dismiss(InboxId, DismissReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dismissal {
    Dismissed(Entry),
    NeedsPerson(InboxId, ReportKind),
    CloseReport(InboxId),
    NotUnread(InboxId),
}

pub fn dismissal(entries: &[Entry], id: InboxId) -> Dismissal {
    match entries.iter().find(|entry| entry.id == id) {
        None => Dismissal::NotUnread(id),
        Some(entry) if is_close_report(&entry.report) => Dismissal::CloseReport(id),
        Some(entry) => match entry.report.status.attention() {
            Attention::NeedsUser => Dismissal::NeedsPerson(id, entry.report.status),
            Attention::Informs => Dismissal::Dismissed(entry.clone()),
        },
    }
}

pub fn dismissal_text(dismissal: &Dismissal, reason: &DismissReason) -> Result<String, String> {
    match dismissal {
        Dismissal::Dismissed(entry) => Ok(format!(
            "Dismissed report {} ({} · {}): {reason}",
            entry.id, entry.report.from, entry.report.status
        )),
        Dismissal::NeedsPerson(id, kind) => Err(format!(
            "Report {id} is a {kind} report: it needs the person and cannot be dismissed."
        )),
        Dismissal::CloseReport(id) => Err(format!(
            "Report {id} closes a thread: it cannot be dismissed."
        )),
        Dismissal::NotUnread(id) => Err(not_unread(*id)),
    }
}

fn not_unread(id: InboxId) -> String {
    format!(
        "Report {id} is not in the inbox: read or dropped. Read reports are worker messages in the chat; use search with role worker."
    )
}

pub fn inbox_tool_definition() -> Value {
    json!({
        "name": INBOX,
        "description": "Read worker reports that have not reached the chat yet. Without id, list them: `id <id> · #<position> · <worker> · <status> · <age>`, oldest first; the person reads #<position> with /inbox read <position>. With id, show that report in full. Reading does not mark a report read. Reports already read are worker messages in the chat: use search with role worker. With id and dismiss, mark that report read without sending it to the chat; dismiss is the reason, for example `stale: superseded by 355` or `duplicate of 354`. Question and blocked reports need the person and cannot be dismissed.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {"type": "string", "description": "A report id from the list. Omit to list."},
                "dismiss": {"type": "string", "description": "With id: the short one-line reason to dismiss that report as stale or a duplicate."}
            }
        }
    })
}

pub fn parse_inbox_args(args: &Value) -> Result<InboxCall, String> {
    let present = |key: &str| args.get(key).filter(|value| !value.is_null());
    let reason = present("dismiss")
        .map(|reason| {
            reason
                .as_str()
                .unwrap_or_default()
                .parse::<DismissReason>()
                .map_err(|bad| bad.to_string())
        })
        .transpose()?;
    let Some(id) = present("id") else {
        return match reason {
            None => Ok(InboxCall::Read(InboxQuery::List)),
            Some(_) => Err("dismiss needs the id of the report to dismiss.".to_string()),
        };
    };
    let id: InboxId = id
        .as_str()
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| "id must be a report id from the inbox list.".to_string())?;
    Ok(match reason {
        None => InboxCall::Read(InboxQuery::Show(id)),
        Some(reason) => InboxCall::Dismiss(id, reason),
    })
}

pub fn inbox_text(
    query: InboxQuery,
    entries: &[Entry],
    now: DateTime<Utc>,
) -> Result<String, String> {
    let since = |entry: &Entry| age(&entry.report.at.to_rfc3339(), now);
    match query {
        InboxQuery::List if entries.is_empty() => Ok("No unread reports.".to_string()),
        InboxQuery::List => Ok(entries
            .iter()
            .zip(1..)
            .map(|(entry, position): (&Entry, usize)| {
                format!(
                    "id {} · #{position} · {} · {} · {}",
                    entry.id,
                    entry.report.from,
                    entry.report.status,
                    since(entry)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")),
        InboxQuery::Show(id) => entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| {
                format!(
                    "id {id} · {} · {} · {}\n\n{}",
                    entry.report.from,
                    entry.report.status,
                    since(entry),
                    entry.report.text
                )
            })
            .ok_or_else(|| not_unread(id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::{Arrival, ArrivalName, Ledger};
    use chrono::TimeDelta;
    use std::path::Path;

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap()
    }

    fn arrival(worker: &str, status: &str, secs_ago: i64, text: &str) -> Arrival {
        let at = now() - TimeDelta::seconds(secs_ago);
        Arrival {
            name: ArrivalName::from_path(Path::new(worker)).unwrap(),
            report: serde_json::from_value(
                json!({"worker": worker, "at": at, "status": status, "text": text}),
            )
            .unwrap(),
        }
    }

    fn ledger() -> Ledger {
        let mut ledger = Ledger::default();
        ledger.ingest([
            arrival("sent", "done", 900, "gone"),
            arrival("GUZ-2194", "done", 240, "first line\nsecond line"),
            arrival("GUZ-2179", "question", 30, "which one?"),
            arrival("GUZ-2205", "blocked", 20, "may I?"),
            arrival("thread:side", "thread-closed", 10, "side closed"),
        ]);
        ledger.remove(InboxId::FIRST);
        ledger
    }

    fn id(text: &str) -> InboxId {
        text.parse().unwrap()
    }

    #[test]
    fn inbox_id_round_trips_through_text() {
        assert_eq!(id("7").to_string(), "7");
        assert!("0".parse::<InboxId>().is_err());
    }

    #[test]
    fn no_id_lists_unread_reports_with_id_position_worker_kind_and_age() {
        assert_eq!(
            parse_inbox_args(&json!({})),
            Ok(InboxCall::Read(InboxQuery::List))
        );
        assert_eq!(
            inbox_text(InboxQuery::List, ledger().entries(), now()),
            Ok(
                "id 2 · #1 · GUZ-2194 · done · 4m\nid 3 · #2 · GUZ-2179 · question · 30s\nid 4 · #3 · GUZ-2205 · blocked · 20s\nid 5 · #4 · thread:side · thread-closed · 10s"
                    .to_string()
            )
        );
    }

    #[test]
    fn an_empty_inbox_lists_no_unread_reports() {
        assert_eq!(
            inbox_text(InboxQuery::List, &[], now()),
            Ok("No unread reports.".to_string())
        );
    }

    #[test]
    fn an_id_shows_the_whole_report_text() {
        assert_eq!(
            parse_inbox_args(&json!({"id": "2"})),
            Ok(InboxCall::Read(InboxQuery::Show(id("2"))))
        );
        assert_eq!(
            inbox_text(InboxQuery::Show(id("2")), ledger().entries(), now()),
            Ok("id 2 · GUZ-2194 · done · 4m\n\nfirst line\nsecond line".to_string())
        );
    }

    #[test]
    fn an_id_not_in_the_ledger_says_read_or_dropped() {
        assert_eq!(
            inbox_text(InboxQuery::Show(id("1")), ledger().entries(), now()),
            Err("Report 1 is not in the inbox: read or dropped. Read reports are worker messages in the chat; use search with role worker.".to_string())
        );
    }

    #[test]
    fn an_id_that_is_not_a_positive_integer_is_refused() {
        for bad in [json!("x"), json!("0"), json!("-1"), json!(""), json!(7)] {
            assert_eq!(
                parse_inbox_args(&json!({"id": bad})),
                Err("id must be a report id from the inbox list.".to_string()),
                "{bad}"
            );
        }
    }

    fn reason(text: &str) -> DismissReason {
        text.parse().unwrap()
    }

    #[test]
    fn id_with_dismiss_parses_a_dismissal_with_its_reason() {
        assert_eq!(
            parse_inbox_args(&json!({"id": "2", "dismiss": " duplicate of 1 "})),
            Ok(InboxCall::Dismiss(id("2"), reason("duplicate of 1")))
        );
    }

    #[test]
    fn dismiss_without_id_is_refused() {
        assert_eq!(
            parse_inbox_args(&json!({"dismiss": "stale"})),
            Err("dismiss needs the id of the report to dismiss.".to_string())
        );
    }

    #[test]
    fn a_blank_multiline_or_non_text_reason_is_refused() {
        for (bad, error) in [
            (json!(" "), "dismiss needs a short reason."),
            (json!("stale\nold"), "the dismiss reason must be one line."),
            (json!(7), "dismiss needs a short reason."),
        ] {
            assert_eq!(
                parse_inbox_args(&json!({"id": "2", "dismiss": bad})),
                Err(error.to_string()),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_done_report_is_dismissed() {
        let ledger = ledger();
        let found = dismissal(ledger.entries(), id("2"));
        assert_eq!(found, Dismissal::Dismissed(ledger.entries()[0].clone()));
        assert_eq!(
            dismissal_text(&found, &reason("stale: superseded by 9")),
            Ok("Dismissed report 2 (GUZ-2194 · done): stale: superseded by 9".to_string())
        );
    }

    #[test]
    fn question_and_blocked_reports_need_the_person() {
        let ledger = ledger();
        for (n, kind) in [("3", "question"), ("4", "blocked")] {
            let found = dismissal(ledger.entries(), id(n));
            assert_eq!(
                found,
                Dismissal::NeedsPerson(id(n), ReportKind::parse(kind).unwrap())
            );
            assert_eq!(
                dismissal_text(&found, &reason("stale")),
                Err(format!(
                    "Report {n} is a {kind} report: it needs the person and cannot be dismissed."
                ))
            );
        }
    }

    #[test]
    fn a_thread_close_report_is_refused() {
        let found = dismissal(ledger().entries(), id("5"));
        assert_eq!(found, Dismissal::CloseReport(id("5")));
        assert_eq!(
            dismissal_text(&found, &reason("stale")),
            Err("Report 5 closes a thread: it cannot be dismissed.".to_string())
        );
    }

    #[test]
    fn an_id_not_unread_is_not_dismissed() {
        let found = dismissal(ledger().entries(), id("1"));
        assert_eq!(found, Dismissal::NotUnread(id("1")));
        assert_eq!(
            dismissal_text(&found, &reason("stale")),
            Err("Report 1 is not in the inbox: read or dropped. Read reports are worker messages in the chat; use search with role worker.".to_string())
        );
    }
}
