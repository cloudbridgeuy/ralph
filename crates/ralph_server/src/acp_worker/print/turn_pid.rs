use super::{begin_result_grace, begin_start, live_group, on_spawned, Group, TurnProc};
use crate::agent_pid::AgentPidFile;
use crate::watches::locked;
use crate::workers::headless::Heartbeat;
use ralph_core::worker::Turns;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

pub(super) fn begin_turn(proc: &Mutex<TurnProc>, heartbeat: &Heartbeat, record: &AgentPidFile) {
    record.remove();
    heartbeat.clear_gone();
    *locked(proc) = begin_start();
}

pub(super) fn adopt_child(
    proc: &Mutex<TurnProc>,
    group: Group,
    closing: &AtomicBool,
    record: &AgentPidFile,
) -> Option<Group> {
    let mut state = locked(proc);
    let (next, held) = on_spawned(*state, group);
    *state = next;
    if !closing.load(Ordering::SeqCst) {
        record.write(group.pgid);
    }
    held
}

pub(super) fn end_on_result(turns: &Mutex<Turns>, proc: &Mutex<TurnProc>, record: &AgentPidFile) {
    record.remove();
    begin_result_grace(turns, proc);
}

pub(super) fn clear_then(record: &AgentPidFile, stop: impl FnOnce()) {
    record.remove();
    stop();
}

pub(super) fn retire_child(proc: &Mutex<TurnProc>, record: &AgentPidFile, stop: impl FnOnce(u32)) {
    let state = locked(proc);
    clear_then(record, || {
        let group = live_group(*state);
        drop(state);
        if let Some(group) = group {
            stop(group);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::worker::AgentPidRecord;
    use std::fs;
    use std::path::Path;

    const GROUP: Group = Group { pgid: 42, turn: 7 };

    fn record(store: &Path) -> AgentPidFile {
        AgentPidFile::new(store, "A")
    }

    fn seeded(store: &Path) -> AgentPidFile {
        let record = record(store);
        record.write(GROUP.pgid);
        record
    }

    #[test]
    fn a_new_turn_leaves_no_stale_pid_or_gone_mark() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");
        fs::write(&gone, "x").unwrap();
        let heartbeat = Heartbeat::new(dir.path().join("activity"), gone.clone());
        let record = seeded(dir.path());
        begin_turn(&Mutex::new(TurnProc::Idle), &heartbeat, &record);
        assert_eq!(record.read(), AgentPidRecord::Cleared);
        assert!(!gone.exists());
    }

    #[test]
    fn a_spawned_child_is_recorded_unless_the_worker_is_closing() {
        let dir = tempfile::tempdir().unwrap();
        let proc = Mutex::new(begin_start());
        let record = record(dir.path());
        adopt_child(&proc, GROUP, &AtomicBool::new(true), &record);
        assert_eq!(record.read(), AgentPidRecord::Cleared);
        adopt_child(&proc, GROUP, &AtomicBool::new(false), &record);
        assert!(matches!(
            record.read(),
            AgentPidRecord::Recorded { pid, .. } if pid.get() == GROUP.pgid
        ));
    }

    #[test]
    fn a_turn_result_removes_the_pid_record() {
        let dir = tempfile::tempdir().unwrap();
        let record = seeded(dir.path());
        let turns = Mutex::new(Turns::default());
        end_on_result(&turns, &Mutex::new(TurnProc::Idle), &record);
        assert_eq!(record.read(), AgentPidRecord::Cleared);
    }

    #[test]
    fn the_pid_record_is_cleared_when_the_stop_runs() {
        let dir = tempfile::tempdir().unwrap();
        let record = seeded(dir.path());
        let mut seen = None;
        clear_then(&record, || seen = Some(record.read()));
        assert_eq!(seen, Some(AgentPidRecord::Cleared));
    }

    #[test]
    fn a_retired_child_loses_its_pid_record_before_the_kill() {
        let dir = tempfile::tempdir().unwrap();
        let record = seeded(dir.path());
        let proc = Mutex::new(on_spawned(begin_start(), GROUP).0);
        let mut stopped = None;
        retire_child(&proc, &record, |group| {
            stopped = Some((group, record.read(), proc.try_lock().is_ok()));
        });
        assert_eq!(stopped, Some((GROUP.pgid, AgentPidRecord::Cleared, true)));
    }
}
