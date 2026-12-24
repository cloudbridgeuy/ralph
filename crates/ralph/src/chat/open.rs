use crate::cli::{OpenArgs, OpenCompletion, OpenCompletionArgs};
use ralph_core::chat_memory::parse_lease;
use ralph_core::chat_open::{folder, plan, select, Checkout, EditorCommand, Launch, Session};
use ralph_core::chat_thread::{Accepts, RowState, ThreadRef};
use ralph_core::serve::ServeMode;
use ralph_core::worker::{
    decode_spawn_record, spawn_record_path, HandoffFiles, HarnessId, OpencodeRecord, SessionRecord,
    WorkerId,
};
use ralph_server::chat::thread::{find, rows, thread_dir};
use ralph_server::config::AppConfig;
use ralph_server::workers::running_workers;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Debug, thiserror::Error)]
#[error("No chat store at {}. Pass --store <DIR>. {source}", .path.display())]
struct StoreReadError {
    path: PathBuf,
    source: io::Error,
}

#[derive(Debug, thiserror::Error)]
#[error("Cannot open checkout {}: {source}", .path.display())]
struct CheckoutReadError {
    path: PathBuf,
    source: io::Error,
}

fn validate_store(store: &Path) -> Result<()> {
    let check = || -> io::Result<()> {
        let lease = fs::read_to_string(store.join("CHAT"))?;
        parse_lease(&lease)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid CHAT lease"))?;
        Ok(())
    };
    check().map_err(|source| {
        StoreReadError {
            path: store.to_path_buf(),
            source,
        }
        .into()
    })
}

fn scoped_store(main: &Path, thread: Option<&ThreadRef>) -> Result<PathBuf> {
    match thread {
        Some(name) => Ok(thread_dir(main, &find(main, name, Accepts::OPEN)?)),
        None => Ok(main.to_path_buf()),
    }
}

fn checkout_for_worker(store: &Path, id: &WorkerId) -> Result<Checkout> {
    let rows = running_workers(store);
    let worker = select(id, &rows)?;
    let spawn = fs::read_to_string(spawn_record_path(store, id.as_str()))?;
    let spawn = decode_spawn_record(&spawn).ok_or("invalid spawn record")?;
    let files = match worker.kind {
        HarnessId::Claude => HandoffFiles::claude(store, id.as_str()),
        HarnessId::Codex => HandoffFiles::codex(store, id.as_str()),
        HarnessId::Cursor => HandoffFiles::cursor(store, id.as_str()),
        HarnessId::Agy => HandoffFiles::agy(store, id.as_str()),
        HarnessId::Opencode => HandoffFiles::opencode(store, id.as_str()),
    };
    let raw = fs::read_to_string(files.session).map_err(|e| format!("session not ready: {e}"))?;
    let checkout = if worker.kind == HarnessId::Opencode {
        let session = OpencodeRecord::parse(&raw).ok_or("invalid session record")?;
        folder(store, worker, &spawn, Session::Opencode(&session))?
    } else {
        let mut session = SessionRecord::parse(&raw).ok_or("invalid session record")?;
        if let Some(owner) = session.store.as_mut() {
            *owner = owner.canonicalize()?;
        }
        folder(store, worker, &spawn, Session::Standard(&session))?
    };
    let path = checkout.as_path();
    path.canonicalize()
        .and_then(fs::read_dir)
        .map_err(|source| CheckoutReadError {
            path: path.to_path_buf(),
            source,
        })?;
    Ok(checkout)
}

fn main_store(flag: Option<&Path>) -> Result<PathBuf> {
    let store = crate::serve::resolve_requested_store(flag, ServeMode::Utility)?;
    validate_store(&store)?;
    Ok(fs::canonicalize(store)?)
}

pub(crate) fn complete(args: OpenCompletionArgs) -> Result<()> {
    let main = main_store(args.store.as_deref())?;
    let mut names: Vec<String> = match args.kind {
        OpenCompletion::Threads => rows(&main)
            .into_iter()
            .filter(|row| row.state == RowState::Open)
            .map(|row| row.id.to_string())
            .collect(),
        OpenCompletion::Workers => {
            let store = scoped_store(&main, args.thread.as_ref())?;
            let listed = running_workers(&store);
            ralph_core::chat_status::live_ids(&listed)
                .into_iter()
                .filter(|id| select(id, &listed).is_ok())
                .map(|id| id.to_string())
                .collect()
        }
    };
    names.sort();
    names.dedup();
    for name in names {
        println!("{name}");
    }
    Ok(())
}

