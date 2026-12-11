use super::requests::tests::serve_stub;
use super::OpencodeHost;
use crate::cursor_owner::write_file;
use ralph_core::worker::{HandoffFiles, WorkerId};
use std::path::Path;
use std::sync::Arc;

fn host_with(store: &Path, workers: &[&str]) -> Arc<OpencodeHost> {
    for worker in workers {
        let inbox = store.join("inbox").display().to_string();
        let record = format!(
            r#"{{"session_id":"ses_ralph{worker}","cwd":"/w","model":"m","inbox":"{inbox}"}}"#
        );
        write_file(&HandoffFiles::opencode(store, worker).session, &record).unwrap();
    }
    OpencodeHost::new(store.to_path_buf())
}

fn close_a(workers: &[&str], status: &str) -> bool {
    let store = tempfile::tempdir().unwrap();
    let host = host_with(store.path(), workers);
    serve_stub(&host, status, "{}");
    host.close(&WorkerId::parse("A").unwrap());
    let running = host.server().is_some();
    host.shutdown();
    running
}

#[test]
fn closing_the_last_worker_stops_the_server() {
    assert!(!close_a(&["A"], "200 OK"));
}

#[test]
fn closing_one_of_two_workers_keeps_the_server() {
    assert!(close_a(&["A", "B"], "200 OK"));
}

#[test]
fn a_failed_last_close_keeps_the_server() {
    assert!(close_a(&["A"], "500 Internal Server Error"));
}
