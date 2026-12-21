use super::frame::Need;
use super::*;
use ralph_core::worker::{Report as WorkerReport, ReportStatus};
use ralph_server::chat::serve_proto::decode_frame;

#[test]
fn inbox_push_displays_the_session_report_as_a_notice() {
    for (thread, label) in [(None, "main"), (Some("side"), "side")] {
        let frame = serde_json::json!({"v": VERSION, "id": 0, "body": {
            "type": "push", "seq": 1, "event": {
                "kind": "inbox", "thread": thread, "unread": 3,
                "report": {"worker": "w1", "status": "done", "at": "now", "text": "tests\npassed"}
            }
        }});
        let step = decode_frame::<ServerMsg>(&frame.to_string()).map(|frame| on_frame(frame.body));
        assert_eq!(
            step,
            Ok(plain(
                &format!("{label}/w1 done (3 unread): tests passed"),
                Origin::Inbox
            ))
        );
    }
}

pub(super) fn plain(line: &str, origin: Origin) -> Step {
    Step::Push(Push {
        line: line.into(),
        origin,
        ..Push::default()
    })
}

fn inbox_step(status: &str) -> Result<Step, String> {
    let frame = serde_json::json!({"v": VERSION, "id": 0, "body": {
        "type": "push", "seq": 1, "event": {
            "kind": "inbox", "thread": null, "unread": 1,
            "report": {"worker": "w1", "status": status, "at": "1970-01-01T00:00:00Z", "text": "hi"}
        }
    }});
    decode_frame::<ServerMsg>(&frame.to_string())
        .map(|frame| on_frame(frame.body))
        .map_err(|e| e.to_string())
}

#[test]
fn an_inbox_push_that_needs_the_user_carries_the_report_to_alert_on() {
    for status in [ReportStatus::Blocked, ReportStatus::Question] {
        let name = status.as_str();
        assert_eq!(
            inbox_step(name),
            Ok(Step::Push(Push {
                line: format!("main/w1 {name} (1 unread): hi"),
                needs_user: Some(Need::Report(WorkerReport::from_worker(
                    &ralph_core::worker::WorkerId::parse("w1").unwrap(),
                    chrono::DateTime::UNIX_EPOCH,
                    status,
                    "hi".into()
                ))),
                origin: Origin::Inbox,
            }))
        );
    }
}

#[test]
fn an_inbox_push_that_informs_or_has_an_unknown_status_is_a_plain_notice() {
    for status in ["done", "report", "failed", "from-the-future"] {
        assert_eq!(
            inbox_step(status),
            Ok(plain(
                &format!("main/w1 {status} (1 unread): hi"),
                Origin::Inbox
            )),
            "{status}"
        );
    }
}

fn alerts(step: Result<Step, String>) -> bool {
    matches!(step, Ok(Step::Push(push)) if push.needs_user.is_some())
}

#[test]
fn a_check_report_carries_the_report_to_alert_on() {
    assert!(alerts(inbox_step("check")));
}

#[test]
fn a_done_report_does_not_alert_over_connect() {
    assert!(!alerts(inbox_step("done")));
}

#[test]
fn a_send_it_stop_carries_its_notice_to_alert_on() {
    let frame = serde_json::json!({"v": VERSION, "id": 0, "body": {
        "type": "push", "seq": 1, "event": {
            "kind": "alert", "thread": "auth", "notice": "send-it stopped"
        }
    }});
    let step = decode_frame::<ServerMsg>(&frame.to_string()).map(|frame| on_frame(frame.body));
    assert_eq!(
        step,
        Ok(Step::Push(Push {
            line: "auth: send-it stopped".into(),
            needs_user: Some(Need::Stopped("auth: send-it stopped".into())),
            ..Push::default()
        }))
    );
}
