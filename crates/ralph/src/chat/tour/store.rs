use super::{source, TourError};
use crate::atomic_file::write_atomic;
use ralph_core::tour::saved::{digest, ChatOrigin, Metadata, Title, TourId, Version};
use ralph_core::tour::CheckedBundle;
use ralph_core::worker::WorkerId;
use ralph_server::private_file::check_path;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const META_LIMIT: usize = 64 * 1024;
const DATA_LIMIT: usize = 8 * 1024 * 1024;
const FILES: [&str; 3] = ["bundle.json", "notices.json", "meta.json"];

pub(crate) const RETENTION: &str =
    "Tours keep a private local copy of the story and source code until you delete it.";

pub(crate) enum Publication {
    Saved(TourId),
    NotSaved(io::Error),
    Uncertain(io::Error),
}

impl Publication {
    pub(crate) fn message(&self) -> String {
        match self {
            Self::Saved(id) => format!("Saved locally · /tour open {id}"),
            Self::NotSaved(e) => format!("Not saved: {e}. Quitting may lose the only copy."),
            Self::Uncertain(e) => format!("Save uncertain: {e}. Quitting may lose the only copy."),
        }
    }
}

fn unsafe_path() -> io::Error {
    io::Error::other("Unsafe tour store path or permissions")
}

fn private(file: &File) -> io::Result<()> {
    let m = file.metadata()?;
    if !source::owned(&m) || !m.is_file() || m.nlink() != 1 || m.mode() & 0o7777 != 0o600 {
        return Err(unsafe_path());
    }
    Ok(())
}

fn directory(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    if !source::owned(&m) || m.mode() & 0o7777 != 0o700 {
        return Err(unsafe_path());
    }
    Ok(file)
}

