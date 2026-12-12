use crate::chat::bounded::stdout_within;
use ralph_core::chat_hold::HoldFilter;
use ralph_core::chat_hold_progress::{
    hold_state, lines, rebase_progress, redraw, HoldProgress, HoldState,
};
use ralph_core::chat_status::{parsed_workers, RunningWorker};
use ralph_core::stream::ModelName;
use ralph_core::worker::{
    activity_path, branch_name, decode_spawn_record, parse_display_model, spawn_record_path,
    worktree_for_branch, ActivityMark, HandoffFiles, HarnessId, OpencodeRecord, SessionRecord,
};
use ralph_server::config::AppConfig;
use ralph_server::snapshot::{base_with, ORIGIN_HEAD_ARGS};
use ralph_server::tool_path::tool_command;
use ralph_server::workers::running_workers;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

const GATHER_EVERY: Duration = Duration::from_secs(30);
const COMMAND_LIMIT: Duration = Duration::from_secs(3);

pub(super) struct HoldPanel {
    color: bool,
    started: Instant,
    gathered: Option<Receiver<Vec<HoldProgress>>>,
    _stop: Sender<()>,
    facts: Vec<HoldProgress>,
    shown: Vec<String>,
    bar: String,
    pub(super) painted: usize,
}

impl HoldPanel {
    pub(super) fn new(enabled: bool, filter: &HoldFilter, color: bool, store_dir: &Path) -> Self {
        let (stop, stopped) = mpsc::channel();
        let gathered = enabled.then(|| {
            let (sender, receiver) = mpsc::channel();
            let (store_dir, filter) = (store_dir.to_path_buf(), filter.clone());
            thread::spawn(move || gather_loop(&store_dir, &filter, &sender, &stopped));
            receiver
        });
        Self {
            color,
            started: Instant::now(),
            gathered,
            _stop: stop,
            facts: Vec::new(),
            shown: Vec::new(),
            bar: String::new(),
            painted: 0,
        }
    }

    pub(super) fn tick(&mut self) {
        if let Some(gathered) = &self.gathered {
            if let Some(latest) = gathered.try_iter().last() {
                self.facts = latest;
            }
        }
    }

    fn rendered(&self, width: usize) -> Vec<String> {
        lines(
            &self.facts,
            self.started.elapsed().as_secs(),
            width,
            self.color,
        )
    }

    pub(super) fn stale(&self, width: usize) -> bool {
        self.rendered(width) != self.shown
    }

    pub(super) fn paint(&mut self, bar: &str, width: usize, terminal: usize, out: &mut dyn Write) {
        let rendered = self.rendered(width);
        self.write(&rendered, bar, terminal, out);
        self.shown = rendered;
        self.bar = bar.to_string();
        self.painted = width;
    }

    pub(super) fn clear(&mut self, terminal: usize, out: &mut dyn Write) {
        if self.shown.is_empty() {
            return;
        }
        let bar = self.bar.clone();
        self.write(&[], &bar, terminal, out);
        self.shown.clear();
    }

    fn write(&self, rendered: &[String], bar: &str, terminal: usize, out: &mut dyn Write) {
        let frame = redraw(rendered, self.shown.len(), bar, self.painted, terminal);
        let _ = write!(out, "{frame}");
        let _ = out.flush();
    }
}

pub(super) fn git_out(dir: Option<&Path>, args: &[&str]) -> Option<String> {
    let mut command = tool_command("git");
    command.arg("--no-optional-locks");
    if let Some(dir) = dir {
        command.arg("-C").arg(dir);
    }
    stdout_within(command.args(args), COMMAND_LIMIT)
}

fn gather_loop(
    store_dir: &Path,
    filter: &HoldFilter,
    sender: &Sender<Vec<HoldProgress>>,
    stopped: &Receiver<()>,
) {
    let config = AppConfig::load().map_err(|e| e.to_string());
    loop {
        if sender.send(gather(store_dir, filter, &config)).is_err() {
            return;
        }
        if !matches!(
            stopped.recv_timeout(GATHER_EVERY),
            Err(RecvTimeoutError::Timeout)
        ) {
            return;
        }
    }
}

fn gather(
    store_dir: &Path,
    filter: &HoldFilter,
    config: &Result<AppConfig, String>,
) -> Vec<HoldProgress> {
    let running = parsed_workers(running_workers(store_dir));
    let HoldState::Holding(held) = hold_state(filter, &running) else {
        return Vec::new();
    };
    let porcelain = git_out(None, &["worktree", "list", "--porcelain"]);
    let base = base_with(config, git_out(None, &ORIGIN_HEAD_ARGS).as_deref());
    held.into_iter()
        .map(|worker| {
            let tree = porcelain
                .as_deref()
                .and_then(|listing| worktree_for_branch(listing, &branch_name(worker.id.as_str())));
            progress_of(store_dir, worker, tree.as_deref(), &base)
        })
        .collect()
}

