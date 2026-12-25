use crate::config::AppConfig;
use crate::snapshot::{base_of, run_diff, stdout_of, Snapshotter};
use crate::tool_path::tool_command;
use crate::warn::warn_if_err;
use ralph_core::changes::red::{render, Review};
use ralph_core::changes::report::{
    full_blocks, parse_conflicts, parse_divergence, parse_numstat, summary_line, ChangeSummary,
    ReportChanges,
};
use ralph_core::changes::{
    append_changes, diff_args, render_changes, spawn_request, turn_request, SnapshotRange,
};
use ralph_core::snapshot::{
    next_worker_red, next_worker_turn, parse_worker_reds, parse_worker_turns, red_ref,
    worker_owner, worker_ref, worker_ref_prefix, worker_refs, worker_refs_to_prune, RedNumber,
    WorkerSite, KEEP_TURNS,
};
use ralph_core::worker::ReportStatus;
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};

mod red;

pub struct WorkerChanges {
    snapshotter: Snapshotter,
    id: String,
    worktree: PathBuf,
}

impl WorkerChanges {
    pub fn open(site: &WorkerSite) -> Option<Self> {
        Some(Self {
            snapshotter: Snapshotter::open_worktree(
                &site.store,
                &site.worktree,
                &worker_owner(&site.id),
            )?,
            id: site.id.clone(),
            worktree: site.worktree.clone(),
        })
    }

    pub fn snapshot_red(&self) -> io::Result<RedNumber> {
        let red = next_worker_red(&self.reds()?)
            .ok_or_else(|| io::Error::other("red number exhausted"))?;
        self.snapshotter.snapshot(&red_ref(&self.id, red))?;
        Ok(red)
    }

    pub fn reds(&self) -> io::Result<Vec<RedNumber>> {
        Ok(parse_worker_reds(
            &self.id,
            &self.snapshotter.refs(&worker_ref_prefix(&self.id))?,
        ))
    }

    pub fn prepare_fresh(&self) {
        warn_if_err(self.clear_reds(), "Failed to clear worker red snapshots");
    }

    fn clear_reds(&self) -> io::Result<()> {
        let refs: Vec<_> = self
            .reds()?
            .into_iter()
            .map(|red| red_ref(&self.id, red))
            .collect();
        self.snapshotter.delete_refs(&refs)
    }

    pub fn turns(&self) -> io::Result<Vec<u64>> {
        Ok(parse_worker_turns(
            &self.id,
            &self.snapshotter.refs(&worker_ref_prefix(&self.id))?,
        ))
    }

    pub fn snapshot_turn(&self) -> io::Result<u64> {
        let turn = next_worker_turn(&self.turns()?);
        self.snapshotter.snapshot(&worker_ref(&self.id, turn))?;
        self.snapshotter.delete_refs(&worker_refs_to_prune(
            &self.id,
            &self.turns()?,
            KEEP_TURNS,
        ))?;
        Ok(turn)
    }

    pub fn snapshot_turn_or_warn(&self) -> Option<u64> {
        let turn = self.snapshot_turn();
        let snapshotted = turn.as_ref().ok().copied();
        warn_if_err(turn.map(|_| ()), "Failed to snapshot the worker turn");
        snapshotted
    }

    pub fn clear(&self) -> io::Result<()> {
        let mut refs = worker_refs(&self.id, &self.turns()?);
        refs.extend(self.reds()?.into_iter().map(|red| red_ref(&self.id, red)));
        self.snapshotter.delete_refs(&refs)?;
        self.snapshotter.remove_index()
    }

    fn worktree_git(&self, args: &[&str]) -> Command {
        let mut command = tool_command("git");
        command
            .arg("-C")
            .arg(&self.worktree)
            .args(args)
            .stdin(Stdio::null());
        command
    }

    fn git_text(&self, args: &[&str]) -> io::Result<String> {
        stdout_of(&mut self.worktree_git(args))
    }

    fn merge_base(&self) -> io::Result<String> {
        self.merge_base_with(&base_of(&self.worktree))
    }

    fn merge_base_with(&self, base: &str) -> io::Result<String> {
        self.git_text(&["merge-base", "HEAD", base])
    }

