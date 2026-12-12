pub fn parse_ps(output: &str) -> Vec<(u32, u32)> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let parent = fields.next()?.parse().ok()?;
            Some((pid, parent))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupRow {
    pub pid: u32,
    pub ppid: u32,
    pub pgid: u32,
    pub command: String,
}

pub fn parse_group_rows(output: &str) -> Vec<GroupRow> {
    output
        .lines()
        .filter_map(|line| {
            let mut rest = line.trim_start();
            let mut number = || {
                let (field, tail) = rest.split_once(char::is_whitespace)?;
                rest = tail.trim_start();
                field.parse().ok()
            };
            let (pid, ppid, pgid) = (number()?, number()?, number()?);
            let command = rest.trim_end().to_string();
            Some(GroupRow {
                pid,
                ppid,
                pgid,
                command,
            })
        })
        .collect()
}

pub fn descendants(rows: &[(u32, u32)], root: u32) -> Vec<u32> {
    let mut found = vec![root];
    let mut next = 0;
    while next < found.len() {
        let parent = found[next];
        next += 1;
        for (pid, ppid) in rows {
            if *ppid == parent && !found.contains(pid) {
                found.push(*pid);
            }
        }
    }
    found.remove(0);
    found
}

pub fn stray_groups(rows: &[GroupRow], root: u32, server_pgid: u32) -> Vec<u32> {
    let tree: Vec<(u32, u32)> = rows.iter().map(|row| (row.pid, row.ppid)).collect();
    let own = rows
        .iter()
        .find(|row| row.pid == root)
        .map_or(root, |row| row.pgid);
    let mut groups: Vec<u32> = descendants(&tree, root)
        .into_iter()
        .filter_map(|pid| rows.iter().find(|row| row.pid == pid))
        .map(|row| row.pgid)
        .filter(|group| *group != own && *group != server_pgid)
        .collect();
    groups.sort_unstable();
    groups.dedup();
    groups
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tracked {
    pub pid: u32,
    pub start: String,
}

pub fn still_running(snapshot: &[Tracked], start_of: impl Fn(u32) -> Option<String>) -> Vec<u32> {
    snapshot
        .iter()
        .filter(|tracked| start_of(tracked.pid).is_some_and(|start| start == tracked.start))
        .map(|tracked| tracked.pid)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PS_OUTPUT: &str = "    1     0\n  100     1\n  200   100\n  300   200\n  301   200\n  400     1\n  500   300\nbogus line\n";

    #[test]
    fn stray_groups_skip_the_server_group_and_unrelated_trees() {
        let rows = parse_group_rows(
            "10 1 10 ralph\n100 10 100 codex\n200 100 200 sh\n201 200 200 sleep\n300 100 100 mcp\n400 100 10 helper\n500 1 500 other\n",
        );
        assert_eq!(stray_groups(&rows, 100, 10), vec![200]);
        assert!(stray_groups(&rows, 999, 10).is_empty());
    }

    #[test]
    fn parse_ps_reads_pid_and_parent_rows() {
        let rows = parse_ps(PS_OUTPUT);
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[2], (200, 100));
        assert_eq!(parse_ps(""), Vec::new());
    }

    #[test]
    fn descendants_walk_the_whole_tree_without_the_root() {
        let rows = parse_ps(PS_OUTPUT);
        assert_eq!(descendants(&rows, 100), vec![200, 300, 301, 500]);
        assert_eq!(descendants(&rows, 301), Vec::<u32>::new());
        assert_eq!(descendants(&rows, 999), Vec::<u32>::new());
    }

    #[test]
    fn descendants_survive_a_parent_cycle() {
        let rows = vec![(2, 1), (3, 2), (2, 3)];
        assert_eq!(descendants(&rows, 1), vec![2, 3]);
    }

    #[test]
    fn parse_group_rows_keeps_the_whole_command() {
        let rows =
            parse_group_rows("  45373     1 44233 /v/node /v/index.js worker-server\nbogus\n");
        assert_eq!(
            rows,
            vec![GroupRow {
                pid: 45373,
                ppid: 1,
                pgid: 44233,
                command: "/v/node /v/index.js worker-server".to_string(),
            }]
        );
    }

    #[test]
    fn only_pids_with_an_unchanged_start_time_are_still_running() {
        let tracked = |pid, start: &str| Tracked {
            pid,
            start: start.to_string(),
        };
        let snapshot = vec![tracked(10, "a"), tracked(11, "b"), tracked(12, "c")];
        let now = |pid| match pid {
            10 => Some("a".to_string()),
            11 => Some("reused".to_string()),
            _ => None,
        };
        assert_eq!(still_running(&snapshot, now), vec![10]);
    }
}