fn progress_of(
    store_dir: &Path,
    worker: &RunningWorker,
    tree: Option<&Path>,
    base: &str,
) -> HoldProgress {
    HoldProgress {
        id: worker.id.clone(),
        harness: worker.kind,
        model: model_of(store_dir, worker),
        activity: std::fs::read_to_string(activity_path(store_dir, worker.id.as_str()))
            .ok()
            .and_then(|text| ActivityMark::parse(&text))
            .map(|mark| mark.state),
        rebase: tree.and_then(rebase_of),
        commits: tree.and_then(|tree| commits_since(tree, base)),
    }
}

fn model_of(store_dir: &Path, worker: &RunningWorker) -> Option<ModelName> {
    let id = worker.id.as_str();
    let files = match worker.kind {
        HarnessId::Agy => HandoffFiles::agy(store_dir, id),
        HarnessId::Cursor => HandoffFiles::cursor(store_dir, id),
        HarnessId::Codex => HandoffFiles::codex(store_dir, id),
        HarnessId::Claude => HandoffFiles::claude(store_dir, id),
        HarnessId::Opencode => HandoffFiles::opencode(store_dir, id),
    };
    let session = std::fs::read_to_string(files.session)
        .ok()
        .and_then(|text| {
            let model = match worker.kind {
                HarnessId::Opencode => OpencodeRecord::parse(&text).map(|record| record.model),
                _ => SessionRecord::parse(&text).and_then(|record| record.model),
            };
            model.as_deref().and_then(parse_display_model)
        });
    session.or_else(|| {
        let raw = std::fs::read_to_string(spawn_record_path(store_dir, id)).ok()?;
        let record = decode_spawn_record(&raw)?;
        (record.harness == Some(worker.kind))
            .then_some(record.model)
            .flatten()
    })
}

fn rebase_of(tree: &Path) -> Option<(u32, u32)> {
    let dir = PathBuf::from(git_out(
        Some(tree),
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "rebase-merge",
        ],
    )?);
    let msgnum = std::fs::read_to_string(dir.join("msgnum")).ok()?;
    let end = std::fs::read_to_string(dir.join("end")).ok()?;
    rebase_progress(&msgnum, &end)
}

fn commits_since(tree: &Path, base: &str) -> Option<u32> {
    git_out(
        Some(tree),
        &["rev-list", "--count", &format!("{base}..HEAD")],
    )?
    .parse()
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_prefers_valid_session_then_matching_spawn() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let id = ralph_core::worker::WorkerId::parse("A").unwrap();
        for (kind, files) in [
            (
                HarnessId::Agy,
                HandoffFiles::agy as fn(&Path, &str) -> HandoffFiles,
            ),
            (HarnessId::Cursor, HandoffFiles::cursor),
            (HarnessId::Codex, HandoffFiles::codex),
            (HarnessId::Claude, HandoffFiles::claude),
            (HarnessId::Opencode, HandoffFiles::opencode),
        ] {
            let worker = RunningWorker::headless(id.clone(), kind);
            let session = files(store, "A").session;
            let spawn = spawn_record_path(store, "A");
            std::fs::create_dir_all(session.parent().unwrap()).unwrap();
            std::fs::create_dir_all(spawn.parent().unwrap()).unwrap();
            std::fs::write(
                &spawn,
                format!(r#"{{"harness":"{}","model":"launch"}}"#, kind.as_str()),
            )
            .unwrap();
            assert_eq!(model_of(store, &worker).unwrap().as_str(), "launch");
            std::fs::write(
                &session,
                r#"{"session_id":"s","cwd":"/w","inbox":"/i","model":"session"}"#,
            )
            .unwrap();
            assert_eq!(model_of(store, &worker).unwrap().as_str(), "session");
            std::fs::write(
                &session,
                r#"{"session_id":"s","cwd":"/w","inbox":"/i","model":"bad\nname"}"#,
            )
            .unwrap();
            assert_eq!(model_of(store, &worker).unwrap().as_str(), "launch");
            std::fs::write(&spawn, r#"{"harness":"future","model":"launch"}"#).unwrap();
            assert_eq!(model_of(store, &worker), None);
        }
    }

    #[test]
    fn paint_then_clear_write_the_redraw_frames_at_the_given_terminal_width() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = HoldPanel::new(false, &HoldFilter::Any, false, dir.path());
        panel.facts = vec![HoldProgress {
            id: ralph_core::worker::WorkerId::parse("w1").unwrap(),
            harness: HarnessId::Codex,
            model: None,
            activity: None,
            rebase: None,
            commits: Some(2),
        }];
        let mut out = Vec::new();
        panel.paint("bar", 60, 80, &mut out);
        let shown = panel.shown.clone();
        assert!(!shown.is_empty());
        panel.clear(80, &mut out);
        let painted = redraw(&shown, 0, "bar", 0, 80);
        let cleared = redraw(&[], shown.len(), "bar", 60, 80);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{painted}{cleared}")
        );
    }
}