    fn conflicts_with(&self, base: &str) -> io::Result<Vec<String>> {
        let output = self
            .worktree_git(&[
                "merge-tree",
                "--write-tree",
                "--name-only",
                "-z",
                base,
                "HEAD",
            ])
            .output()?;
        match output.status.code() {
            Some(0) => Ok(Vec::new()),
            Some(1) => Ok(parse_conflicts(&String::from_utf8_lossy(&output.stdout))),
            _ => Err(io::Error::other("git merge-tree failed")),
        }
    }

    fn summary(&self, tree: &str) -> io::Result<String> {
        let base = base_of(&self.worktree);
        let counts = self.git_text(&[
            "rev-list",
            "--left-right",
            "--count",
            &format!("{base}...HEAD"),
        ])?;
        let merge_base = self.merge_base_with(&base)?;
        let numstat = stdout_of(
            self.worktree_git(&[
                "diff",
                "--numstat",
                "--no-ext-diff",
                "--no-textconv",
                &merge_base,
                tree,
                "--",
            ])
            .env(
                "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                self.snapshotter.side().join("objects"),
            ),
        )?;
        let status = self.git_text(&[
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--untracked-files=all",
        ])?;
        Ok(summary_line(&ChangeSummary {
            branch: self.git_text(&["rev-parse", "--abbrev-ref", "HEAD"])?,
            divergence: parse_divergence(&counts)
                .ok_or_else(|| io::Error::other("unreadable commit counts"))?,
            totals: parse_numstat(&numstat),
            dirty_files: status.lines().count(),
            conflicts: self.conflicts_with(&base)?,
            base,
        }))
    }

    fn since_spawn(&self, tree: &str) -> io::Result<String> {
        let merge_base = self.merge_base()?;
        let request = spawn_request(&self.id);
        let range = SnapshotRange {
            from: merge_base,
            to: Some(tree.to_string()),
        };
        let output = run_diff(&diff_args(&request, &range), |command| {
            command
                .env(
                    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                    self.snapshotter.side().join("objects"),
                )
                .current_dir(&self.worktree);
        })?;
        Ok(render_changes(&request, &output))
    }

    fn since_last_turn(&self, tree: String) -> io::Result<String> {
        let latest = self
            .turns()?
            .into_iter()
            .max()
            .ok_or_else(|| io::Error::other("no turn snapshot yet"))?;
        let request = turn_request(&self.id, latest + 1);
        self.snapshotter.render_diff(
            &request,
            &SnapshotRange {
                from: worker_ref(&self.id, latest),
                to: Some(tree),
            },
            self.snapshotter.current_base(),
        )
    }

    pub fn attach_to(&self, text: &str, status: ReportStatus) -> String {
        let mode = AppConfig::load()
            .map(|config| config.workers.report_changes)
            .unwrap_or_default();
        self.attach_as(text, status, mode)
    }

    fn change_blocks(&self, tree: String, mode: ReportChanges) -> Vec<String> {
        match mode {
            ReportChanges::Summary => self.summary(&tree).ok().into_iter().collect(),
            ReportChanges::Full => full_blocks(
                self.since_spawn(&tree).ok(),
                self.since_last_turn(tree).ok(),
            ),
            ReportChanges::Off => Vec::new(),
        }
    }

    fn attach_as(&self, text: &str, status: ReportStatus, mode: ReportChanges) -> String {
        let mut blocks = Vec::new();
        match self.snapshotter.write_tree() {
            Ok(tree) => {
                if status == ReportStatus::Done {
                    blocks.extend(render(&self.review(&tree)));
                }
                blocks.extend(self.change_blocks(tree, mode));
            }
            Err(_) if status == ReportStatus::Done => blocks.extend(render(&[Review::Unavailable])),
            Err(_) => {}
        }
        append_changes(text, &blocks)
    }
}

