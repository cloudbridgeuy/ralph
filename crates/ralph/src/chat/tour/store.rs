use super::{source, TourError};
use crate::atomic_file::write_atomic;
use ralph_core::tour::command::Filter;
use ralph_core::tour::saved::{digest, ChatOrigin, Description, Metadata, Title, TourId, Version};
use ralph_core::tour::CheckedBundle;
use ralph_core::worker::WorkerId;
use ralph_server::private_file::check_path;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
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
    #[cfg(test)]
    candidate: Option<TourId>,
}

impl Store {
    pub(crate) fn new(config: &Path) -> Self {
        Self {
            root: config.join("tours"),
            #[cfg(test)]
            checkpoint: Box::new(|_| Ok(())),
            #[cfg(test)]
            candidate: None,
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

fn summary(checked: &CheckedBundle, notices: &[String]) -> Result<(Title, Description), String> {
    if notices
        .iter()
        .any(|n| n.trim().is_empty() || n.chars().any(char::is_control))
    {
        return Err("Invalid tour notices".into());
    }
    checked.summary(|f| source::excluded(&f.path, f.before.as_deref(), f.after.as_deref()))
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
            + 2048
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
        let summary = summary(checked, notices)?;
        let encoded = serde_json::to_vec(notices).map_err(|_| "Invalid tour notices".to_owned())?;
        if encoded.len() > DATA_LIMIT {
            return Err("Tour notices too large".into());
        }
        let status = self
            .publish(summary, checked.encode().as_bytes(), &encoded)
            .unwrap_or_else(Publication::NotSaved);
        report(&status);
        play(&status).map_err(|error| match error {
            TourError::Failed(reason) => {
                TourError::Failed(format!("{reason}. {}", status.message()))
            }
            other => other,
        })
    }

    fn publish(
        self,
        (title, description): (Title, Description),
        bundle: &[u8],
        notices: &[u8],
    ) -> io::Result<Publication> {
        let store = self.store;
        let _lock = store.locked()?;
        let root = directory(&store.root)?;
        #[cfg(test)]
        let mut candidate = store.candidate;
        let id = loop {
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(io::Error::other)?;
            let id = TourId(bytes);
            #[cfg(test)]
            let id = candidate.take().unwrap_or(id);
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
            description,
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

fn damaged() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Damaged saved tour")
}

fn read(dir: &File, name: &str, limit: usize) -> io::Result<Vec<u8>> {
    let file = source::open_child(dir, name, false)?;
    private(&file)?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(damaged());
    }
    Ok(bytes)
}

fn metadata(dir: &File, id: TourId) -> io::Result<Metadata> {
    let bytes = read(dir, "meta.json", META_LIMIT)?;
    let raw: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| damaged())?;
    if raw.get("version").is_some_and(|v| v != "1") {
        return Err(io::Error::other(
            "Unknown saved tour version. Upgrade ralph to read it",
        ));
    }
    let meta: Metadata = serde_json::from_slice(&bytes).map_err(|_| damaged())?;
    if !meta.valid_for(id) {
        return Err(damaged());
    }
    Ok(meta)
}

fn inspect(path: &Path, id: TourId) -> io::Result<(File, Metadata, u64)> {
    let dir = directory(path)?;
    let meta = metadata(&dir, id)?;
    let mut size = 0;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|s| FILES.contains(&s))
        {
            return Err(unsafe_path());
        }
    }
    for name in FILES {
        let file = source::open_child(&dir, name, false)?;
        private(&file)?;
        let len = file.metadata()?.len();
        if len > DATA_LIMIT as u64 {
            return Err(damaged());
        }
        size += len;
    }
    Ok((dir, meta, size))
}

impl Store {
    fn entries(&self) -> io::Result<Vec<TourId>> {
        let mut ids = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            if let Some(id) = entry?
                .file_name()
                .to_str()
                .and_then(|s| TourId::parse(s).ok())
            {
                ids.push(id)
            }
        }
        ids.sort();
        Ok(ids)
    }

    pub(crate) fn ids(&self) -> io::Result<Vec<TourId>> {
        let _lock = self.locked()?;
        self.entries()
    }

    pub(crate) fn workers(&self) -> io::Result<Vec<WorkerId>> {
        let _lock = self.locked()?;
        Ok(self
            .entries()?
            .into_iter()
            .filter_map(|id| {
                let dir = directory(&self.root.join(id.to_string())).ok()?;
                Some(metadata(&dir, id).ok()?.worker)
            })
            .collect())
    }

    pub(super) fn list(&self, width: usize, filter: &Filter) -> io::Result<String> {
        let _lock = self.locked()?;
        let mut rows = Vec::new();
        for id in self.entries()? {
            let path = self.root.join(id.to_string());
            match inspect(&path, id) {
                Ok((_, meta, bytes)) if meta.matches(filter) => {
                    rows.push((Some(meta.created), id, meta.row(bytes, width)))
                }
                Err(e) if *filter == Filter::All => {
                    rows.push((None, id, format!("{id}\n  {e} · {}", path.display())))
                }
                _ => {}
            }
        }
        rows.sort_by_key(|(date, id, _)| (std::cmp::Reverse(*date), *id));
        if rows.is_empty() {
            return Ok(match filter {
                Filter::All => "No saved tours on this machine".into(),
                Filter::Worker(worker) => {
                    format!("No saved tours for worker {worker} on this machine")
                }
                Filter::Search(_) => "No saved tours match those words".into(),
            });
        }
        Ok(rows
            .into_iter()
            .map(|(_, _, row)| row)
            .collect::<Vec<_>>()
            .join("\n\n"))
    }

    pub(super) fn open(&self, id: TourId) -> io::Result<(CheckedBundle, Vec<String>)> {
        let (meta, bundle, notices) = {
            let _lock = self.locked()?;
            self.step("open")?;
            let (dir, meta, _) = inspect(&self.root.join(id.to_string()), id)?;
            (
                meta,
                read(&dir, "bundle.json", DATA_LIMIT)?,
                read(&dir, "notices.json", DATA_LIMIT)?,
            )
        };
        if meta.digest != digest(&bundle, &notices) {
            return Err(damaged());
        }
        let bundle = CheckedBundle::decode(std::str::from_utf8(&bundle).map_err(|_| damaged())?)
            .map_err(|_| damaged())?;
        let notices: Vec<String> = serde_json::from_slice(&notices).map_err(|_| damaged())?;
        if summary(&bundle, &notices).map_err(|_| damaged())? != (meta.title, meta.description) {
            return Err(damaged());
        }
        Ok((bundle, notices))
    }

    pub(super) fn delete(&self, id: TourId) -> io::Result<()> {
        let _lock = self.locked()?;
        self.step("delete")?;
        let root = directory(&self.root)?;
        let path = self.root.join(id.to_string());
        let dir = directory(&path)?;
        if let Err(error) = metadata(&dir, id) {
            if !matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::NotFound
            ) {
                return Err(error);
            }
        }
        let items = children(&path)?;
        if items.iter().any(|p| {
            !p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| FILES.contains(&s))
        }) {
            return Err(unsafe_path());
        }
        let removed = self.root.join(format!(".delete-{id}"));
        fs::rename(path, &removed)?;
        self.step("renamed")?;
        root.sync_all()?;
        self.step("delete-sync")?;
        for file in children(&removed)? {
            fs::remove_file(file)?;
            self.step("unlinked")?;
        }
        fs::remove_dir(&removed)?;
        self.step("removed")?;
        root.sync_all()?;
        self.step("clean")
    }
}

#[cfg(test)]
mod tests;
