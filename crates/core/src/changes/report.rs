use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportChanges {
    #[default]
    Summary,
    Full,
    Off,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Divergence {
    pub ahead: u64,
    pub behind: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffTotals {
    pub files: usize,
    pub added: u64,
    pub removed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeSummary {
    pub branch: String,
    pub base: String,
    pub divergence: Divergence,
    pub totals: DiffTotals,
    pub dirty_files: usize,
    pub conflicts: Vec<String>,
}

pub fn parse_divergence(left_right_count: &str) -> Option<Divergence> {
    let mut counts = left_right_count.split_whitespace().map(str::parse);
    let behind = counts.next()?.ok()?;
    let ahead = counts.next()?.ok()?;
    Some(Divergence { ahead, behind })
}

pub fn parse_numstat(numstat: &str) -> DiffTotals {
    numstat.lines().fold(DiffTotals::default(), |totals, line| {
        let mut counts = line.split('\t').map(|count| count.parse().unwrap_or(0));
        DiffTotals {
            files: totals.files + 1,
            added: totals.added + counts.next().unwrap_or(0),
            removed: totals.removed + counts.next().unwrap_or(0),
        }
    })
}

pub fn parse_conflicts(merge_tree: &str) -> Vec<String> {
    merge_tree
        .split('\0')
        .skip(1)
        .take_while(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

fn files(count: usize) -> String {
    match count {
        1 => "1 file".to_string(),
        count => format!("{count} files"),
    }
}

pub fn summary_line(summary: &ChangeSummary) -> String {
    let ChangeSummary {
        branch,
        base,
        divergence: Divergence { ahead, behind },
        totals,
        dirty_files,
        conflicts,
    } = summary;
    let worktree = match dirty_files {
        0 => "worktree clean".to_string(),
        count => format!("worktree dirty: {}", files(*count)),
    };
    let merge = if conflicts.is_empty() {
        "merges clean".to_string()
    } else {
        format!("conflicts: {}", conflicts.join(", "))
    };
    format!(
        "{branch}: {ahead} ahead of {base}, {behind} behind · {} +{}/-{} · {worktree} · {merge}",
        files(totals.files),
        totals.added,
        totals.removed
    )
}

fn body(block: &str) -> Option<&str> {
    block.split_once('\n').map(|(_, body)| body)
}

pub fn full_blocks(spawn: Option<String>, turn: Option<String>) -> Vec<String> {
    let repeated = spawn.as_deref().and_then(body);
    let turn = turn.filter(|turn| repeated.is_none() || body(turn) != repeated);
    spawn.into_iter().chain(turn).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary() -> ChangeSummary {
        ChangeSummary {
            branch: "worker/GUZ-2194".to_string(),
            base: "main".to_string(),
            divergence: Divergence {
                ahead: 2,
                behind: 0,
            },
            totals: DiffTotals {
                files: 14,
                added: 274,
                removed: 6,
            },
            dirty_files: 0,
            conflicts: Vec::new(),
        }
    }

    #[test]
    fn a_clean_branch_that_merges_is_one_line() {
        assert_eq!(
            summary_line(&summary()),
            "worker/GUZ-2194: 2 ahead of main, 0 behind · 14 files +274/-6 · worktree clean · merges clean"
        );
    }

    #[test]
    fn a_dirty_conflicting_branch_names_the_file_count_and_the_conflicts() {
        let dirty = ChangeSummary {
            totals: DiffTotals {
                files: 1,
                added: 1,
                removed: 0,
            },
            dirty_files: 1,
            conflicts: vec!["a.rs".to_string(), "b.rs".to_string()],
            ..summary()
        };
        assert_eq!(
            summary_line(&dirty),
            "worker/GUZ-2194: 2 ahead of main, 0 behind · 1 file +1/-0 · worktree dirty: 1 file · conflicts: a.rs, b.rs"
        );
    }

    #[test]
    fn divergence_reads_the_base_side_as_behind_and_the_head_side_as_ahead() {
        assert_eq!(
            parse_divergence("3\t5"),
            Some(Divergence {
                ahead: 5,
                behind: 3
            })
        );
        assert_eq!(parse_divergence("x"), None);
    }

    #[test]
    fn numstat_sums_lines_and_counts_binary_files() {
        assert_eq!(
            parse_numstat("3\t1\ta.rs\n-\t-\tb.bin\n10\t0\tc.rs\n"),
            DiffTotals {
                files: 3,
                added: 13,
                removed: 1
            }
        );
    }

    #[test]
    fn conflicts_are_the_names_between_the_tree_and_the_messages() {
        assert_eq!(
            parse_conflicts("abc\0a.rs\0dir/b c.rs\0\x001\0a.rs\0Auto-merging\0"),
            ["a.rs", "dir/b c.rs"]
        );
        assert!(parse_conflicts("abc\0").is_empty());
    }

    #[test]
    fn identical_full_blocks_print_once() {
        let spawn = "changed in worker A since spawn\n a.rs | 1 +".to_string();
        let turn = "changed in worker A during turn 1\n a.rs | 1 +".to_string();
        assert_eq!(
            full_blocks(Some(spawn.clone()), Some(turn)),
            [spawn.as_str()]
        );
    }

    #[test]
    fn different_full_blocks_both_print() {
        let spawn = "since spawn\n a.rs | 1 +".to_string();
        let turn = "during turn 1\nno changes".to_string();
        assert_eq!(
            full_blocks(Some(spawn.clone()), Some(turn.clone())),
            [spawn, turn.clone()]
        );
        assert_eq!(full_blocks(None, Some(turn.clone())), [turn]);
    }
}
