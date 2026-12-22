use crate::chat::bounded::stdout_within;
use crate::chat::prompt::HoldSize;
use crate::frame::display_width;
use ralph_core::chat_hold::HoldFilter;
use ralph_core::chat_hold_progress::{
    hold_state, lines, rebase_progress, redraw, HeldStatus, HoldProgress, HoldState, Layout,
};
use ralph_core::chat_status::{parsed_workers, RunningWorker};
use ralph_core::stream::ModelName;
use ralph_core::worker::{
    activity_path, branch_name, decode_spawn_record, decode_status, parse_display_model,
    spawn_record_path, status_path, working_path, worktree_for_branch, ActivityMark, HandoffFiles,
    HarnessId, OpencodeRecord, SessionRecord,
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
    gathered: Option<Collector>,
    facts: Vec<HoldProgress>,
    shown: Vec<String>,
    bar: String,
    painted: Option<HoldSize>,
    widths: Vec<usize>,
    bar_width: usize,
}

impl HoldPanel {
    pub(super) fn new(enabled: bool, filter: &HoldFilter, color: bool, store_dir: &Path) -> Self {
        let mut panel = Self::remote(color);
        panel.gathered = enabled.then(|| Collector::new(store_dir, filter));
        panel
    }

    pub(super) fn remote(color: bool) -> Self {
        Self {
            color,
            started: Instant::now(),
            gathered: None,
            facts: Vec::new(),
            shown: Vec::new(),
            bar: String::new(),
            painted: None,
            widths: Vec::new(),
            bar_width: 0,
        }
    }

    pub(super) fn tick(&mut self) {
        if let Some(gathered) = &self.gathered {
            if let Some(latest) = gathered.latest() {
                self.facts = latest;
            }
        }
    }

    pub(super) fn set_facts(&mut self, facts: Vec<HoldProgress>) {
        self.facts = facts;
    }

    pub(super) fn has_facts(&self) -> bool {
        !self.facts.is_empty()
    }

    fn rendered(&self, size: HoldSize) -> Vec<String> {
        lines(
            &self.facts,
            self.started.elapsed().as_secs(),
            Layout {
                width: size.width,
                slots: size.dimensions.slots(),
                color: self.color,
                now: chrono::Utc::now(),
            },
        )
    }

    pub(super) fn stale(&self, size: HoldSize) -> bool {
        self.painted != Some(size) || self.rendered(size) != self.shown
    }

    pub(super) fn paint(&mut self, bar: &str, size: HoldSize, out: &mut dyn Write) {
        let rendered = self.rendered(size);
        self.write(&rendered, bar, size, out);
        self.widths = rendered.iter().map(|line| display_width(line)).collect();
        self.bar_width = display_width(bar.trim_end_matches('\n'));
        self.shown = rendered;
        self.bar = bar.to_string();
        self.painted = Some(size);
    }

    pub(super) fn clear(&mut self, size: HoldSize, out: &mut dyn Write) {
        if self.shown.is_empty() {
            return;
        }
        self.write(&[], &self.bar, size, out);
        self.shown.clear();
        self.widths.clear();
        self.painted = Some(size);
    }

    fn write(&self, rendered: &[String], bar: &str, size: HoldSize, out: &mut dyn Write) {
        let frame = redraw(rendered, &self.widths, bar, self.bar_width, size.dimensions);
        let _ = write!(out, "{frame}");
        let _ = out.flush();
    }
}

pub(crate) struct Collector {
    gathered: Receiver<Vec<HoldProgress>>,
    _stop: Sender<()>,
}

impl Collector {
    pub(crate) fn new(store_dir: &Path, filter: &HoldFilter) -> Self {
        let (stop, stopped) = mpsc::channel();
        let (sender, gathered) = mpsc::channel();
        let (store_dir, filter) = (store_dir.to_path_buf(), filter.clone());
        thread::spawn(move || gather_loop(&store_dir, &filter, &sender, &stopped));
        Self {
            gathered,
            _stop: stop,
        }
    }

