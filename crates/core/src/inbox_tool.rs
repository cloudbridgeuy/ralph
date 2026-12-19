use crate::inbox::{age, Entry, InboxId};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

pub const INBOX: &str = "inbox";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxQuery {
    List,
    Show(InboxId),
}

pub fn inbox_tool_definition() -> Value {
    json!({
        "name": INBOX,
        "description": "Read worker reports that have not reached the chat yet. Without id, list them: `id <id> · #<position> · <worker> · <status> · <age>`, oldest first; the person reads #<position> with /inbox read <position>. With id, show that report in full. Reading does not mark a report read. Reports already read are worker messages in the chat: use search with role worker.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {"type": "string", "description": "A report id from the list. Omit to list."}
            }
        }
    })
}

pub fn parse_inbox_args(args: &Value) -> Result<InboxQuery, String> {
    let Some(id) = args.get("id").filter(|id| !id.is_null()) else {
        return Ok(InboxQuery::List);
    };
    id.as_str()
        .and_then(|id| id.parse().ok())
        .map(InboxQuery::Show)
        .ok_or_else(|| "id must be a report id from the inbox list.".to_string())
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
            .ok_or_else(|| {
                format!(
                    "Report {id} is not in the inbox: read or dropped. Read reports are worker messages in the chat; use search with role worker."
                )
            }),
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
        assert_eq!(parse_inbox_args(&json!({})), Ok(InboxQuery::List));
        assert_eq!(
            inbox_text(InboxQuery::List, ledger().entries(), now()),
            Ok(
                "id 2 · #1 · GUZ-2194 · done · 4m\nid 3 · #2 · GUZ-2179 · question · 30s"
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
            Ok(InboxQuery::Show(id("2")))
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
}
