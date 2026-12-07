use super::*;
use crate::chat::thread::{claim_closed, ensure, write_meta};
use ralph_core::chat_thread::{config_root, Merged, Parked, ThreadMeta};
use ralph_core::chat_thread_auto::{Refusal, RefusalReason};
use ralph_core::serve_supervisor::{Effect, Supervisor};
use std::cell::RefCell;
use std::path::PathBuf;

type Opened = (String, Vec<String>);

const NONE: [&str; 0] = [];

struct FakeDoor<F> {
    before_claim: F,
    fails: &'static str,
    opened: RefCell<Vec<Opened>>,
}

impl<F: Fn(&Path)> FakeDoor<F> {
    fn new(before_claim: F) -> Self {
        Self {
            before_claim,
            fails: "",
            opened: RefCell::default(),
        }
    }

    fn opened(&self) -> Vec<String> {
        let opened = self.opened.borrow();
        opened.iter().map(|(id, _)| id.clone()).collect()
    }
}

impl<F: Fn(&Path)> Door for FakeDoor<F> {
    fn claim(&self, dir: &Path, id: &ThreadId) -> Result<Option<ChatClaim>, String> {
        (self.before_claim)(dir);
        SessionDoor.claim(dir, id)
    }

    fn open(&self, host: &Host, id: &ThreadId, admitted: Admitted) -> Result<(), Box<dyn Error>> {
        if id.as_str() == self.fails {
            return Err("no room".into());
        }
        let dir = thread_dir(&config_root(&host.store_dir), id);
        assert!(claim_closed(&dir, id).is_err(), "the claim is not held");
        let opened = (id.to_string(), admitted.model_args);
        self.opened.borrow_mut().push(opened);
        Ok(())
    }
}

struct Served {
    _root: tempfile::TempDir,
    host: Host,
}

impl Served {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let host = Host::over(root.path().to_path_buf(), Supervisor::start().0);
        Self { _root: root, host }
    }

    fn dir(&self, id: &str) -> PathBuf {
        thread_dir(&self.host.store_dir, &thread(id))
    }

    fn with(self, id: &str, change: impl FnOnce(&mut ThreadMeta)) -> Self {
        ensure(&self.host.store_dir, &thread(id)).unwrap();
        rewrite(&self.dir(id), change);
        self
    }

    fn open(self, id: &str) -> Self {
        self.with(id, |_| ())
    }

    fn reopen(&self, door: &impl Door) -> Vec<String> {
        reopen_threads(&self.host, || false, door)
    }

    fn key_is_free(&self, id: &str) -> bool {
        let key = SessionKey::Thread(thread(id));
        let main = &self.host.store_dir;
        let effects = step(&self.host.supervisor, main, Input::Open(key.clone())).unwrap();
        effects == [Effect::Open(key)]
    }
}

fn thread(id: &str) -> ThreadId {
    ThreadId::parse(id).unwrap()
}

fn rewrite(dir: &Path, change: impl FnOnce(&mut ThreadMeta)) {
    let mut meta = read_meta(dir).unwrap();
    change(&mut meta);
    write_meta(dir, &meta).unwrap();
}

fn park(meta: &mut ThreadMeta) {
    meta.parked = Some(Parked { at: "t".into() });
}

fn merge(meta: &mut ThreadMeta) {
    meta.merged = Some(Merged {
        at: "t".into(),
        digest: "d".into(),
        landed: None,
    });
}

fn opened_on(id: &str, model: &str) -> Opened {
    (id.into(), vec!["--model".into(), model.into()])
}

fn quiet(_: &Path) {}

#[test]
fn only_open_threads_open_each_on_its_model() {
    let served = Served::new()
        .open("t2")
        .with("t1", |meta| meta.model = Some("haiku".into()))
        .with("t3", |meta| meta.closed = true)
        .with("t4", park)
        .with("t5", merge);
    let door = FakeDoor::new(quiet);
    assert_eq!(served.reopen(&door), NONE);
    assert_eq!(
        *door.opened.borrow(),
        [opened_on("t1", "haiku"), ("t2".into(), Vec::new())]
    );
    assert!(!served.key_is_free("t1"));
}

#[test]
fn a_failed_reopen_is_a_warning_and_the_rest_still_open() {
    let served = Served::new().open("t1").open("t2");
    let mut door = FakeDoor::new(quiet);
    door.fails = "t1";
    assert_eq!(
        served.reopen(&door),
        ["ralph serve: could not reopen thread t1: no room"]
    );
    assert_eq!(door.opened(), ["t2"]);
    assert!(served.key_is_free("t1"));
}

#[test]
fn an_unreadable_thread_file_is_a_warning() {
    let served = Served::new().open("t1").open("t2");
    fs::write(served.dir("t1").join(THREAD_FILE), "{").unwrap();
    let door = FakeDoor::new(quiet);
    let warnings = served.reopen(&door);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("thread t1"), "{warnings:?}");
    assert_eq!(door.opened(), ["t2"]);
}

