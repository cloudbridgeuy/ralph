use crate::cursor_owner::{write_file, write_interrupt_result};
use crate::transport::stdio::stop_groups;
use crate::watches::locked;
use crate::workers::resume_error::ResumeError;
use ralph_core::worker::{
    lost_marker_name, HandoffFiles, InterruptEntry, InterruptOutcome, WorkerId,
};
use std::collections::HashMap;
use std::fs;
use std::process::Child;
use std::sync::Mutex;
use std::time::Duration;

pub(crate) trait Escalate {
    fn take_interrupts(&self) -> (Vec<InterruptEntry>, Vec<String>);
    fn kill(&mut self, kill_grace: Duration);
    fn accept(&mut self, text: String);
    fn gone(&mut self, why: &ResumeError);
}

pub(crate) struct Target<'a> {
    pub(crate) id: &'a WorkerId,
    pub(crate) files: &'a HandoffFiles,
}

pub(crate) fn escalate<W: Escalate>(
    workers: &Mutex<HashMap<WorkerId, W>>,
    target: Target,
    kill_grace: Duration,
    resume_one: impl FnOnce(&WorkerId) -> Result<W, ResumeError>,
) {
    let Some(mut worker) = locked(workers).remove(target.id) else {
        return;
    };
    let (entries, texts) = worker.take_interrupts();
    worker.kill(kill_grace);
    for entry in &entries {
        write_interrupt_result(
            &target.files.interrupt_result,
            entry,
            InterruptOutcome::Killed,
        );
    }
    fs::remove_file(&target.files.owner).ok();
    match resume_one(target.id) {
        Ok(mut resumed) => {
            for text in texts {
                resumed.accept(text);
            }
            locked(workers).insert(target.id.clone(), resumed);
        }
        Err(error) => {
            worker.gone(&error);
            if let Some(entry) = entries.first() {
                let marker = target.files.interrupt.join(lost_marker_name(entry));
                write_file(&marker, &texts.join("\n\n")).ok();
            }
        }
    }
}

pub(crate) fn stop_within(child: &mut Child, grace: Duration) {
    let group = child.id();
    stop_groups(&[group], grace, || matches!(child.try_wait(), Ok(None)));
    child.wait().ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::stdio::spawn_piped;
    use ralph_core::worker::ChildSession;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::Arc;
    use std::time::Instant;
    use tempfile::TempDir;

    type Log = Arc<Mutex<Vec<String>>>;

    struct Fake {
        name: &'static str,
        log: Log,
        entries: Vec<InterruptEntry>,
        texts: Vec<String>,
        probe: PathBuf,
    }

    impl Fake {
        fn new(name: &'static str, log: &Log, probe: &Path) -> Self {
            Self {
                name,
                log: Arc::clone(log),
                entries: Vec::new(),
                texts: Vec::new(),
                probe: probe.to_path_buf(),
            }
        }
    }

    impl Escalate for Fake {
        fn take_interrupts(&self) -> (Vec<InterruptEntry>, Vec<String>) {
            (self.entries.clone(), self.texts.clone())
        }

        fn kill(&mut self, _: Duration) {
            locked(&self.log).push(format!("kill {}", self.name));
        }

        fn accept(&mut self, text: String) {
            locked(&self.log).push(format!("accept {} {text}", self.name));
        }

        fn gone(&mut self, why: &ResumeError) {
            let killed = fs::read_to_string(&self.probe).unwrap_or_default();
            locked(&self.log).push(format!("gone {} {why} after {killed}", self.name));
        }
    }

    struct Setup {
        _dir: TempDir,
        files: HandoffFiles,
        log: Log,
        workers: Mutex<HashMap<WorkerId, Fake>>,
        a: WorkerId,
        b: WorkerId,
    }

    fn setup() -> Setup {
        let dir = TempDir::new().unwrap();
        let files = HandoffFiles::claude(dir.path(), "a");
        for path in [&files.interrupt, &files.interrupt_result, &files.prompt] {
            fs::create_dir_all(path).unwrap();
        }
        for path in [&files.session, &files.owner] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        let log = Log::default();
        let probe = files.interrupt_result.join("e1");
        let mut first = Fake::new("a", &log, &probe);
        first.entries = vec!["e1".into()];
        first.texts = vec!["stop".into(), "queued".into()];
        let (a, b) = (WorkerId::parse("a").unwrap(), WorkerId::parse("b").unwrap());
        let workers = Mutex::new(HashMap::from([
            (a.clone(), first),
            (b.clone(), Fake::new("b", &log, &probe)),
        ]));
        Setup {
            _dir: dir,
            files,
            log,
            workers,
            a,
            b,
        }
    }

    fn run(setup: &Setup, resume: impl FnOnce(&WorkerId) -> Result<Fake, ResumeError>) {
        let target = Target {
            id: &setup.a,
            files: &setup.files,
        };
        escalate(&setup.workers, target, Duration::ZERO, resume);
    }

    #[test]
    fn killed_worker_resumes_with_text_first_sibling_untouched_no_gone() {
        let setup = setup();
        let probe = setup.files.interrupt_result.join("e1");
        run(&setup, |_| Ok(Fake::new("a2", &setup.log, &probe)));
        assert_eq!(fs::read_to_string(&probe).unwrap(), "killed");
        assert_eq!(
            *locked(&setup.log),
            ["kill a", "accept a2 stop", "accept a2 queued"]
        );
        let workers = locked(&setup.workers);
        assert_eq!(workers[&setup.a].name, "a2");
        assert_eq!(workers[&setup.b].name, "b");
    }

    #[test]
    fn failed_resume_reports_killed_then_one_gone_naming_the_error() {
        let setup = setup();
        run(&setup, |_| {
            Err(ResumeError::WorktreeGone(PathBuf::from("/w")))
        });
        assert_eq!(
            *locked(&setup.log),
            ["kill a", "gone a its worktree /w is gone after killed"]
        );
        let marker = setup.files.interrupt.join(lost_marker_name("e1"));
        assert_eq!(fs::read_to_string(marker).unwrap(), "stop\n\nqueued");
        let workers = locked(&setup.workers);
        assert!(!workers.contains_key(&setup.a));
        assert_eq!(workers[&setup.b].name, "b");
    }

    #[test]
    fn escalation_keeps_the_session_record_and_prompt_dir() {
        for resumes in [true, false] {
            let setup = setup();
            let probe = setup.files.interrupt_result.join("e1");
            run(&setup, |_| {
                assert!(!setup.files.owner.exists());
                match resumes {
                    true => Ok(Fake::new("a2", &setup.log, &probe)),
                    false => Err(ResumeError::NotAdopted),
                }
            });
            assert!(setup.files.session.is_file());
            assert!(setup.files.prompt.is_dir());
        }
    }

    #[test]
    fn kill_stops_a_child_that_ignores_int_within_kill_grace() {
        let mut command = Command::new("sh");
        command.args(["-c", "trap '' INT TERM; sleep 60"]);
        let (mut child, _stdin, _stdout, _stderr) =
            spawn_piped(command, ChildSession::Group).unwrap();
        let started = Instant::now();
        stop_within(&mut child, Duration::from_millis(200));
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(child.try_wait().unwrap().is_some());
    }
}
