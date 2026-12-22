use crate::chat_status::Listed;
use crate::chat_surf::{Place, Trail};
use crate::chat_thread::{open_check, ThreadId, ThreadMeta, ThreadRef};
use crate::chat_thread_cmd::OpenOpts;
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchRequest {
    Main,
    Thread(ThreadRef),
    Create(OpenOpts),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchTarget {
    Main,
    Thread(ThreadId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchArgv {
    pub store: PathBuf,
    pub earlier: Option<Place>,
    pub recent_history_tokens: Option<usize>,
    pub wrap_width: Option<usize>,
    pub skills: Vec<PathBuf>,
    pub permission_mode: Option<String>,
    pub worktree_dir: Option<String>,
    pub no_inbox_sound: bool,
    pub no_inbox_notification: bool,
    pub skip_summary: bool,
}

impl SwitchArgv {
    pub fn leaving(&self, from: Option<&ThreadId>, to: &SwitchTarget) -> SwitchArgv {
        let next = match to {
            SwitchTarget::Main => Place::Main,
            SwitchTarget::Thread(id) => Place::Thread(ThreadRef::of(id)),
        };
        let trail = Trail::new(from.map(ThreadRef::of), self.earlier.clone()).moved(next);
        SwitchArgv {
            earlier: trail.earlier().cloned(),
            ..self.clone()
        }
    }

    pub fn closing(&self, from: Option<&ThreadId>) -> SwitchArgv {
        let trail = Trail::new(from.map(ThreadRef::of), self.earlier.clone()).dropped_to_main();
        SwitchArgv {
            earlier: trail.earlier().cloned(),
            ..self.clone()
        }
    }
}

pub fn switch_decision(
    current: Option<&ThreadId>,
    target: &SwitchTarget,
    meta: Option<&ThreadMeta>,
) -> Result<(), String> {
    match (current, target) {
        (None, SwitchTarget::Main) => Err("already in main.".to_string()),
        (Some(now), SwitchTarget::Thread(next)) if now == next => {
            Err(format!("already in thread {now}."))
        }
        (_, SwitchTarget::Thread(next)) => meta.map_or(Ok(()), |meta| open_check(next, meta)),
        (Some(_), SwitchTarget::Main) => Ok(()),
    }
}

pub fn switch_blockers(workers: &[Listed], watches: &[String]) -> Result<(), String> {
    let running: Vec<&str> = workers
        .iter()
        .filter(|entry| entry.is_live())
        .map(Listed::id)
        .collect();
    if !running.is_empty() {
        return Err(format!(
            "workers are running ({}); close them before you switch.",
            running.join(", ")
        ));
    }
    if !watches.is_empty() {
        return Err(format!(
            "watches are running ({}); stop them before you switch.",
            watches.join(", ")
        ));
    }
    Ok(())
}

pub fn switch_argv(opts: &SwitchArgv, target: &SwitchTarget) -> Vec<OsString> {
    let mut argv: Vec<OsString> = vec!["chat".into(), "--store".into(), opts.store.clone().into()];
    if let SwitchTarget::Thread(name) = target {
        argv.extend(["--thread".into(), name.to_string().into()]);
    }
    if let Some(earlier) = &opts.earlier {
        argv.extend(["--earlier".into(), earlier.to_string().into()]);
    }
    if let Some(tokens) = opts.recent_history_tokens {
        argv.extend(["--recent-history-tokens".into(), tokens.to_string().into()]);
    }
    if let Some(width) = opts.wrap_width {
        argv.extend(["--wrap-width".into(), width.to_string().into()]);
    }
    for skill in &opts.skills {
        argv.extend(["--skill".into(), skill.clone().into()]);
    }
    if let Some(mode) = &opts.permission_mode {
        argv.extend(["--permission-mode".into(), mode.into()]);
    }
    if let Some(dir) = &opts.worktree_dir {
        argv.extend(["--worktree-dir".into(), dir.into()]);
    }
    let flags = [
        (opts.no_inbox_sound, "--no-inbox-sound"),
        (opts.no_inbox_notification, "--no-inbox-notification"),
        (opts.skip_summary, "--skip-summary"),
    ];
    argv.extend(
        flags
            .into_iter()
            .filter(|(on, _)| *on)
            .map(|(_, flag)| flag.into()),
    );
    argv
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_status::RunningWorker;
    use crate::chat_surf::Place;
    use crate::chat_thread::{Merged, Parked, ThreadId, ThreadMeta};
    use crate::worker::{ChildState, HarnessId, WorkerId};
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn name(s: &str) -> ThreadId {
        ThreadId::parse(s).unwrap()
    }

    fn meta() -> ThreadMeta {
        ThreadMeta {
            name: None,
            base: 3,
            created: "now".to_string(),
            merged: None,
            parked: None,
            auto: None,
            model: None,
            closed: false,
            refused: None,
        }
    }

    fn argv_opts() -> SwitchArgv {
        SwitchArgv {
            store: PathBuf::from("/main/store"),
            earlier: None,
            recent_history_tokens: None,
            wrap_width: None,
            skills: Vec::new(),
            permission_mode: None,
            worktree_dir: None,
            no_inbox_sound: false,
            no_inbox_notification: false,
            skip_summary: false,
        }
    }

    fn strings(argv: Vec<OsString>) -> Vec<String> {
        argv.into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn same_target_is_refused() {
        assert_eq!(
            switch_decision(None, &SwitchTarget::Main, None),
            Err("already in main.".to_string())
        );
        let side = name("side");
        assert_eq!(
            switch_decision(
                Some(&side),
                &SwitchTarget::Thread(side.clone()),
                Some(&meta())
            ),
            Err("already in thread side.".to_string())
        );
    }

    #[test]
    fn other_targets_are_allowed() {
        let side = name("side");
        assert_eq!(
            switch_decision(Some(&side), &SwitchTarget::Main, None),
            Ok(())
        );
        assert_eq!(
            switch_decision(None, &SwitchTarget::Thread(side.clone()), Some(&meta())),
            Ok(())
        );
        assert_eq!(
            switch_decision(Some(&name("a")), &SwitchTarget::Thread(side), Some(&meta())),
            Ok(())
        );
    }

    #[test]
    fn an_unknown_thread_is_allowed() {
        assert_eq!(
            switch_decision(None, &SwitchTarget::Thread(name("new")), None),
            Ok(())
        );
    }

    #[test]
    fn merged_and_parked_threads_are_refused() {
        let side = name("side");
        let merged = ThreadMeta {
            name: None,
            merged: Some(Merged {
                at: "t".to_string(),
                digest: "d".to_string(),
                landed: None,
            }),
            ..meta()
        };
        let parked = ThreadMeta {
            name: None,
            parked: Some(Parked {
                at: "t".to_string(),
            }),
            ..meta()
        };
        let target = SwitchTarget::Thread(side.clone());
        assert_eq!(
            switch_decision(None, &target, Some(&merged)),
            crate::chat_thread::open_check(&side, &merged)
        );
        assert!(switch_decision(None, &target, Some(&merged))
            .unwrap_err()
            .contains("merged"));
        assert!(switch_decision(None, &target, Some(&parked))
            .unwrap_err()
            .contains("parked"));
    }

    #[test]
    fn nothing_running_allows_the_switch() {
        assert_eq!(switch_blockers(&[], &[]), Ok(()));
    }

    #[test]
    fn workers_and_watches_are_named() {
        let workers = [
            RunningWorker {
                child: ChildState::Exited,
                ..RunningWorker::headless(WorkerId::parse("gone").unwrap(), HarnessId::Claude)
            },
            RunningWorker::headless(WorkerId::parse("w1").unwrap(), HarnessId::Claude),
            RunningWorker::headless(WorkerId::parse("w2").unwrap(), HarnessId::Claude),
        ]
        .map(Listed::Worker);
        let watches = vec!["k1".to_string()];
        assert_eq!(
            switch_blockers(&workers, &watches),
            Err("workers are running (w1, w2); close them before you switch.".to_string())
        );
        assert_eq!(
            switch_blockers(&[], &watches),
            Err("watches are running (k1); stop them before you switch.".to_string())
        );
    }

    #[test]
    fn main_argv_has_only_the_store() {
        assert_eq!(
            strings(switch_argv(&argv_opts(), &SwitchTarget::Main)),
            ["chat", "--store", "/main/store"]
        );
    }

    #[test]
    fn thread_argv_adds_the_thread_after_the_store() {
        assert_eq!(
            strings(switch_argv(
                &argv_opts(),
                &SwitchTarget::Thread(name("side"))
            )),
            ["chat", "--store", "/main/store", "--thread", "side"]
        );
    }

    #[test]
    fn every_option_is_forwarded() {
        let opts = SwitchArgv {
            recent_history_tokens: Some(500),
            wrap_width: Some(80),
            skills: vec![PathBuf::from("/s1"), PathBuf::from("/s2")],
            permission_mode: Some("plan".to_string()),
            worktree_dir: Some("/wt".to_string()),
            no_inbox_sound: true,
            no_inbox_notification: true,
            skip_summary: true,
            ..argv_opts()
        };
        assert_eq!(
            strings(switch_argv(&opts, &SwitchTarget::Main)),
            [
                "chat",
                "--store",
                "/main/store",
                "--recent-history-tokens",
                "500",
                "--wrap-width",
                "80",
                "--skill",
                "/s1",
                "--skill",
                "/s2",
                "--permission-mode",
                "plan",
                "--worktree-dir",
                "/wt",
                "--no-inbox-sound",
                "--no-inbox-notification",
                "--skip-summary",
            ]
        );
    }

    #[test]
    fn a_switch_carries_the_place_it_leaves() {
        let from_main = argv_opts().leaving(None, &SwitchTarget::Thread(name("a")));
        assert_eq!(from_main.earlier, Some(Place::Main));
        assert_eq!(
            strings(switch_argv(&from_main, &SwitchTarget::Thread(name("a")))),
            [
                "chat",
                "--store",
                "/main/store",
                "--thread",
                "a",
                "--earlier",
                "main",
            ]
        );
        let from_a = from_main.leaving(Some(&name("a")), &SwitchTarget::Thread(name("b")));
        assert_eq!(
            from_a.earlier,
            Some(Place::Thread(ThreadRef::of(&name("a"))))
        );
        assert_eq!(
            strings(switch_argv(&from_a, &SwitchTarget::Thread(name("b")))),
            [
                "chat",
                "--store",
                "/main/store",
                "--thread",
                "b",
                "--earlier",
                "a",
            ]
        );
    }

    #[test]
    fn a_close_carries_no_closed_thread() {
        let at_b = SwitchArgv {
            earlier: Some(Place::Thread(ThreadRef::of(&name("a")))),
            ..argv_opts()
        };
        let closed_b = at_b.closing(Some(&name("b")));
        assert_eq!(
            closed_b.earlier,
            Some(Place::Thread(ThreadRef::of(&name("a"))))
        );
        assert_eq!(
            strings(switch_argv(&closed_b, &SwitchTarget::Main)),
            ["chat", "--store", "/main/store", "--earlier", "a"]
        );

        let at_a = SwitchArgv {
            earlier: Some(Place::Main),
            ..argv_opts()
        };
        let closed_a = at_a.closing(Some(&name("a")));
        assert_eq!(closed_a.earlier, None);
        assert_eq!(
            strings(switch_argv(&closed_a, &SwitchTarget::Main)),
            ["chat", "--store", "/main/store"]
        );
    }

    #[test]
    fn no_earlier_place_adds_no_argument() {
        let opts = SwitchArgv {
            earlier: None,
            ..argv_opts()
        };
        let argv = strings(switch_argv(&opts, &SwitchTarget::Thread(name("a"))));
        assert!(!argv.iter().any(|arg| arg == "--earlier"));
        assert_eq!(argv, ["chat", "--store", "/main/store", "--thread", "a"]);
    }
}
