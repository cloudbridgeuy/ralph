use crate::chat::prompt::screen_columns;
use crate::chat::thread_cmd::{merge_line, record_cli_merge};
use crate::cli::{ThreadArgs, ThreadCommand, MERGE_TIMEOUT_SECS};
use crate::{run_curator, Curator};
use chrono::{DateTime, Utc};
use ralph_core::chat::VIEW_LINES;
use ralph_core::chat_memory::{view, CallSite, Entry, Tree};
use ralph_core::chat_status::{live_ids, Listed};
pub use ralph_core::chat_thread::config_root;
pub(super) use ralph_core::chat_thread::fork_of;
use ralph_core::chat_thread::{
    counted_owners, digest_with, drop_guard, drop_message, empty_list_message, guard_check,
    label_item, merge_prompt_named, merged_check, merged_report, open_check, open_launch,
    pull_message, revive_check, unreadable_thread_line, view_block, view_report, DropRefused,
    Guarded, Live, Merged, OpenLaunch, OpenSpawn, Parked, ThreadId, ThreadLabel, ThreadMeta,
    THREAD_FILE, VIEW_BLOCK_LINES,
};
use ralph_core::chat_thread_cmd::{
    merge_posted_message, parked_message, revived_message, view_posted_message, OpenOpts,
};
use ralph_core::schedule_request::SCHEDULE_DIR;
use ralph_core::watch_store::WATCHES_DIR;
use ralph_core::worker::{chat_message, Report};
use ralph_server::chat::claim::ChatClaim;
pub use ralph_server::chat::fork::open_fork;
pub(super) use ralph_server::chat::fork::read_meta;
use ralph_server::chat::memory::Store;
use ralph_server::private_file::check_path;
use ralph_server::schedule_store::ScheduleStore;
use ralph_server::watch_store::WatchStore;
use ralph_server::workers::{canonical_store, running_workers, store_owners};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub(crate) mod alloc;
pub(crate) mod close;
pub(crate) use close::label_in;
mod graph;
pub(super) mod landing;
mod list;
pub(crate) mod open;
pub(crate) mod settle;
mod tombstone;
pub use list::rows;
pub(super) use list::{default_listing, listing};

pub fn run(args: ThreadArgs) -> Result<(), Box<dyn std::error::Error>> {
    let main = super::store_dir(args.store)?;
    match args.command {
        ThreadCommand::Ls => {
            let rows = rows(&main, &|name| live_ids(&thread_workers(&main, name)).len())?;
            let empty = empty_list_message(&main);
            println!("{}", default_listing(&rows, screen_columns(), &empty));
        }
        ThreadCommand::Drop { name } => {
            let id = ralph_server::chat::thread::find(
                &main,
                &name,
                ralph_core::chat_thread::Accepts::OPEN_OR_PARKED,
            )?;
            let dropped = drop_thread(&main, &id, || thread_workers(&main, &id))
                .map_err(|refused| refused.line(&label_in(&thread_dir(&main, &id), &id)))?;
            println!("{dropped}");
        }
        ThreadCommand::Merge { name, view: true } => {
            let id = ralph_server::chat::thread::find(
                &main,
                &name,
                ralph_core::chat_thread::Accepts::OPEN,
            )?;
            let message = view_thread(&main, &id, || thread_workers(&main, &id))?;
            let output = view_posted_message(&id, &message);
            println!("{output}");
            record_cli_merge(&main, &id, &merge_line(&id, true), &output);
        }
        ThreadCommand::Merge { name, view: false } => {
            let id = ralph_server::chat::thread::find(
                &main,
                &name,
                ralph_core::chat_thread::Accepts::OPEN,
            )?;
            ralph_server::config::set_store_layer(&main);
            let dir = thread_dir(&main, &id);
            let label = label_in(&dir, &id);
            let curator = Curator {
                kind: CallSite::Merge,
                store: &dir,
                run: None,
                timeout: MERGE_TIMEOUT_SECS,
            };
            let message = merge_thread(
                &main,
                &id,
                || thread_workers(&main, &id),
                &mut |prompt: &str| run_curator(prompt, &curator),
            )?;
            let output = merge_posted_message(&label, &message);
            println!("{output}");
            record_cli_merge(&main, &id, &merge_line(&id, false), &output);
        }
        ThreadCommand::Park { name } => {
            let id = ralph_server::chat::thread::find(
                &main,
                &name,
                ralph_core::chat_thread::Accepts::OPEN,
            )?;
            park_thread(&main, &id, || thread_workers(&main, &id))?;
            println!("{}", parked_message(&id));
        }
        ThreadCommand::Revive { name } => {
            let id = ralph_server::chat::thread::find(
                &main,
                &name,
                ralph_core::chat_thread::Accepts::PARKED,
            )?;
            revive_thread(&main, &id)?;
            println!("{}", revived_message(&id));
        }
        ThreadCommand::Log => graph::print_log(&main, screen_columns())?,
        ThreadCommand::Pull { name } => {
            let id = ralph_server::chat::thread::find(
                &main,
                &name,
                ralph_core::chat_thread::Accepts::OPEN,
            )?;
            println!("{}", pull_thread(&main, &id)?);
        }
    }
    Ok(())
}

