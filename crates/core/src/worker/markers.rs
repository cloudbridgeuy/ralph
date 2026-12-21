use super::{
    Scope, ACTIVITY_DIR, BLOCKED_DIR, GONE_DIR, READY_DIR, REPORTED_DIR, SENT_DIR, UNREPORTED_DIR,
    WAITING_DIR,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const TOOL_DIR: &str = "tool";
const WORKING_DIR: &str = "working";

pub fn ready_path(store: &Path, id: &str) -> PathBuf {
    store.join(READY_DIR).join(id)
}

pub fn reported_path(store: &Path, id: &str) -> PathBuf {
    store.join(REPORTED_DIR).join(id)
}

pub fn blocked_path(store: &Path, id: &str) -> PathBuf {
    store.join(BLOCKED_DIR).join(id)
}

pub fn waiting_path(store: &Path, id: &str) -> PathBuf {
    store.join(WAITING_DIR).join(id)
}

pub fn unreported_path(store: &Path, id: &str) -> PathBuf {
    store.join(UNREPORTED_DIR).join(id)
}

pub fn sent_path(store: &Path, id: &str) -> PathBuf {
    store.join(SENT_DIR).join(id)
}

pub fn activity_path(store: &Path, id: &str) -> PathBuf {
    store.join(ACTIVITY_DIR).join(id)
}

pub fn gone_path(store: &Path, id: &str) -> PathBuf {
    store.join(GONE_DIR).join(id)
}

pub fn tool_path(store: &Path, id: &str) -> PathBuf {
    store.join(TOOL_DIR).join(id)
}

pub fn working_path(store: &Path, id: &str) -> PathBuf {
    store.join(WORKING_DIR).join(id)
}

const SERVER_GONE_PREFIX: &str = "scope server ";
const POSTED_PREFIX: &str = "notice posted\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    Pending,
    Posted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitMark {
    pub scope: Scope,
    pub reason: String,
    pub notice: Notice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkWrite {
    Keep,
    Write(ExitMark),
}

pub fn posted_step(current: Option<&ExitMark>, alerted: &ExitMark) -> MarkWrite {
    match current {
        Some(current) if current == alerted => MarkWrite::Write(ExitMark {
            notice: Notice::Posted,
            ..alerted.clone()
        }),
        _ => MarkWrite::Keep,
    }
}

impl ExitMark {
    pub fn unmarked() -> Self {
        Self {
            scope: Scope::Worker,
            reason: "process exited without an exit mark".to_string(),
            notice: Notice::Pending,
        }
    }

    pub fn render(&self) -> String {
        let body = match &self.scope {
            Scope::Worker => self.reason.clone(),
            Scope::Server(name) => format!("{SERVER_GONE_PREFIX}{name}\n{}", self.reason),
        };
        match self.notice {
            Notice::Pending => body,
            Notice::Posted => format!("{POSTED_PREFIX}{body}"),
        }
    }

    pub fn parse(text: &str) -> Self {
        let (notice, text) = match text.strip_prefix(POSTED_PREFIX) {
            Some(body) => (Notice::Posted, body),
            None => (Notice::Pending, text),
        };
        let server = text
            .split_once('\n')
            .and_then(|(head, reason)| Some((head.strip_prefix(SERVER_GONE_PREFIX)?, reason)));
        let (scope, reason) = match server {
            Some((name, reason)) => (Scope::Server(name.to_string()), reason),
            None => (Scope::Worker, text),
        };
        Self {
            scope,
            reason: reason.trim().to_string(),
            notice,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityState {
    Running,
    Background,
    Idle,
    Failed,
}

impl ActivityState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Background => "background",
            Self::Idle => "idle",
            Self::Failed => "failed",
        }
    }

    pub fn parse(label: &str) -> Option<Self> {
        match label {
            "running" => Some(Self::Running),
            "background" => Some(Self::Background),
            "idle" => Some(Self::Idle),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    pub fn busy(self) -> bool {
        matches!(self, Self::Running | Self::Background)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityMark {
    pub at: u64,
    pub state: ActivityState,
}

impl ActivityMark {
    pub fn render(&self) -> String {
        format!("{} {}", self.at, self.state.label())
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (at, flag) = text.trim().split_once(' ')?;
        Some(Self {
            at: at.parse().ok()?,
            state: ActivityState::parse(flag)?,
        })
    }

    pub fn busy(&self) -> bool {
        self.state.busy()
    }

    pub fn with_working(self, working: bool) -> Self {
        match self.state {
            ActivityState::Idle if working => Self {
                state: ActivityState::Background,
                ..self
            },
            _ => self,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerMarkers {
    pub ready: PathBuf,
    pub reported: PathBuf,
    pub blocked: PathBuf,
    pub waiting: PathBuf,
    pub unreported: PathBuf,
    pub sent: PathBuf,
    pub activity: PathBuf,
    pub gone: PathBuf,
    pub tool: PathBuf,
    pub working: PathBuf,
}

impl WorkerMarkers {
    pub fn new(store: &Path, id: &str) -> Self {
        Self {
            ready: ready_path(store, id),
            reported: reported_path(store, id),
            blocked: blocked_path(store, id),
            waiting: waiting_path(store, id),
            unreported: unreported_path(store, id),
            sent: sent_path(store, id),
            activity: activity_path(store, id),
            gone: gone_path(store, id),
            tool: tool_path(store, id),
            working: working_path(store, id),
        }
    }
}

pub fn marker_paths(store: &Path, id: &str) -> [PathBuf; 10] {
    let WorkerMarkers {
        ready,
        reported,
        blocked,
        waiting,
        unreported,
        sent,
        activity,
        gone,
        tool,
        working,
    } = WorkerMarkers::new(store, id);
    [
        ready, reported, blocked, waiting, unreported, sent, activity, gone, tool, working,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_path_is_per_worker_in_the_store() {
        assert_eq!(
            ready_path(Path::new("/s"), "A"),
            PathBuf::from("/s/ready/A")
        );
    }

    #[test]
    fn reported_path_is_per_worker_in_the_store() {
        assert_eq!(
            reported_path(Path::new("/s"), "A"),
            PathBuf::from("/s/reported/A")
        );
    }

    #[test]
    fn sent_path_is_per_worker_in_the_store() {
        assert_eq!(sent_path(Path::new("/s"), "A"), PathBuf::from("/s/sent/A"));
    }

    #[test]
    fn marker_paths_cover_every_marker_dir_for_the_worker() {
        assert_eq!(
            marker_paths(Path::new("/s"), "A").as_slice(),
            [
                PathBuf::from("/s/ready/A"),
                PathBuf::from("/s/reported/A"),
                PathBuf::from("/s/blocked/A"),
                PathBuf::from("/s/waiting/A"),
                PathBuf::from("/s/unreported/A"),
                PathBuf::from("/s/sent/A"),
                PathBuf::from("/s/activity/A"),
                PathBuf::from("/s/gone/A"),
                PathBuf::from("/s/tool/A"),
                PathBuf::from("/s/working/A"),
            ]
        );
    }

    #[test]
    fn closing_a_worker_removes_its_working_marker() {
        let store = Path::new("/s");
        assert!(crate::worker::close_clear_paths(store, "A").contains(&working_path(store, "A")));
    }

    #[test]
    fn idle_with_a_working_marker_is_background() {
        let idle = ActivityMark {
            at: 7,
            state: ActivityState::Idle,
        };
        let background = ActivityMark {
            at: 7,
            state: ActivityState::Background,
        };
        assert_eq!(idle.with_working(true), background);
        assert_eq!(idle.with_working(false), idle);
    }

    #[test]
    fn running_and_failed_marks_ignore_the_working_marker() {
        for state in [ActivityState::Running, ActivityState::Failed] {
            let mark = ActivityMark { at: 7, state };
            assert_eq!(mark.with_working(true), mark);
            assert_eq!(mark.with_working(false), mark);
        }
    }

    fn mark(scope: Scope, reason: &str) -> ExitMark {
        ExitMark {
            scope,
            reason: reason.to_string(),
            notice: Notice::Pending,
        }
    }

    #[test]
    fn gone_marker_round_trips_both_scopes() {
        let server = mark(Scope::Server("pid 7".into()), "exited");
        assert_eq!(server.render(), "scope server pid 7\nexited");
        assert_eq!(ExitMark::parse(&server.render()), server);
        let worker = mark(Scope::Worker, "boom");
        assert_eq!(worker.render(), "boom");
        assert_eq!(ExitMark::parse(&worker.render()), worker);
        assert_eq!(ExitMark::parse("server x\nboom\n").scope, Scope::Worker);
        for sent in [server, worker] {
            let sent = ExitMark {
                notice: Notice::Posted,
                ..sent
            };
            assert_eq!(ExitMark::parse(&sent.render()), sent);
        }
    }

    #[test]
    fn a_newer_exit_mark_is_not_marked_posted() {
        let alerted = mark(Scope::Worker, "old exit");
        let posted = ExitMark {
            notice: Notice::Posted,
            ..alerted.clone()
        };
        assert_eq!(
            posted_step(Some(&mark(Scope::Worker, "new exit")), &alerted),
            MarkWrite::Keep
        );
        assert_eq!(posted_step(None, &alerted), MarkWrite::Keep);
        assert_eq!(
            posted_step(Some(&alerted), &alerted),
            MarkWrite::Write(posted)
        );
    }

    #[test]
    fn only_a_worker_scope_ends_the_worker() {
        assert!(Scope::Worker.ends_worker());
        assert!(!Scope::Server("pid 7".into()).ends_worker());
    }

    #[test]
    fn activity_mark_round_trips_and_rejects_garbage() {
        for state in [
            ActivityState::Running,
            ActivityState::Background,
            ActivityState::Idle,
            ActivityState::Failed,
        ] {
            let mark = ActivityMark { at: 42, state };
            assert_eq!(ActivityMark::parse(&mark.render()), Some(mark));
        }
        assert_eq!(ActivityMark::parse("42 paused"), None);
        assert_eq!(ActivityMark::parse("x running"), None);
        assert_eq!(ActivityMark::parse(""), None);
    }

    #[test]
    fn activity_mark_parses_background_and_failed() {
        assert_eq!(
            ActivityMark::parse("123 background").map(|mark| mark.state),
            Some(ActivityState::Background)
        );
        assert_eq!(
            ActivityMark::parse("123 failed").map(|mark| mark.state),
            Some(ActivityState::Failed)
        );
    }

    #[test]
    fn busy_is_running_or_background_only() {
        assert!(ActivityState::Running.busy());
        assert!(ActivityState::Background.busy());
        assert!(!ActivityState::Idle.busy());
        assert!(!ActivityState::Failed.busy());
    }
}