#[test]
fn a_reopen_keeps_the_refusal() {
    let served = Served::new().with("t1", |meta| {
        let reason = RefusalReason::new("x");
        meta.refused = Some(Refusal { reason });
    });
    let door = FakeDoor::new(quiet);
    assert_eq!(served.reopen(&door), NONE);
    assert_eq!(door.opened(), ["t1"]);
    assert!(read_meta(&served.dir("t1")).unwrap().refused.is_some());
}

#[test]
fn a_thread_in_use_is_a_warning() {
    let served = Served::new().open("t1");
    let _held = claim_closed(&served.dir("t1"), &thread("t1")).unwrap();
    let door = FakeDoor::new(quiet);
    let warnings = served.reopen(&door);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let in_use = format!("in use by pid {}", std::process::id());
    assert!(warnings[0].contains(&in_use), "{warnings:?}");
    assert_eq!(door.opened(), NONE);
}

#[test]
fn a_thread_parked_or_merged_before_the_claim_is_skipped() {
    for shut in [park, merge] {
        let served = Served::new().open("t1");
        let door = FakeDoor::new(|dir: &Path| rewrite(dir, shut));
        assert_eq!(served.reopen(&door), NONE);
        assert_eq!(door.opened(), NONE);
        assert!(served.key_is_free("t1"));
    }
}

#[test]
fn a_model_set_before_the_claim_is_used() {
    let served = Served::new().open("t1");
    let door = FakeDoor::new(|dir: &Path| rewrite(dir, |meta| meta.model = Some("opus".into())));
    assert_eq!(served.reopen(&door), NONE);
    assert_eq!(*door.opened.borrow(), [opened_on("t1", "opus")]);
}

#[test]
fn a_file_half_written_before_the_claim_is_read_again_under_it() {
    let served = Served::new().open("t1");
    let file = served.dir("t1").join(THREAD_FILE);
    let whole = fs::read(&file).unwrap();
    fs::write(&file, "").unwrap();
    let door = FakeDoor::new(|_: &Path| fs::write(&file, &whole).unwrap());
    assert_eq!(served.reopen(&door), NONE);
    assert_eq!(door.opened(), ["t1"]);
}

#[test]
fn a_thread_dropped_before_the_claim_leaves_no_directory() {
    let served = Served::new().open("t1");
    let door = FakeDoor::new(|dir: &Path| fs::remove_dir_all(dir).unwrap());
    assert_eq!(served.reopen(&door), NONE);
    assert_eq!(door.opened(), NONE);
    assert!(!served.dir("t1").exists());
    assert!(served.key_is_free("t1"));
}

#[test]
fn a_thread_caught_in_mid_drop_leaves_no_directory() {
    let served = Served::new().open("t1");
    let door = FakeDoor::new(|dir: &Path| fs::remove_file(dir.join(THREAD_FILE)).unwrap());
    assert_eq!(served.reopen(&door), NONE);
    assert_eq!(door.opened(), NONE);
    assert!(!served.dir("t1").exists());
}

#[test]
fn a_thread_parked_by_the_claim_holder_is_no_warning() {
    let served = Served::new().open("t1");
    let _held = claim_closed(&served.dir("t1"), &thread("t1")).unwrap();
    let door = FakeDoor::new(|dir: &Path| rewrite(dir, park));
    assert_eq!(served.reopen(&door), NONE);
}

#[test]
fn a_serve_on_a_thread_store_reopens_nothing() {
    let served = Served::new().open("t1").open("t2");
    ensure(&served.dir("t1"), &thread("t3")).unwrap();
    let nested = Host::over(served.dir("t1"), Supervisor::start().0);
    let door = FakeDoor::new(quiet);
    assert_eq!(reopen_threads(&nested, || false, &door), NONE);
    assert_eq!(door.opened(), NONE);
}

#[test]
fn a_stop_signal_ends_the_reopen() {
    let served = Served::new().open("t1");
    let door = FakeDoor::new(quiet);
    assert_eq!(reopen_threads(&served.host, || true, &door), NONE);
    assert_eq!(door.opened(), NONE);
}

#[test]
fn the_id_counter_and_an_empty_directory_are_skipped() {
    let served = Served::new();
    let door = FakeDoor::new(quiet);
    assert_eq!(served.reopen(&door), NONE);
    let threads = served.host.store_dir.join(THREADS_DIR);
    fs::create_dir_all(threads.join("t1")).unwrap();
    fs::write(threads.join("next-id"), "2").unwrap();
    assert_eq!(served.reopen(&door), NONE);
    assert_eq!(door.opened(), NONE);
    assert_eq!(fs::read_dir(threads.join("t1")).unwrap().count(), 0);
}