pub(crate) fn thread_workers(main: &Path, name: &ThreadId) -> Vec<Listed> {
    running_workers(&canonical_store(thread_dir(main, name)))
}

pub fn store_config_path(written: &Path) -> PathBuf {
    config_root(written).join("config.toml")
}

pub use ralph_server::chat::thread::{thread_dir, Memory};

pub fn ensure(main: &Path, name: &ThreadId) -> io::Result<ThreadMeta> {
    let dir = thread_dir(main, name);
    match read_meta(&dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        known => return known,
    }
    let meta = ThreadMeta {
        name: None,
        base: Store::new(main.to_path_buf()).log_len()?,
        created: chrono::Utc::now().to_rfc3339(),
        merged: None,
        parked: None,
        auto: None,
        model: None,
        closed: false,
        refused: None,
    };
    fs::create_dir_all(&dir)?;
    write_meta(&dir, &meta)?;
    Ok(meta)
}

pub(crate) fn write_meta(dir: &Path, meta: &ThreadMeta) -> io::Result<()> {
    let path = dir.join(THREAD_FILE);
    check_path(&path)?;
    fs::write(path, serde_json::to_string(meta).map_err(io::Error::other)?)
}

pub fn merge_thread(
    main: &Path,
    name: &ThreadId,
    running_of: impl FnOnce() -> Vec<Listed>,
    curate: &mut impl FnMut(&str) -> Result<String, String>,
) -> Result<String, String> {
    merge_with(main, name, running_of, |meta, entries, tree, at| {
        let lines: Vec<String> = view(entries, tree, VIEW_LINES)
            .iter()
            .map(|line| label_item(line, name))
            .collect();
        let label = meta.label(name);
        let digest = digest_with(
            &merge_prompt_named(name, &label, meta.base, &lines),
            name,
            curate,
        )
        .map_err(|e| format!("thread {label} was not merged: {e}"))?;
        Ok(merged_report(name, &digest, at))
    })
}

pub fn view_thread(
    main: &Path,
    name: &ThreadId,
    running_of: impl FnOnce() -> Vec<Listed>,
) -> Result<String, String> {
    merge_with(main, name, running_of, |meta, entries, tree, at| {
        let block = view_block(name, meta.base, &view(entries, tree, VIEW_BLOCK_LINES))?;
        Ok(view_report(name, &block, at))
    })
}

fn merge_with(
    main: &Path,
    name: &ThreadId,
    running_of: impl FnOnce() -> Vec<Listed>,
    report: impl FnOnce(&ThreadMeta, &[Entry], &Tree, DateTime<Utc>) -> Result<Report, String>,
) -> Result<String, String> {
    let dir = thread_dir(main, name);
    let meta = known_meta(&dir, name)?;
    merged_check(name, &meta)?;
    let _claim = claim_closed(&dir, name)?;
    guard_check(
        &meta.label(name),
        Guarded::Merge,
        thread_facts(&dir, &running_of()).live(),
    )?;
    let failed = |e: io::Error| format!("could not merge thread {name}: {e}");
    let (entries, tree) = Store::new(dir.clone()).load().map_err(failed)?;
    let now = Utc::now();
    let report = report(&meta, &entries, &tree, now)?;
    let merged = ThreadMeta {
        name: None,
        merged: Some(Merged {
            at: now.to_rfc3339(),
            digest: report.text.clone(),
            landed: None,
        }),
        parked: None,
        ..meta
    };
    write_meta(&dir, &merged).map_err(failed)?;
    Ok(chat_message(&[report]))
}

pub(super) fn merge_precheck(
    main: &Path,
    name: &ThreadId,
    running: &[Listed],
) -> Result<(), String> {
    let dir = thread_dir(main, name);
    let meta = known_meta(&dir, name)?;
    merged_check(name, &meta)?;
    guard_check(
        &meta.label(name),
        Guarded::Merge,
        thread_facts(&dir, running).live(),
    )?;
    claim_closed(&dir, name).map(drop)
}

pub(super) fn drop_precheck(
    main: &Path,
    name: &ThreadId,
    running: &[Listed],
) -> Result<(), String> {
    let dir = thread_dir(main, name);
    let meta = known_meta(&dir, name)?;
    merged_check(name, &meta)?;
    guard_check(
        &meta.label(name),
        Guarded::Drop,
        thread_facts(&dir, running).live(),
    )?;
    claim_closed(&dir, name).map(drop)
}