pub(crate) fn run(args: OpenArgs) -> Result<()> {
    let store = main_store(args.store.as_deref())?;
    let store = scoped_store(&store, args.thread.as_ref())?;
    let checkout = checkout_for_worker(&store, &args.id)?;
    ralph_server::config::set_store_layer(&store);
    let config = AppConfig::load()?;
    launch(checkout, &config.chat)
}

pub(super) fn chat(
    store: &Path,
    id: &WorkerId,
    config: &ralph_server::config::ChatSection,
) -> Result<()> {
    let store = fs::canonicalize(store)?;
    launch(checkout_for_worker(&store, id)?, config)
}

fn launch(checkout: Checkout, config: &ralph_server::config::ChatSection) -> Result<()> {
    let visual = std::env::var("VISUAL").ok();
    let editor = std::env::var("EDITOR").ok();
    let (argv, warnings) =
        super::config::open_editor_command(config, visual.as_deref(), editor.as_deref());
    for warning in warnings {
        ralph_server::warn::warn(warning);
    }
    let editor = EditorCommand::parse(&argv)?;
    let rex = super::rex_block(|name| std::env::var(name).ok());
    let launch = plan(checkout, editor, rex);
    let (exe, argv) = launch.argv();
    match &launch {
        Launch::Tab(..) => {
            super::rex::run("run", &argv).map_err(io::Error::other)?;
        }
        Launch::Here(checkout, _) => {
            let mut command = Command::new(exe);
            command.args(argv).current_dir(checkout.as_path());
            super::editor::wait_for_editor(&mut command)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_thread::{ThreadId, THREAD_FILE};

    fn owner(store: &Path) {
        let path = HandoffFiles::opencode(store, "A").owner;
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
        let spawn = spawn_record_path(store, "A");
        fs::create_dir_all(spawn.parent().unwrap()).unwrap();
        fs::write(spawn, r#"{"harness":"opencode"}"#).unwrap();
    }
    #[test]
    fn a_missing_default_store_names_the_path_and_flag_and_creates_nothing() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join(".ralph");
        let error = validate_store(&store).unwrap_err().to_string();
        assert!(error.contains(&store.display().to_string()) && error.contains("--store"));
        assert!(!store.exists());
    }
    #[test]
    fn open_rejects_an_unrelated_directory_without_creating_files() {
        let root = tempfile::tempdir().unwrap();
        assert!(validate_store(root.path()).is_err());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
    #[test]
    fn open_uses_the_named_thread_when_main_has_the_same_id() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path();
        let thread = thread_dir(main, &ThreadId::parse("auth").unwrap());
        fs::create_dir_all(&thread).unwrap();
        fs::write(thread.join(THREAD_FILE), r#"{"base":1,"created":"now"}"#).unwrap();
        owner(main);
        owner(&thread);
        let name = ThreadRef::parse("auth").unwrap();
        assert_eq!(scoped_store(main, Some(&name)).unwrap(), thread);
    }
    #[test]
    fn a_missing_or_conflicting_session_never_opens_a_fallback() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path();
        owner(store);
        let error = checkout_for_worker(store, &WorkerId::parse("A").unwrap()).unwrap_err();
        assert!(error.to_string().contains("session"));
    }
    fn assert_checkout_error(file: bool) {
        let root = tempfile::tempdir().unwrap();
        let store = root.path();
        owner(store);
        let files = HandoffFiles::opencode(store, "A");
        fs::create_dir_all(files.session.parent().unwrap()).unwrap();
        let path = store.join(if file { "file" } else { "missing" });
        if file {
            fs::write(&path, "").unwrap();
        }
        let record =
            serde_json::json!({"session_id":"ses_one", "cwd":path, "inbox":"/i", "model":"p/m"});
        fs::write(&files.session, record.to_string()).unwrap();
        let cause = fs::read_dir(&path).unwrap_err().to_string();
        let error = checkout_for_worker(store, &WorkerId::parse("A").unwrap())
            .unwrap_err()
            .to_string();
        assert!(error.contains(&path.display().to_string()), "{error}");
        assert!(error.contains(&cause), "{error}");
    }
    #[test]
    fn missing_checkout_names_path_and_os_cause() {
        assert_checkout_error(false);
    }
    #[test]
    fn file_checkout_names_path_and_os_cause() {
        assert_checkout_error(true);
    }
}
