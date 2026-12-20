use crate::worker_mcp::Inbox;
use chrono::Utc;
use ralph_core::inbox_tool::{dismissal_text, inbox_text, parse_inbox_args, InboxCall};
use serde_json::Value;

pub fn answer(inbox: &Inbox, args: &Value) -> Result<String, String> {
    let unreadable = |e| format!("Could not read the inbox: {e}");
    match parse_inbox_args(args)? {
        InboxCall::Read(query) => {
            let ledger = inbox.ledger().map_err(unreadable)?;
            inbox_text(query, ledger.entries(), Utc::now())
        }
        InboxCall::Dismiss(id, reason) => {
            dismissal_text(&inbox.dismiss(id, &reason).map_err(unreadable)?, &reason)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::inbox::Selection;
    use ralph_core::inbox_history::Fate;
    use ralph_core::worker::Report;
    use serde_json::json;

    #[test]
    fn showing_a_report_leaves_it_unread() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::new(dir.path().join("inbox"));
        let report: Report = serde_json::from_value(json!({
            "worker": "GUZ-1", "at": "2026-01-01T00:00:00Z", "status": "done", "text": "all green"
        }))
        .unwrap();
        inbox.post(&report, 1).unwrap();
        let listed = answer(&inbox, &json!({})).unwrap();
        assert!(
            listed.starts_with("id 1 · #1 · GUZ-1 · done · "),
            "{listed}"
        );
        let shown = answer(&inbox, &json!({"id": "1"})).unwrap();
        assert!(shown.ends_with("\n\nall green"), "{shown}");
        assert_eq!(inbox.unread_count().unwrap(), 1);
        assert_eq!(
            inbox
                .drain(Selection::All, ralph_core::inbox_history::Fate::Sent)
                .unwrap(),
            [report]
        );
    }

    fn post(inbox: &Inbox, worker: &str, status: &str, n: u64) -> Report {
        let report: Report = serde_json::from_value(json!({
            "worker": worker, "at": "2026-01-01T00:00:00Z", "status": status, "text": "body"
        }))
        .unwrap();
        inbox.post(&report, n).unwrap();
        report
    }

    #[test]
    fn dismissing_removes_the_report_and_records_dismissed_with_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::new(dir.path().join("inbox"));
        post(&inbox, "GUZ-1", "done", 1);
        let kept = post(&inbox, "GUZ-2", "done", 2);
        let said = answer(&inbox, &json!({"id": "1", "dismiss": "duplicate of 2"}));
        assert_eq!(
            said,
            Ok("Dismissed report 1 (GUZ-1 · done): duplicate of 2".to_string())
        );
        assert_eq!(inbox.peek().unwrap(), [kept]);
        let (_, history) = inbox.with_history().unwrap();
        let fates: Vec<(String, Fate)> = history
            .into_iter()
            .map(|gone| (gone.id.to_string(), gone.fate))
            .collect();
        assert_eq!(
            fates,
            [(
                "1".to_string(),
                Fate::Dismissed("duplicate of 2".parse().unwrap())
            )]
        );
    }

    #[test]
    fn a_refused_dismissal_leaves_the_ledger_and_history_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::new(dir.path().join("inbox"));
        let question = post(&inbox, "GUZ-1", "question", 1);
        let said = answer(&inbox, &json!({"id": "1", "dismiss": "stale"}));
        assert_eq!(
            said,
            Err(
                "Report 1 is a question report: it needs the person and cannot be dismissed."
                    .to_string()
            )
        );
        assert_eq!(inbox.peek().unwrap(), [question]);
        assert!(inbox.with_history().unwrap().1.is_empty());
    }

    #[test]
    fn a_report_already_read_is_not_dismissed_again() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::new(dir.path().join("inbox"));
        post(&inbox, "GUZ-1", "done", 1);
        inbox.drain(Selection::All, Fate::Sent).unwrap();
        let said = answer(&inbox, &json!({"id": "1", "dismiss": "stale"}));
        assert!(said.is_err_and(|text| text.starts_with("Report 1 is not in the inbox")));
        let (_, history) = inbox.with_history().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].fate, Fate::Sent);
    }
}