struct ThreadFacts {
    workers: Vec<Listed>,
    records: usize,
}

impl ThreadFacts {
    fn live(&self) -> Live<'_> {
        Live {
            workers: &self.workers,
            records: self.records,
        }
    }
}

fn thread_facts(dir: &Path, listed: &[Listed]) -> ThreadFacts {
    let records = WatchStore::new(dir.join(WATCHES_DIR)).load_all().len()
        + ScheduleStore::new(dir.join(SCHEDULE_DIR)).load_all().len();
    ThreadFacts {
        workers: counted_owners(listed, store_owners(dir)),
        records,
    }
}

fn find_meta(dir: &Path, name: &ThreadId) -> Result<ThreadMeta, DropRefused> {
    if !dir.join(THREAD_FILE).is_file() {
        return Err(DropRefused::UnknownThread(name.clone()));
    }
    read_meta(dir).map_err(|e| DropRefused::Io(unreadable_thread_line(name, &e)))
}

fn known_meta(dir: &Path, name: &ThreadId) -> Result<ThreadMeta, String> {
    find_meta(dir, name).map_err(|refused| refused.line(name))
}

fn claim_thread(dir: &Path, label: &ThreadLabel) -> Result<ChatClaim, DropRefused> {
    Store::new(dir.to_path_buf())
        .claim_chat()
        .map_err(|e| DropRefused::Io(format!("could not claim thread {label}: {e}")))?
        .map_err(|pid| DropRefused::InUse { pid })
}

pub(crate) fn claim_closed(dir: &Path, name: &ThreadId) -> Result<ChatClaim, String> {
    let label = label_in(dir, name);
    claim_thread(dir, &label).map_err(|refused| refused.line(&label))
}

pub fn open_thread(store: &Path, opts: &OpenOpts) -> Result<String, String> {
    let (main, id) = open::prepare_open(store, opts)?;
    let (exe, cwd) = match (std::env::current_exe(), std::env::current_dir()) {
        (Ok(exe), Ok(cwd)) => (exe, cwd),
        (Err(e), _) | (_, Err(e)) => return Err(format!("could not open thread {id}: {e}")),
    };
    let (exe, main, cwd) = (
        exe.to_string_lossy(),
        main.to_string_lossy(),
        cwd.to_string_lossy(),
    );
    let block = super::rex_block(|name| std::env::var(name).ok());
    let config_dir = std::env::var("RALPH_CONFIG_DIR").ok();
    let spawn = OpenSpawn {
        name: &id,
        exe: &exe,
        main: &main,
        cwd: &cwd,
        block: block.as_ref(),
        config_dir: config_dir.as_deref(),
    };
    match open_launch(spawn) {
        OpenLaunch::Manual(text) => Ok(text),
        OpenLaunch::Rex(argv) => {
            super::rex::split(&argv).map(|()| format!("opened thread {id} in a new Rex block"))
        }
    }
}

#[derive(Debug)]
pub struct Dropped {
    name: ThreadLabel,
    records: usize,
}

impl fmt::Display for Dropped {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&drop_message(&self.name, self.records))
    }
}

pub fn drop_thread(
    main: &Path,
    name: &ThreadId,
    running_of: impl FnOnce() -> Vec<Listed>,
) -> Result<Dropped, DropRefused> {
    let dir = thread_dir(main, name);
    let meta = find_meta(&dir, name)?;
    let label = meta.label(name);
    merged_check(name, &meta).map_err(|_| DropRefused::Merged(name.clone()))?;
    let _claim = claim_thread(&dir, &label)?;
    let facts = thread_facts(&dir, &running_of());
    drop_guard(&facts.workers)?;
    fs::remove_dir_all(&dir)
        .map_err(|e| DropRefused::Io(format!("could not drop thread {label}: {e}")))?;
    tombstone::record_drop(main, name, &meta);
    Ok(Dropped {
        name: label,
        records: facts.records,
    })
}

pub fn park_thread(
    main: &Path,
    name: &ThreadId,
    running_of: impl FnOnce() -> Vec<Listed>,
) -> Result<(), String> {
    let dir = thread_dir(main, name);
    let meta = known_meta(&dir, name)?;
    open_check(name, &meta)?;
    let _claim = claim_closed(&dir, name)?;
    guard_check(
        &meta.label(name),
        Guarded::Park,
        thread_facts(&dir, &running_of()).live(),
    )?;
    let parked = Some(Parked {
        at: chrono::Utc::now().to_rfc3339(),
    });
    write_meta(&dir, &ThreadMeta { parked, ..meta })
        .map_err(|e| format!("could not park thread {name}: {e}"))
}

