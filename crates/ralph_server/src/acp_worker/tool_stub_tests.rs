use super::*;
use ralph_core::worker::{tool_path, ToolMark};

const FIXTURE: &str = include_str!("../../../core/src/worker/headless/tools/fixtures/agy.jsonl");

fn open_tool(store: &Path) -> Option<(u64, usize, String)> {
    let text = fs::read_to_string(tool_path(store, "A")).ok()?;
    ToolMark::parse(&text).map(|mark| (mark.since, mark.others, mark.label()))
}

#[test]
fn typed_agy_notifications_drive_the_tool_mark() {
    let dir = tempfile::tempdir().unwrap();
    let markers = WorkerMarkers::new(dir.path(), "A");
    let heartbeat = Heartbeat::new(markers.activity, markers.gone);
    let seen: Vec<_> = FIXTURE
        .lines()
        .enumerate()
        .map(|(at, line)| {
            let frame: serde_json::Value = serde_json::from_str(line).unwrap();
            let notification: SessionNotification =
                serde_json::from_value(frame["params"].clone()).unwrap();
            heartbeat.touch_tools(tool_signals(&notification.update, at as u64));
            open_tool(dir.path())
        })
        .collect();
    let open = |since, others, kind: &str| Some((since, others, kind.to_string()));
    assert_eq!(
        seen,
        [
            None,
            open(1, 0, "read"),
            None,
            open(3, 0, "execute"),
            open(3, 1, "execute"),
            open(3, 0, "execute"),
            None,
            None,
            open(8, 0, "search"),
            open(8, 0, "search"),
            None,
            None,
        ]
    );
}
