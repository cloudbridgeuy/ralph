use crate::worker_mcp::Inbox;
use chrono::Utc;
use ralph_core::inbox_tool::{inbox_text, parse_inbox_args};
use serde_json::Value;

pub fn answer(inbox: &Inbox, args: &Value) -> Result<String, String> {
    let query = parse_inbox_args(args)?;
    let ledger = inbox
        .ledger()
        .map_err(|e| format!("Could not read the inbox: {e}"))?;
    inbox_text(query, ledger.entries(), Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::inbox::Selection;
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
}
