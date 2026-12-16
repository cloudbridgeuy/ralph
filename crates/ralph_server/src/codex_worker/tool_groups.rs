use crate::process_tree::group_table;
use crate::transport::stdio::stop_groups;
use ralph_core::worker::{stray_groups, GroupRow};
use std::time::Duration;

fn server_group(rows: &[GroupRow]) -> u32 {
    let own = std::process::id();
    rows.iter()
        .find(|row| row.pid == own)
        .map_or(0, |row| row.pgid)
}

pub(super) fn stop_turn_tools(child_pid: u32, grace: Duration) {
    let rows = group_table();
    let groups = stray_groups(&rows, child_pid, server_group(&rows));
    if groups.is_empty() {
        return;
    }
    stop_groups(&groups, grace, || {
        let live = group_table();
        groups
            .iter()
            .any(|group| live.iter().any(|row| row.pgid == *group))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::stdio::spawn_piped;
    use crate::workers::escalation::stop_within;
    use ralph_core::worker::ChildSession;
    use std::process::Command;
    use std::thread;
    use std::time::Instant;

    fn strays(root: u32) -> Vec<u32> {
        let rows = group_table();
        stray_groups(&rows, root, server_group(&rows))
    }

    #[test]
    fn stop_turn_tools_kills_a_stray_group_and_spares_the_parent() {
        let mut command = Command::new("/bin/dash");
        command.args([
            "-c",
            "set -m; sleep 60 & set +m; while :; do wait; sleep 1; done",
        ]);
        let (mut child, _stdin, _stdout, _stderr) =
            spawn_piped(command, ChildSession::Group).unwrap();
        let root = child.id();
        let deadline = Instant::now() + Duration::from_secs(5);
        while strays(root).is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(strays(root).len(), 1);
        stop_turn_tools(root, Duration::from_millis(200));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !strays(root).is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(strays(root).is_empty());
        assert!(child.try_wait().unwrap().is_none());
        stop_within(&mut child, Duration::ZERO);
    }
}
