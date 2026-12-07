use super::connection::permit_open;
use super::open::settle;
use super::{open_claimed, step, Host};
use crate::chat::thread::{label_in, thread_dir};
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_thread::{fork_of, DropRefused, ThreadId, THREADS_DIR, THREAD_FILE};
use ralph_core::chat_thread_model::build_model_args;
use ralph_core::serve_reopen::{startup, Startup};
use ralph_core::serve_supervisor::Input;
use ralph_server::chat::claim::ChatClaim;
use ralph_server::chat::fork::read_meta;
use ralph_server::chat::memory::Store;
use std::error::Error;
use std::fs;
use std::io;
use std::path::Path;

pub(super) struct Admitted {
    claim: ChatClaim,
    model_args: Vec<String>,
}

pub(super) trait Door {
    fn claim(&self, dir: &Path, id: &ThreadId) -> Result<Option<ChatClaim>, String>;
    fn open(&self, host: &Host, id: &ThreadId, admitted: Admitted) -> Result<(), Box<dyn Error>>;
}

pub(super) struct SessionDoor;

impl Door for SessionDoor {
    fn claim(&self, dir: &Path, id: &ThreadId) -> Result<Option<ChatClaim>, String> {
        match Store::new(dir.to_path_buf()).claim_existing_chat() {
            Ok(Ok(claim)) => Ok(Some(claim)),
            Ok(Err(pid)) => Err(DropRefused::InUse { pid }.line(&label_in(dir, id))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("could not claim it: {e}")),
        }
    }

    fn open(&self, host: &Host, id: &ThreadId, admitted: Admitted) -> Result<(), Box<dyn Error>> {
        open_claimed(host, id, admitted.model_args, admitted.claim)
    }
}

pub(super) fn reopen_threads(
    host: &Host,
    stopping: impl Fn() -> bool,
    door: &impl Door,
) -> Vec<String> {
    if fork_of(&host.store_dir).is_some() {
        return Vec::new();
    }
    let ids = match thread_ids(&host.store_dir) {
        Ok(ids) => ids,
        Err(e) => return vec![format!("ralph serve: could not list threads: {e}")],
    };
    ids.iter()
        .take_while(|_| !stopping())
        .filter_map(|id| {
            let error = reopen(host, id, door).err()?;
            Some(format!(
                "ralph serve: could not reopen thread {id}: {error}"
            ))
        })
        .collect()
}

fn thread_ids(main: &Path) -> io::Result<Vec<ThreadId>> {
    let entries = match fs::read_dir(main.join(THREADS_DIR)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?.collect::<io::Result<Vec<_>>>()?,
    };
    let mut ids: Vec<ThreadId> = entries
        .iter()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| ThreadId::parse(entry.file_name().to_str()?).ok())
        .collect();
    ids.sort();
    Ok(ids)
}

fn reopen(host: &Host, id: &ThreadId, door: &impl Door) -> Result<(), String> {
    let main = &host.store_dir;
    let Some(admitted) = admit(&thread_dir(main, id), id, door)? else {
        return Ok(());
    };
    let key = SessionKey::Thread(id.clone());
    permit_open(&step(&host.supervisor, main, Input::Open(key.clone()))?)?;
    settle(host, key, door.open(host, id, admitted))
}

fn admit(dir: &Path, id: &ThreadId, door: &impl Door) -> Result<Option<Admitted>, String> {
    let shut = || matches!(look(dir), Ok(Startup::StayShut));
    if shut() {
        return Ok(None);
    }
    let claim = match door.claim(dir, id) {
        Ok(Some(claim)) => claim,
        Err(message) if !shut() => return Err(message),
        Ok(None) | Err(_) => return Ok(None),
    };
    match look(dir)? {
        Startup::Reopen { model } => Ok(Some(Admitted {
            claim,
            model_args: build_model_args(model.as_deref()),
        })),
        Startup::StayShut => {
            if !dir.join(THREAD_FILE).exists() {
                claim.discard(dir);
            }
            Ok(None)
        }
    }
}

fn look(dir: &Path) -> Result<Startup, String> {
    match read_meta(dir) {
        Ok(meta) => Ok(startup(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Startup::StayShut),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests;