pub fn revive_thread(main: &Path, name: &ThreadId) -> Result<(), String> {
    let dir = thread_dir(main, name);
    let meta = known_meta(&dir, name)?;
    revive_check(name, &meta)?;
    let _claim = claim_closed(&dir, name)?;
    write_meta(
        &dir,
        &ThreadMeta {
            parked: None,
            ..meta
        },
    )
    .map_err(|e| format!("could not revive thread {name}: {e}"))
}

pub fn pull_thread(main: &Path, name: &ThreadId) -> Result<String, String> {
    let dir = thread_dir(main, name);
    let meta = known_meta(&dir, name)?;
    merged_check(name, &meta)?;
    let _claim = claim_closed(&dir, name)?;
    let failed = |e: io::Error| format!("could not pull thread {name}: {e}");
    let end = Store::new(main.to_path_buf()).log_len().map_err(failed)?;
    let message = pull_message(name, meta.base, end);
    if end != meta.base {
        write_meta(&dir, &ThreadMeta { base: end, ..meta }).map_err(failed)?;
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load_for_chat;
    use ralph_core::chat_memory::ViewSplit;
    use ralph_core::chat_memory::{parse_tool_call, CallSource, Role};
    use ralph_core::chat_thread_table::ThreadState;
    use ralph_core::inbox::Selection;
    use ralph_core::schedule::{Task, TaskKind, TaskStatus};
    use ralph_core::watch::WatchKind;
    use ralph_core::watch_store::SavedWatch;
    use ralph_core::worker::HarnessId;
    use ralph_core::worker::INBOX_DIR;
    use ralph_server::chat::fork::fork_view;
    use ralph_server::worker_mcp::Inbox;
    use serde_json::json;
    use std::fs;

    pub(super) fn name(s: &str) -> ThreadId {
        ThreadId::parse(s).unwrap()
    }

    fn call(memory: &Memory, tool: &str, args: serde_json::Value) -> Result<String, String> {
        memory
            .call(&parse_tool_call(tool, &args).unwrap(), CallSource::Cli)
            .map(|answer| answer.text)
    }

    #[cfg(unix)]
    #[test]
    fn store_config_of_a_plain_store_linked_to_a_thread_folder_stays_its_own() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let x_foo = base.join("x").join("threads").join("foo");
        fs::create_dir_all(&x_foo).unwrap();
        let plain = base.join("plain");
        std::os::unix::fs::symlink(&x_foo, &plain).unwrap();
        assert_eq!(store_config_path(&plain), plain.join("config.toml"));
    }

    #[cfg(unix)]
    #[test]
    fn store_config_of_a_linked_thread_folder_is_mains() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let elsewhere = base.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        let m_threads = base.join("m").join("threads");
        fs::create_dir_all(&m_threads).unwrap();
        let linked = m_threads.join("foo");
        std::os::unix::fs::symlink(&elsewhere, &linked).unwrap();
        assert_eq!(
            store_config_path(&linked),
            base.join("m").join("config.toml")
        );
    }

    pub(super) fn forked() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let store = Store::new(main.clone());
        store.append(Role::User, "main one needle").unwrap();
        store.append(Role::Assistant, "main two").unwrap();
        let auth = name("auth");
        assert_eq!(ensure(&main, &auth).unwrap().base, 2);
        store.append(Role::User, "main after fork needle").unwrap();
        let dir = thread_dir(&main, &auth);
        Store::new(dir.clone())
            .append(Role::User, "thread one needle")
            .unwrap();
        (root, main, dir)
    }

    #[test]
    fn a_thread_lives_under_main_and_keeps_its_fork_point() {
        let (_root, main, dir) = forked();
        assert_eq!(dir, main.join("threads").join("auth"));
        assert_eq!(ensure(&main, &name("auth")).unwrap().base, 2);
        assert_eq!(config_root(&dir), main);
        assert_eq!(config_root(&main), main);
    }

    #[test]
    fn a_thread_reads_its_own_ids_labelled_and_main_up_to_the_fork() {
        let (_root, _main, dir) = forked();
        let memory = Memory::open(&dir).unwrap();
        let own = call(&memory, "zoom", json!({"id": "auth:0"})).unwrap();
        assert!(own.starts_with("#auth:0 user"), "{own}");
        let main = call(&memory, "zoom", json!({"id": "1"})).unwrap();
        assert!(main.starts_with("#1 assistant"), "{main}");
        assert_eq!(
            call(&memory, "zoom", json!({"id": "2"})).unwrap_err(),
            "#2 is after this thread's fork point (#2); pull to see it."
        );
        let page = call(&memory, "read", json!({"id": "auth:0"})).unwrap();
        assert!(page.starts_with("#auth:0 · user"), "{page}");
        let recalled = call(&memory, "recall", json!({"pattern": "needle"})).unwrap();
        assert!(recalled.starts_with("#auth:0 · user"), "{recalled}");
        let in_main = call(
            &memory,
            "recall",
            json!({"pattern": "needle", "thread": "main"}),
        )
        .unwrap();
        assert!(
            in_main.starts_with("#0 · user") && !in_main.contains("after fork"),
            "{in_main}"
        );
        let found = call(
            &memory,
            "search",
            json!({"query": "needle", "thread": "main"}),
        )
        .unwrap();
        assert!(!found.contains("#2 "), "{found}");
    }

    #[test]
    fn a_thread_view_shows_main_up_to_the_fork_then_its_own_lines() {
        let (_root, _main, dir) = forked();
        let fork = open_fork(&dir).unwrap().unwrap();
        let own = ViewSplit {
            tail: vec!["#0 user x thread one needle".to_string()],
            ..ViewSplit::default()
        };
        let split = fork_view(&fork, own).unwrap();
        assert_eq!(split.older.len(), 5, "{:?}", split.older);
        assert!(split.older[1].starts_with("--- "), "{:?}", split.older);
        assert!(split.older[2].starts_with("#0 user"), "{:?}", split.older);
        assert!(
            split.older[3].starts_with("#1 assistant"),
            "{:?}",
            split.older
        );
        assert!(!split.older.iter().any(|l| l.contains("after fork")));
        assert_eq!(split.tail, vec!["#auth:0 user x thread one needle"]);
    }

    #[test]
    fn main_reads_a_thread_by_name() {
        let (_root, main, _dir) = forked();
        let memory = Memory::open(&main).unwrap();
        let zoomed = call(&memory, "zoom", json!({"id": "auth:0"})).unwrap();
        assert!(zoomed.starts_with("#auth:0 user"), "{zoomed}");
        assert!(call(&memory, "zoom", json!({"id": "2"})).is_ok());
        assert_eq!(
            call(&memory, "zoom", json!({"id": "nope:0"})).unwrap_err(),
            "no thread nope; `ralph thread ls` lists them."
        );
    }

    #[test]
    fn a_thread_loads_the_main_config() {
        let (root, main, dir) = forked();
        fs::write(
            main.join("config.toml"),
            "[chat]\nrecent_history_tokens = 1234\n",
        )
        .unwrap();
        let global = root.path().join("global.toml");
        let loaded = load_for_chat(&global, &config_root(&dir).join("config.toml")).unwrap();
        assert_eq!(loaded.config.chat.recent_history_tokens, Some(1234));
    }

    #[test]
    fn drop_reads_workers_under_the_claim() {
        let (_root, main, dir) = forked();
        let mut held = false;
        drop_thread(&main, &name("auth"), || {
            held = claim_closed(&dir, &name("auth")).is_err();
            Vec::new()
        })
        .unwrap();
        assert!(held);
    }

    #[test]
    fn ls_lists_threads_and_drop_refuses_an_open_one() {
        let (_root, main, dir) = forked();
        ensure(&main, &name("b-side")).unwrap();
        let listed = rows(&main, &|_| 0).unwrap();
        let names: Vec<&str> = listed.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["auth", "b-side"]);
        assert_eq!(listed[0].base, 2);
        assert!(drop_thread(&main, &name("auth"), || vec![Listed::headless(
            "w1",
            HarnessId::Claude
        )])
        .unwrap_err()
        .line(&name("auth"))
        .contains("has workers (w1)"));
        assert!(dir.join(THREAD_FILE).is_file());
        let held = Store::new(dir.clone()).claim_chat().unwrap().unwrap();
        assert!(drop_thread(&main, &name("auth"), Vec::new)
            .unwrap_err()
            .line(&name("auth"))
            .contains("in use"));
        std::mem::drop(held);
        drop_thread(&main, &name("auth"), Vec::new).unwrap();
        assert!(!dir.exists());
        assert!(drop_thread(&main, &name("auth"), Vec::new).is_err());
        assert_eq!(rows(&main, &|_| 0).unwrap().len(), 1);
    }

    fn digest(text: &'static str) -> impl FnMut(&str) -> Result<String, String> {
        move |_| Ok(text.to_string())
    }

    #[test]
    fn merge_posts_a_digest_to_main_and_freezes_the_thread() {
        let (_root, main, dir) = forked();
        let log_before = Store::new(main.clone()).log_len().unwrap();
        let mut asked = Vec::new();
        let printed = merge_thread(&main, &name("auth"), Vec::new, &mut |prompt: &str| {
            asked.push(prompt.to_string());
            Ok("Picked a needle. #auth:0".to_string())
        })
        .unwrap();
        assert_eq!(printed, "[thread auth · merged]\nPicked a needle. #auth:0");
        assert!(asked[0].contains("forked from main at #2"), "{}", asked[0]);
        assert!(asked[0].contains("\n#auth:0 user"), "{}", asked[0]);
        let merged = read_meta(&dir).unwrap().merged.unwrap();
        assert_eq!(merged.digest, "Picked a needle. #auth:0");
        assert!(Inbox::new(main.join(INBOX_DIR))
            .peek()
            .unwrap_or_default()
            .is_empty());
        assert_eq!(Store::new(main.clone()).log_len().unwrap(), log_before);
        let listed = rows(&main, &|_| 0).unwrap();
        assert_eq!(listed[0].state, ThreadState::Merged(merged.at.clone()));
        let frozen = "thread auth is merged into main and stays read-only";
        let again = merge_thread(&main, &name("auth"), Vec::new, &mut digest("x #auth:0"));
        assert!(again.unwrap_err().starts_with(frozen));
        assert!(drop_thread(&main, &name("auth"), Vec::new)
            .unwrap_err()
            .line(&name("auth"))
            .starts_with(frozen));
        assert!(dir.join(THREAD_FILE).is_file());
        assert!(Inbox::new(main.join(INBOX_DIR))
            .peek()
            .unwrap_or_default()
            .is_empty());
    }

    #[test]
    fn a_refused_merge_changes_nothing() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        let rejected = merge_thread(&main, &auth, Vec::new, &mut digest("no cites"));
        assert!(rejected.unwrap_err().contains("rejected 3 times"));
        let busy = merge_thread(
            &main,
            &auth,
            || vec![Listed::headless("w1", HarnessId::Claude)],
            &mut digest("x #auth:0"),
        );
        assert!(busy.unwrap_err().contains("running workers (w1)"));
        let held = Store::new(dir.clone()).claim_chat().unwrap().unwrap();
        let open = merge_thread(&main, &auth, Vec::new, &mut digest("x #auth:0"));
        assert!(open.unwrap_err().contains("in use"));
        std::mem::drop(held);
        let unknown = merge_thread(&main, &name("nope"), Vec::new, &mut digest("x #nope:0"));
        assert!(unknown.unwrap_err().starts_with("no thread nope"));
        assert_eq!(read_meta(&dir).unwrap().merged, None);
        let inbox = Inbox::new(main.join(INBOX_DIR)).peek().unwrap_or_default();
        assert!(inbox.is_empty());
    }

    #[test]
    fn park_freezes_a_thread_until_revive() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        park_thread(&main, &auth, Vec::new).unwrap();
        let parked = read_meta(&dir).unwrap().parked.unwrap();
        let listed = rows(&main, &|_| 0).unwrap();
        assert_eq!(listed[0].state, ThreadState::Parked(parked.at.clone()));
        assert_eq!(
            park_thread(&main, &auth, Vec::new).unwrap_err(),
            "thread auth is parked; `ralph thread revive auth` opens it again."
        );
        revive_thread(&main, &auth).unwrap();
        assert_eq!(read_meta(&dir).unwrap().parked, None);
        assert_eq!(
            revive_thread(&main, &auth).unwrap_err(),
            "thread auth is not parked."
        );
    }

    #[test]
    fn a_refused_park_changes_nothing() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        let busy = park_thread(&main, &auth, || {
            vec![Listed::headless("w1", HarnessId::Claude)]
        });
        assert!(busy.unwrap_err().contains("running workers (w1)"));
        let held = Store::new(dir.clone()).claim_chat().unwrap().unwrap();
        assert!(park_thread(&main, &auth, Vec::new)
            .unwrap_err()
            .contains("in use"));
        std::mem::drop(held);
        let unknown = park_thread(&main, &name("nope"), Vec::new);
        assert!(unknown.unwrap_err().starts_with("no thread nope"));
        assert!(revive_thread(&main, &name("nope"))
            .unwrap_err()
            .starts_with("no thread nope"));
        merge_thread(&main, &auth, Vec::new, &mut digest("x #auth:0")).unwrap();
        let frozen = "thread auth is merged into main and stays read-only";
        assert!(park_thread(&main, &auth, Vec::new)
            .unwrap_err()
            .starts_with(frozen));
        assert!(revive_thread(&main, &auth).unwrap_err().starts_with(frozen));
        assert_eq!(read_meta(&dir).unwrap().parked, None);
    }

    #[test]
    fn merging_a_parked_thread_unparks_it_and_drop_still_works() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        let parked = ThreadMeta {
            name: None,
            parked: Some(Parked {
                at: "p".to_string(),
            }),
            ..read_meta(&dir).unwrap()
        };
        write_meta(&dir, &parked).unwrap();
        merge_thread(&main, &auth, Vec::new, &mut digest("x #auth:0")).unwrap();
        let meta = read_meta(&dir).unwrap();
        assert!(meta.merged.is_some());
        assert_eq!(meta.parked, None);
        ensure(&main, &name("spare")).unwrap();
        park_thread(&main, &name("spare"), Vec::new).unwrap();
        drop_thread(&main, &name("spare"), Vec::new).unwrap();
        assert!(!thread_dir(&main, &name("spare")).exists());
    }

    #[test]
    fn open_refuses_open_parked_merged_and_forks_a_sibling_from_inside_a_thread() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        let open_ref = |store: &Path, s: &str| {
            open::prepare_open(
                store,
                &OpenOpts {
                    name: ralph_core::chat_thread::ThreadRef::parse(s).unwrap(),
                    new: false,
                    auto: None,
                    model: None,
                },
            )
        };
        assert_eq!(open_ref(&main, "fresh").unwrap().0, main);
        assert_eq!(open_ref(&main, "auth"), Ok((main.clone(), auth.clone())));
        let held = Store::new(dir.clone()).claim_chat().unwrap().unwrap();
        let open = open_ref(&main, "auth").unwrap_err();
        assert!(open.starts_with("thread auth is in use"), "{open}");
        assert!(
            open.ends_with("/thread switch auth moves this chat there."),
            "{open}"
        );
        drop(held);
        assert_eq!(open_ref(&dir, "other").unwrap().0, main);
        // A thread's chat holds its own claim, so it cannot fork itself.
        let held = Store::new(dir.clone()).claim_chat().unwrap().unwrap();
        let open = open_ref(&dir, "auth").unwrap_err();
        assert!(open.starts_with("thread auth is in use"), "{open}");
        drop(held);
        park_thread(&main, &auth, Vec::new).unwrap();
        for store in [&main, &dir] {
            let parked = open_ref(store, "auth").unwrap_err();
            assert!(parked.contains("is parked"), "{parked}");
            assert!(parked.ends_with("/thread revive auth does it."), "{parked}");
        }
        merge_thread(&main, &auth, Vec::new, &mut digest("x #auth:0")).unwrap();
        for store in [&main, &dir] {
            let merged = open_ref(store, "auth").unwrap_err();
            assert!(merged.contains("merged"), "{merged}");
        }
    }

    fn save_records(dir: &Path) {
        WatchStore::new(dir.join(WATCHES_DIR))
            .save(&SavedWatch {
                id: "watch:w1".to_string(),
                command: "sleep 600".to_string(),
                follow_up: None,
                kind: WatchKind::Persistent,
                timeout_secs: None,
                started_at: chrono::Utc::now(),
                timeout_deadline: None,
                wake_deadline: None,
            })
            .unwrap();
        ScheduleStore::new(dir.join(SCHEDULE_DIR))
            .save(&Task {
                id: "t1".to_string(),
                kind: TaskKind::Command {
                    command: "true".to_string(),
                },
                follow_up: None,
                at: chrono::Utc::now(),
                timeout_secs: None,
                status: TaskStatus::Pending,
                late: false,
                started: None,
                deadline: None,
                repeat: None,
            })
            .unwrap();
    }

    #[test]
    fn view_posts_the_block_to_main_and_freezes_the_thread_without_a_curator() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        let log_before = Store::new(main.clone()).log_len().unwrap();
        let printed = view_thread(&main, &auth, Vec::new).unwrap();
        let head = "[thread auth · view]\nThread auth, forked from main at #2, with its memory view posted to main:\n--- ";
        assert!(printed.starts_with(head), "{printed}");
        assert!(printed.contains("\n#auth:0 user"), "{printed}");
        let merged = read_meta(&dir).unwrap().merged.unwrap();
        assert!(printed.ends_with(&merged.digest), "{printed}");
        assert!(Inbox::new(main.join(INBOX_DIR))
            .peek()
            .unwrap_or_default()
            .is_empty());
        assert_eq!(Store::new(main.clone()).log_len().unwrap(), log_before);
        let again = view_thread(&main, &auth, Vec::new).unwrap_err();
        assert!(
            again.starts_with("thread auth is merged into main"),
            "{again}"
        );
        assert!(Inbox::new(main.join(INBOX_DIR))
            .peek()
            .unwrap_or_default()
            .is_empty());
    }

    #[test]
    fn view_refuses_like_merge_before_writing() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        let busy = view_thread(&main, &auth, || {
            vec![Listed::headless("w1", HarnessId::Claude)]
        })
        .unwrap_err();
        assert!(busy.contains("running workers (w1)"), "{busy}");
        let held = Store::new(dir.clone()).claim_chat().unwrap().unwrap();
        let open = view_thread(&main, &auth, Vec::new).unwrap_err();
        assert!(open.contains("in use"), "{open}");
        std::mem::drop(held);
        save_records(&dir);
        let saved = view_thread(&main, &auth, Vec::new).unwrap_err();
        assert!(saved.starts_with("thread auth has 2 saved"), "{saved}");
        let unknown = view_thread(&main, &name("nope"), Vec::new).unwrap_err();
        assert!(unknown.starts_with("no thread nope"), "{unknown}");
        ensure(&main, &name("empty")).unwrap();
        assert_eq!(
            view_thread(&main, &name("empty"), Vec::new).unwrap_err(),
            "thread empty has no messages to post."
        );
        assert_eq!(
            read_meta(&thread_dir(&main, &name("empty")))
                .unwrap()
                .merged,
            None
        );
        assert_eq!(read_meta(&dir).unwrap().merged, None);
        let inbox = Inbox::new(main.join(INBOX_DIR)).peek().unwrap_or_default();
        assert!(inbox.is_empty());
    }

    #[test]
    fn merge_refuses_saved_records_before_asking_the_curator() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        save_records(&dir);
        let mut asked = 0;
        let refused = merge_thread(&main, &auth, Vec::new, &mut |_: &str| {
            asked += 1;
            Ok("x #auth:0".to_string())
        });
        assert_eq!(
            refused.unwrap_err(),
            "thread auth has 2 saved watches or schedules; stop them from thread auth's chat before merging."
        );
        assert_eq!(asked, 0);
        assert_eq!(read_meta(&dir).unwrap().merged, None);
        assert!(Inbox::new(main.join(INBOX_DIR))
            .peek()
            .unwrap_or_default()
            .is_empty());
    }

    #[test]
    fn park_keeps_saved_records_and_drop_reports_them() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        save_records(&dir);
        park_thread(&main, &auth, Vec::new).unwrap();
        revive_thread(&main, &auth).unwrap();
        assert_eq!(thread_facts(&dir, &[]).records, 2);
        assert_eq!(
            drop_thread(&main, &auth, Vec::new).unwrap().to_string(),
            "dropped thread auth and its 2 saved watches or schedules"
        );
        assert!(!dir.exists());
    }

    #[test]
    fn rows_count_workers_and_unread_without_touching_the_inbox() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        let inbox = Inbox::new(dir.join(INBOX_DIR));
        inbox
            .post(&merged_report(&auth, "a", chrono::DateTime::UNIX_EPOCH), 0)
            .unwrap();
        let files = || fs::read_dir(dir.join(INBOX_DIR)).unwrap().count();
        let counts = |workers| {
            let listed = rows(&main, &|_| workers).unwrap();
            (listed[0].workers, listed[0].unread)
        };
        assert_eq!(counts(2), (2, 1));
        assert_eq!(files(), 1);
        assert!(!dir.join("inbox.json").exists());
        assert_eq!(inbox.peek().unwrap().len(), 1);
        inbox
            .post(&merged_report(&auth, "b", chrono::DateTime::UNIX_EPOCH), 1)
            .unwrap();
        assert_eq!(counts(1), (1, 2));
        assert_eq!(inbox.drain(Selection::All).unwrap().len(), 2);
        assert_eq!(counts(0), (0, 0));
    }

    #[test]
    fn pull_moves_the_fork_point_to_main_end() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        let before = Memory::open(&dir).unwrap();
        assert!(call(&before, "zoom", json!({"id": "2"})).is_err());
        assert_eq!(
            pull_thread(&main, &auth).unwrap(),
            "pulled thread auth: fork point #2 -> #3, 1 new main message."
        );
        assert_eq!(read_meta(&dir).unwrap().base, 3);
        let after = Memory::open(&dir).unwrap();
        let zoomed = call(&after, "zoom", json!({"id": "2"})).unwrap();
        assert!(zoomed.contains("main after fork needle"), "{zoomed}");
        assert_eq!(
            pull_thread(&main, &auth).unwrap(),
            "thread auth is already at main's end (#3)."
        );
    }

    #[test]
    fn a_refused_pull_changes_nothing() {
        let (_root, main, dir) = forked();
        let auth = name("auth");
        let held = Store::new(dir.clone()).claim_chat().unwrap().unwrap();
        assert!(pull_thread(&main, &auth).unwrap_err().contains("in use"));
        std::mem::drop(held);
        assert!(pull_thread(&main, &name("nope"))
            .unwrap_err()
            .starts_with("no thread nope"));
        merge_thread(&main, &auth, Vec::new, &mut digest("x #auth:0")).unwrap();
        assert!(pull_thread(&main, &auth)
            .unwrap_err()
            .starts_with("thread auth is merged into main and stays read-only"));
        assert_eq!(read_meta(&dir).unwrap().base, 2);
    }
}
