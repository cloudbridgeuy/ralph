use super::check_inbox;
use crate::chat::send_it::tests::held::monitor;
use ralph_core::chat_hold::{HoldCheck, HoldFilter};
use ralph_core::chat_status::{Status, WorkerState};
use ralph_core::worker::{Notice, WorkerId};
use ralph_core::workers_view::RowState;
use ralph_server::chat::check::UnmarkedExit;
use std::time::Instant;

#[test]
fn a_posted_unmarked_exit_counts_as_posted_for_hold() {
    let dir = tempfile::tempdir().unwrap();
    let monitor = monitor(dir.path());
    let status = Status {
        workers: vec![WorkerState {
            id: "A".to_string(),
            state: RowState::Gone,
        }],
        ..Status::default()
    };
    let held = HoldFilter::Source("A".to_string());
    for (notice, expected) in [
        (Notice::Pending, HoldCheck::Wait),
        (Notice::Posted, HoldCheck::Ended),
    ] {
        let exit = UnmarkedExit {
            since: Instant::now(),
            notice,
        };
        let id = WorkerId::parse("A").unwrap();
        monitor.check.lock().unwrap().unmarked.insert(id, exit);
        assert_eq!(check_inbox(&monitor, &held, &status).unwrap(), expected);
    }
}