fn ensure(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(unsafe_path());
    }
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() && source::owned(&m) => Ok(()),
        Ok(_) => Err(unsafe_path()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let parent = path.parent().ok_or_else(unsafe_path)?;
            if !parent.exists() {
                ensure(parent)?
            }
            match fs::DirBuilder::new().mode(0o700).create(path) {
                Ok(()) => File::open(parent)?.sync_all(),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => ensure(path),
                Err(e) => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

fn children(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let parent = directory(dir)?;
    fs::read_dir(dir)?
        .map(|entry| {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().ok_or_else(unsafe_path)?;
            let temporary = name.strip_prefix(".tmp").is_some_and(|suffix| {
                suffix.len() == 6 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
            });
            if !FILES.contains(&name) && !temporary {
                return Err(unsafe_path());
            }
            check_path(&entry.path())?;
            private(&source::open_child(&parent, name, false)?)?;
            Ok(entry.path())
        })
        .collect()
}

#[cfg(test)]
type Checkpoint = Box<dyn Fn(&str) -> io::Result<()> + Send + Sync>;

pub(crate) struct Store {
    root: PathBuf,
    #[cfg(test)]
    checkpoint: Checkpoint,
}

impl Store {
    pub(crate) fn new(config: &Path) -> Self {
        Self {
            root: config.join("tours"),
            #[cfg(test)]
            checkpoint: Box::new(|_| Ok(())),
        }
    }

    fn step(&self, _step: &str) -> io::Result<()> {
        #[cfg(test)]
        (self.checkpoint)(_step)?;
        Ok(())
    }

    fn locked(&self) -> io::Result<File> {
        ensure(self.root.parent().ok_or_else(unsafe_path)?)?;
        ensure(&self.root)?;
        let root = directory(&self.root)?;
        let path = self.root.join(".lock");
        check_path(&path)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        private(&lock)?;
        lock.lock()?;
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .and_then(|name| {
                    name.strip_prefix(".stage-")
                        .or_else(|| name.strip_prefix(".delete-"))
                })
                .is_some_and(|id| TourId::parse(id).is_ok())
            {
                let path = entry.path();
                let Ok(files) = children(&path) else { continue };
                root.sync_all()?;
                for file in files {
                    fs::remove_file(file)?;
                }
                fs::remove_dir(path)?;
                root.sync_all()?;
            }
        }
        Ok(lock)
    }

    fn probe(&self) -> io::Result<()> {
        let _lock = self.locked()?;
        let probe = tempfile::NamedTempFile::new_in(&self.root)?;
        private(probe.as_file())?;
        probe.as_file().sync_all()?;
        probe.close()?;
        directory(&self.root)?.sync_all()
    }
}

pub(crate) struct Recording {
    store: Store,
    worker: WorkerId,
    origin: ChatOrigin,
}

fn title(checked: &CheckedBundle, notices: &[String]) -> Result<Title, String> {
    if notices
        .iter()
        .any(|n| n.trim().is_empty() || n.chars().any(char::is_control))
    {
        return Err("Invalid tour notices".into());
    }
    checked.saved_title(|f| source::excluded(&f.path, f.before.as_deref(), f.after.as_deref()))
}

impl Recording {
    pub(crate) fn prepare(
        store: Store,
        worker: &WorkerId,
        origin: ChatOrigin,
    ) -> Result<Self, String> {
        if serde_json::to_vec(&(worker, &origin))
            .map_err(|_| "Invalid tour origin")?
            .len()
            + 1024
            > META_LIMIT
        {
            return Err("Tour metadata too large".into());
        }
        store
            .probe()
            .map_err(|e| format!("Cannot save tours on this machine: {e}"))?;
        Ok(Self {
            store,
            worker: worker.clone(),
            origin,
        })
    }

    pub(crate) fn finish(
        self,
        checked: &CheckedBundle,
        notices: &[String],
        report: impl FnOnce(&Publication),
        play: impl FnOnce(&Publication) -> Result<(), TourError>,
    ) -> Result<(), TourError> {
        let title = title(checked, notices)?;
        let encoded = serde_json::to_vec(notices).map_err(|_| "Invalid tour notices".to_owned())?;
        if encoded.len() > DATA_LIMIT {
            return Err("Tour notices too large".into());
        }
        let status = self
            .publish(title, checked.encode().as_bytes(), &encoded)
            .unwrap_or_else(Publication::NotSaved);
        report(&status);
        play(&status).map_err(|error| match error {
            TourError::Failed(reason) => {
                TourError::Failed(format!("{reason}. {}", status.message()))
            }
            other => other,
        })
    }

    fn publish(self, title: Title, bundle: &[u8], notices: &[u8]) -> io::Result<Publication> {
        let store = self.store;
        let _lock = store.locked()?;
        let root = directory(&store.root)?;
        let id = loop {
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(io::Error::other)?;
            let id = TourId(bytes);
            match fs::symlink_metadata(store.root.join(id.to_string())) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => break id,
                Err(e) => return Err(e),
                Ok(_) => continue,
            }
        };
        let meta = Metadata {
            version: Version::Original,
            id,
            created: chrono::Utc::now(),
            worker: self.worker,
            origin: self.origin,
            title,
            digest: digest(bundle, notices),
        };
        let bytes = serde_json::to_vec(&meta)?;
        if bytes.len() > META_LIMIT {
            return Err(io::Error::other("Tour metadata too large"));
        }
        let stage = store.root.join(format!(".stage-{id}"));
        fs::DirBuilder::new().mode(0o700).create(&stage)?;
        let staged = directory(&stage)?;
        for (name, content) in FILES.into_iter().zip([bundle, notices, &bytes]) {
            write_atomic(&stage, &stage.join(name), content)?;
            store.step(name)?;
        }
        store.step("stage-sync")?;
        staged.sync_all()?;
        store.step("publish")?;
        fs::rename(stage, store.root.join(id.to_string()))?;
        if let Err(error) = store.step("root-sync").and_then(|()| root.sync_all()) {
            return Ok(Publication::Uncertain(error));
        }
        store.step("published")?;
        Ok(Publication::Saved(id))
    }
}

#[cfg(test)]
mod tests;