#[cfg(test)]
mod red_tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    fn setup() -> io::Result<(tempfile::TempDir, WorkerSite)> {
        let dir = tempfile::tempdir()?;
        let repo = dir.path().join("repo");
        fs::create_dir(&repo)?;
        assert!(Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&repo)
            .status()?
            .success());
        assert!(Command::new("git")
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@test",
                "commit",
                "--allow-empty",
                "-qm",
                "base"
            ])
            .current_dir(&repo)
            .status()?
            .success());
        let site = WorkerSite {
            store: dir.path().join("store"),
            id: "A".into(),
            worktree: repo,
        };
        Ok((dir, site))
    }

    fn open(site: &WorkerSite) -> io::Result<WorkerChanges> {
        WorkerChanges::open(site).ok_or_else(|| io::Error::other("open failed"))
    }

    #[test]
    fn signal_and_done_follow_input_order() -> io::Result<()> {
        let red = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"set_status","arguments":{"text":"assertion failed","red":"assertion_failed"}}}"#;
        let done = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"report","arguments":{"status":"done","text":"finished"}}}"#;
        for (input, unknown) in [
            (format!("{done}\n{red}\n"), true),
            (format!("{red}\n{done}\n"), false),
        ] {
            let (dir, site) = setup()?;
            fs::write(site.worktree.join("tests.rs"), "#[test]\nfn example() {}\n")?;
            let changes = open(&site)?;
            let inbox = crate::worker_mcp::Inbox::new(dir.path().join("inbox"));
            let mut output = Vec::new();
            crate::worker_mcp::run_stdio_server(
                "A",
                &inbox,
                Some(&changes),
                input.as_bytes(),
                &mut output,
            )?;
            let replies: Vec<serde_json::Value> = String::from_utf8(output)
                .map_err(io::Error::other)?
                .lines()
                .map(serde_json::from_str)
                .collect::<Result<_, _>>()?;
            assert_eq!(replies.len(), 2);
            assert!(replies
                .iter()
                .all(|reply| reply["result"]["isError"] == false));
            let reports = inbox.peek()?;
            assert_eq!(reports.len(), 1);
            assert_eq!(
                reports[0].text.contains("no red run known"),
                unknown,
                "{}",
                reports[0].text
            );
            assert_eq!(changes.reds()?, [RedNumber(1)]);
        }
        Ok(())
    }

    #[test]
    fn red_saves_dirty_tree() -> io::Result<()> {
        let (_dir, site) = setup()?;
        fs::write(site.worktree.join("new_test.rs"), "assert!(false);")?;
        let changes = open(&site)?;
        changes.snapshot_red()?;
        let output = Command::new("git")
            .arg("--git-dir")
            .arg(changes.snapshotter.side())
            .args(["show", "refs/ralph/workers/A/red-1:new_test.rs"])
            .output()?;
        assert!(output.status.success());
        assert_eq!(output.stdout, b"assert!(false);");
        Ok(())
    }

    #[test]
    fn close_clears_only_own_reds() -> io::Result<()> {
        let (_dir, site) = setup()?;
        let changes = open(&site)?;
        changes.snapshotter.snapshot("refs/ralph/workers/A/red-1")?;
        changes.snapshotter.snapshot("refs/ralph/workers/A/red-2")?;
        changes.snapshotter.snapshot("refs/ralph/workers/B/red-1")?;
        changes.clear()?;
        assert!(!changes
            .snapshotter
            .refs("refs/ralph/workers/A/")?
            .contains("/red-"));
        assert!(changes
            .snapshotter
            .refs("refs/ralph/workers/B/")?
            .contains("red-1"));
        Ok(())
    }

    #[test]
    fn fresh_spawn_clears_stale_reds() -> io::Result<()> {
        let (_dir, site) = setup()?;
        let changes = open(&site)?;
        changes.snapshot_turn()?;
        changes.snapshotter.snapshot("refs/ralph/workers/A/red-1")?;
        changes.prepare_fresh();
        assert!(!changes
            .snapshotter
            .refs("refs/ralph/workers/A/")?
            .contains("/red-"));
        assert_eq!(changes.turns()?, [0]);
        Ok(())
    }

    #[test]
    fn resume_keeps_reds() -> io::Result<()> {
        let (_dir, site) = setup()?;
        let changes = open(&site)?;
        changes.snapshotter.snapshot("refs/ralph/workers/A/red-1")?;
        assert_eq!(open(&site)?.reds()?, [RedNumber(1)]);
        Ok(())
    }

    #[test]
    fn red_order_and_turns_are_independent() -> io::Result<()> {
        let (_dir, site) = setup()?;
        let changes = open(&site)?;
        changes.snapshot_turn()?;
        for n in [10, 9, 1] {
            changes
                .snapshotter
                .snapshot(&format!("refs/ralph/workers/A/red-{n}"))?;
        }
        assert_eq!(changes.reds()?, [RedNumber(1), RedNumber(9), RedNumber(10)]);
        assert_eq!(changes.snapshot_red()?, RedNumber(11));
        assert_eq!(changes.turns()?, [0]);
        assert_eq!(changes.snapshot_turn()?, 1);
        let turns: Vec<u64> = (0..25).collect();
        let plain = turns
            .iter()
            .map(|n| worker_ref("A", *n))
            .collect::<Vec<_>>()
            .join("\n");
        let with_reds = format!("{plain}\nrefs/ralph/workers/A/red-9\nrefs/ralph/workers/A/red-10");
        let before = parse_worker_turns("A", &plain);
        let after = parse_worker_turns("A", &with_reds);
        assert_eq!(before, after);
        assert_eq!(next_worker_turn(&before), next_worker_turn(&after));
        assert_eq!(
            worker_refs_to_prune("A", &before, KEEP_TURNS),
            worker_refs_to_prune("A", &after, KEEP_TURNS)
        );
        assert_eq!(worker_refs_to_prune("A", &after, KEEP_TURNS).len(), 5);
        Ok(())
    }
    #[test]
    fn pruning_keeps_the_spawn_turn_and_close_removes_it() -> io::Result<()> {
        let (_dir, site) = setup()?;
        let changes = open(&site)?;
        for _ in 0..25 {
            changes.snapshot_turn()?;
        }
        let kept: Vec<u64> = std::iter::once(0).chain(6..25).collect();
        let mut turns = changes.turns()?;
        turns.sort_unstable();
        assert_eq!(turns, kept);
        assert_eq!(changes.snapshot_turn()?, 25);
        changes.clear()?;
        assert!(changes.turns()?.is_empty());
        Ok(())
    }

    #[test]
    fn no_red_only_for_tests() -> io::Result<()> {
        let (_dir, site) = setup()?;
        let changes = open(&site)?;
        fs::write(
            site.worktree.join("code.rs"),
            "#[cfg(test)]\nmod tests {\n}\nfn production() {}\n",
        )?;
        assert!(!changes
            .attach_to("done", ReportStatus::Done)
            .contains("no red run known"));
        fs::write(site.worktree.join("tests.rs"), "#[test] fn t() {}\n")?;
        assert!(changes
            .attach_to("done", ReportStatus::Done)
            .contains("Tests — no red run known"));
        Ok(())
    }
    fn git(site: &WorkerSite, args: &[&str]) -> io::Result<()> {
        let status = Command::new("git")
            .args(["-c", "user.name=test", "-c", "user.email=test@test"])
            .args(args)
            .current_dir(&site.worktree)
            .status()?;
        assert!(status.success(), "git {args:?}");
        Ok(())
    }

    fn commit(site: &WorkerSite, path: &str, body: &str) -> io::Result<()> {
        fs::write(site.worktree.join(path), body)?;
        git(site, &["add", path])?;
        git(site, &["commit", "-qm", path])
    }

    fn report_of(changes: &WorkerChanges, mode: ReportChanges) -> String {
        changes.attach_as("body", ReportStatus::Question, mode)
    }

    #[test]
    fn summary_mode_reports_one_line_for_a_committed_branch() -> io::Result<()> {
        let (_dir, site) = setup()?;
        git(&site, &["checkout", "-qb", "worker/A"])?;
        let changes = open(&site)?;
        changes.snapshot_turn()?;
        commit(&site, "a.rs", "one\ntwo\n")?;
        assert_eq!(
            report_of(&changes, ReportChanges::Summary),
            "body\n\nworker/A: 1 ahead of main, 0 behind · 1 file +2/-0 · worktree clean · merges clean"
        );
        Ok(())
    }

    #[test]
    fn summary_mode_reports_dirty_files_and_conflicts_with_main() -> io::Result<()> {
        let (_dir, site) = setup()?;
        git(&site, &["checkout", "-qb", "worker/A"])?;
        commit(&site, "a.rs", "worker\n")?;
        git(&site, &["checkout", "-q", "main"])?;
        commit(&site, "a.rs", "main\n")?;
        git(&site, &["checkout", "-q", "worker/A"])?;
        fs::write(site.worktree.join("new.rs"), "new\n")?;
        let changes = open(&site)?;
        assert_eq!(
            report_of(&changes, ReportChanges::Summary),
            "body\n\nworker/A: 1 ahead of main, 1 behind · 2 files +2/-0 · worktree dirty: 1 file · conflicts: a.rs"
        );
        Ok(())
    }

    #[test]
    fn full_mode_prints_identical_diffstats_once() -> io::Result<()> {
        let (_dir, site) = setup()?;
        let changes = open(&site)?;
        changes.snapshot_turn()?;
        fs::write(site.worktree.join("a.rs"), "one\n")?;
        let report = report_of(&changes, ReportChanges::Full);
        assert!(
            report.contains("changed in worker A since spawn\n"),
            "{report}"
        );
        assert!(!report.contains("during turn"), "{report}");
        assert_eq!(report.matches("a.rs |").count(), 1, "{report}");
        Ok(())
    }

    #[test]
    fn off_mode_adds_no_change_block() -> io::Result<()> {
        let (_dir, site) = setup()?;
        let changes = open(&site)?;
        changes.snapshot_turn()?;
        fs::write(site.worktree.join("a.rs"), "one\n")?;
        assert_eq!(report_of(&changes, ReportChanges::Off), "body");
        Ok(())
    }

    #[test]
    fn off_mode_keeps_the_red_test_warning() -> io::Result<()> {
        let (_dir, site) = setup()?;
        let changes = open(&site)?;
        fs::write(site.worktree.join("tests.rs"), "#[test] fn t() {}\n")?;
        let report = changes.attach_as("body", ReportStatus::Done, ReportChanges::Off);
        assert!(report.contains("no red run known"), "{report}");
        assert!(!report.contains("changed in worker"), "{report}");
        Ok(())
    }

    fn mixed_binary_review() -> io::Result<String> {
        let (_dir, site) = setup()?;
        let tests = site.worktree.join("tests");
        fs::create_dir(&tests)?;
        let binary = tests.join("a.bin");
        let rust = tests.join("limits.rs");
        fs::write(&binary, b"old\0")?;
        fs::write(
            &rust,
            "#[test]\nfn rejects_over_limit() {\n    assert_eq!(limit, 10);\n}\n",
        )?;
        let changes = open(&site)?;
        changes.snapshot_red()?;
        fs::write(&binary, b"new\0")?;
        fs::write(
            &rust,
            "#[test]\nfn rejects_over_limit() {\n    assert!(limit >= 10);\n}\n",
        )?;
        changes.snapshot_red()?;
        Ok(changes.attach_to("done", ReportStatus::Done))
    }

    #[test]
    fn binary_failure_keeps_other_file_diff() -> io::Result<()> {
        let text = mixed_binary_review()?;
        assert!(text.contains("-    assert_eq!(limit, 10);"), "{text}");
        assert!(text.contains("+    assert!(limit >= 10);"), "{text}");
        assert!(
            text.contains("red 1 → red 2 · tests/a.bin — test comparison unavailable"),
            "{text}"
        );
        Ok(())
    }

    #[test]
    fn binary_failure_names_interval_and_path() -> io::Result<()> {
        let text = mixed_binary_review()?;
        assert!(
            text.contains("red 1 → red 2 · tests/a.bin — test comparison unavailable"),
            "{text}"
        );
        Ok(())
    }

    #[test]
    fn binary_test_without_red_has_unknown_history() -> io::Result<()> {
        let (_dir, site) = setup()?;
        fs::create_dir(site.worktree.join("tests"))?;
        fs::write(site.worktree.join("tests/data.bin"), b"binary\0")?;
        let text = open(&site)?.attach_to("done", ReportStatus::Done);
        assert!(text.contains("Tests — no red run known"), "{text}");
        Ok(())
    }

    #[test]
    fn middle_edit_survives() -> io::Result<()> {
        let (_dir, site) = setup()?;
        let changes = open(&site)?;
        let path = site.worktree.join("tests.rs");
        fs::write(&path, "assert_eq!(limit, 10);\n")?;
        changes.snapshot_red()?;
        fs::write(&path, "assert!(limit >= 10);\n")?;
        changes.snapshot_red()?;
        let report = changes.attach_to("done", ReportStatus::Done);
        assert!(report.contains("red 1 → red 2"), "{report}");
        assert!(report.contains("-assert_eq!(limit, 10);"), "{report}");
        assert!(report.contains("+assert!(limit >= 10);"), "{report}");
        Ok(())
    }
}