    pub(crate) fn latest(&self) -> Option<Vec<HoldProgress>> {
        self.gathered.try_iter().last()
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
    let porcelain =
        std::cell::LazyCell::new(|| git_out(None, &["worktree", "list", "--porcelain"]));
    let base =
        std::cell::LazyCell::new(|| base_with(config, git_out(None, &ORIGIN_HEAD_ARGS).as_deref()));
    held.into_iter()
        .map(|worker| {
            if !super::workers::git_worker(store_dir, worker.id.as_str()) {
                return progress_of(store_dir, worker, None);
            }
            let tree = porcelain
                .as_deref()
                .and_then(|listing| worktree_for_branch(listing, &branch_name(worker.id.as_str())));
            progress_of(
                store_dir,
                worker,
                tree.as_deref().map(|tree| (tree, base.as_str())),
            )
        })
        .collect()
}

fn progress_of(
    store_dir: &Path,
    worker: &RunningWorker,
    checkout: Option<(&Path, &str)>,
) -> HoldProgress {
    HoldProgress {
        id: worker.id.clone(),
        harness: worker.kind,
        model: model_of(store_dir, worker),
        activity: std::fs::read_to_string(activity_path(store_dir, worker.id.as_str()))
            .ok()
            .and_then(|text| ActivityMark::parse(&text))
            .map(|mark| mark.with_working(working_path(store_dir, worker.id.as_str()).exists()))
            .map(|mark| mark.state),
        rebase: checkout.and_then(|(tree, _)| rebase_of(tree)),
        commits: checkout.and_then(|(tree, base)| commits_since(tree, base)),
        status: std::fs::read_to_string(status_path(store_dir, worker.id.as_str()))
            .ok()
            .and_then(|text| decode_status(&text))
            .map(HeldStatus::from),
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
    fn inline_hold_bytes_stay_exact() {
        let dir = tempfile::tempdir().unwrap();
        let size = HoldSize {
            width: 4,
            dimensions: ralph_core::chat_hold_progress::Dimensions {
                columns: 4,
                height: std::num::NonZeroU16::new(4),
            },
        };
        let fact = HoldProgress {
            id: ralph_core::worker::WorkerId::parse("W1").unwrap(),
            harness: HarnessId::Codex,
            model: None,
            activity: None,
            rebase: None,
            commits: None,
            status: None,
        };
        for color in [false, true] {
            for local in [false, true] {
                let mut panel = if local {
                    HoldPanel::new(false, &HoldFilter::Any, color, dir.path())
                } else {
                    HoldPanel::remote(color)
                };
                let bar = if local { "bar" } else { "" };
                let line = if color { "\x1b[2mW1\x1b[0m" } else { "W1" };
                let mut output = Vec::new();
                panel.set_facts(vec![fact.clone()]);
                panel.paint(bar, size, &mut output);
                panel.clear(size, &mut output);
                panel.paint(bar, size, &mut output);
                panel.clear(size, &mut output);
                assert_eq!(
                    String::from_utf8(output).unwrap(),
                    format!("\r\x1b[J{line}\n{bar}\x1b[1A\r\x1b[J{bar}\r\x1b[J{line}\n{bar}\x1b[1A\r\x1b[J{bar}")
                );
            }
        }
    }

    #[test]
    fn remote_snapshots_resize_clear_and_repaint_after_push() {
        let mut panel = HoldPanel::remote(false);
        let fact = HoldProgress {
            id: ralph_core::worker::WorkerId::parse("W1").unwrap(),
            harness: HarnessId::Codex,
            model: parse_display_model("gpt-6"),
            activity: None,
            rebase: None,
            commits: None,
            status: None,
        };
        let size = |height| HoldSize {
            width: 80,
            dimensions: ralph_core::chat_hold_progress::Dimensions {
                columns: 80,
                height: std::num::NonZeroU16::new(height),
            },
        };
        let mut output = Vec::new();
        panel.set_facts(vec![fact; 5]);
        panel.paint("", size(6), &mut output);
        assert_eq!(panel.shown.len(), 5);
        assert!(panel.stale(size(5)));
        panel.paint("", size(5), &mut output);
        assert_eq!(panel.shown.last().unwrap(), "+2 more");
        panel.clear(size(5), &mut output);
        assert!(panel.stale(size(5)));
        panel.paint("", size(5), &mut output);
        panel.set_facts(Vec::new());
        panel.clear(size(5), &mut output);
        assert!(!panel.has_facts());
        assert!(panel.shown.is_empty());
    }

    #[test]
    fn a_held_idle_worker_with_a_working_marker_is_background() {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in [
            (activity_path(dir.path(), "A"), "7 idle"),
            (ralph_core::worker::working_path(dir.path(), "A"), ""),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let id = ralph_core::worker::WorkerId::parse("A").unwrap();
        let worker = RunningWorker::headless(id, HarnessId::Claude);
        assert_eq!(
            progress_of(dir.path(), &worker, None).activity,
            Some(ralph_core::worker::ActivityState::Background)
        );
    }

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
    fn resize_and_clear_use_saved_display_widths() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = HoldPanel::new(false, &HoldFilter::Any, true, dir.path());
        panel.facts = vec![HoldProgress {
            id: ralph_core::worker::WorkerId::parse("w1").unwrap(),
            harness: HarnessId::Codex,
            model: None,
            activity: None,
            rebase: None,
            commits: Some(2),
            status: None,
        }];
        let size = |columns, height| HoldSize {
            width: columns,
            dimensions: ralph_core::chat_hold_progress::Dimensions {
                columns,
                height: std::num::NonZeroU16::new(height),
            },
        };
        let mut out = Vec::new();
        panel.paint("bar", size(60, 5), &mut out);
        assert_eq!(panel.widths, vec![display_width(&panel.shown[0])]);
        assert!(panel.stale(size(60, 4)));
        panel.paint("bar", size(10, 3), &mut out);
        panel.clear(size(10, 3), &mut out);
        assert!(panel.shown.is_empty());
        assert!(panel.widths.is_empty());
        assert!(String::from_utf8(out)
            .unwrap()
            .ends_with("\x1b[1A\r\x1b[Jbar"));
    }
}
