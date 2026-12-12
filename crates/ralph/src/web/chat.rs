use super::{listen_urls, prepare, prepare_store, Running};
use ralph_core::chat_status::{WebAccess, WebCommand};
use ralph_core::chat_thread::ThreadId;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(crate) struct Web(Option<Running>);

fn validated_root(store: &Path, thread: Option<&ThreadId>) -> io::Result<PathBuf> {
    let root = match thread {
        None => store.to_path_buf(),
        Some(id) => {
            let (root, found) = ralph_core::chat_thread::fork_of(store)
                .ok_or_else(|| io::Error::other("invalid thread store"))?;
            if &found != id || !ralph_server::chat::memory::thread_exists(&root, id) {
                return Err(io::Error::other("invalid thread store"));
            }
            ralph_core::chat_thread::config_root(store)
        }
    };
    root.canonicalize()
}

impl Web {
    pub(crate) fn active(&self) -> bool {
        self.0.is_some()
    }
    pub(crate) fn stop(&mut self) {
        self.0 = None;
    }
    pub(crate) fn retain_root(&mut self, store: &Path, thread: Option<&ThreadId>) {
        if self.0.as_ref().is_some_and(|running| {
            running.failed() || validated_root(store, thread).ok().as_ref() != Some(&running.store)
        }) {
            self.stop();
        }
    }
    pub(crate) fn command(
        &mut self,
        command: WebCommand,
        (store, thread): (&Path, Option<&ThreadId>),
        tty: bool,
        out: &mut dyn Write,
    ) -> io::Result<()> {
        if matches!(command, WebCommand::Stop) {
            self.stop();
            return writeln!(out, "Web stopped.");
        }
        if matches!(command, WebCommand::Show(access) if access != WebAccess::default())
            && self.active()
        {
            return writeln!(
                out,
                "Web is already running on loopback; use /web stop first."
            );
        }
        if command != WebCommand::Show(WebAccess::default()) {
            return writeln!(out, "{}", ralph_core::chat_help::WEB_HELP);
        }
        if !tty {
            return writeln!(out, "Web links require a terminal.");
        }
        self.retain_root(store, thread);
        if self.0.as_ref().is_some_and(Running::failed) {
            self.stop();
        }
        if self.0.is_none() {
            let started = (|| {
                let root = validated_root(store, thread)?;
                let (root, app, css) =
                    prepare_store(Some(root)).map_err(|_| io::Error::other("store unavailable"))?;
                let prepared = prepare(root, app, css, None, false)
                    .map_err(|_| io::Error::other("could not prepare web"))?;
                Running::start(prepared)
            })();
            match started {
                Ok(running) => self.0 = Some(running),
                Err(_) => return writeln!(out, "Could not start web for this store."),
            }
        }
        if let Some(running) = &self.0 {
            let result = listen_urls(running.bound, None, running.token.as_str())
                .into_iter()
                .try_for_each(|url| writeln!(out, "{url}"));
            if result.is_err() {
                self.stop();
            }
            result
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_web_uses_validated_thread_root() {
        let root = tempfile::tempdir().unwrap();
        let thread = root.path().join("threads/side");
        let id = ThreadId::parse("side").unwrap();
        std::fs::create_dir_all(&thread).unwrap();
        assert!(validated_root(&thread, Some(&id)).is_err());
        std::fs::write(thread.join("thread.json"), r#"{"base":0,"created":"t"}"#).unwrap();
        assert_eq!(
            validated_root(&thread, Some(&id)).unwrap(),
            root.path().canonicalize().unwrap()
        );
        assert!(validated_root(&thread, None).unwrap() == thread.canonicalize().unwrap());
        let other = tempfile::tempdir().unwrap();
        std::fs::rename(root.path().join("threads"), root.path().join("old")).unwrap();
        std::os::unix::fs::symlink(root.path().join("old"), root.path().join("threads")).unwrap();
        assert!(validated_root(&thread, Some(&id)).is_err());
        assert!(validated_root(other.path(), Some(&id)).is_err());
    }
    #[test]
    fn web_reuses_links_and_refuses_scope_change() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("config.toml"), "[web]\nport = 0\n").unwrap();
        let mut slot = Web::default();
        let show = WebCommand::Show(WebAccess::default());
        let at = (root.path(), None);
        let mut first = Vec::new();
        slot.command(show, at, true, &mut first).unwrap();
        assert!(slot.active());
        let mut second = Vec::new();
        slot.command(show, at, true, &mut second).unwrap();
        assert!(first == second && !first.is_empty());
        slot.command(WebCommand::Stop, at, false, &mut Vec::new())
            .unwrap();
        assert!(!slot.active());
    }
    #[test]
    fn web_requires_terminal_and_rolls_back_on_output_failure() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::other("closed"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("config.toml"), "[web]\nport = 0\n").unwrap();
        let mut web = Web::default();
        let show = WebCommand::Show(WebAccess::default());
        web.command(show, (root.path(), None), false, &mut Vec::new())
            .unwrap();
        assert!(!web.active());
        assert!(web
            .command(show, (root.path(), None), true, &mut Broken)
            .is_err());
        assert!(!web.active());
    }
    #[test]
    fn web_survives_valid_thread_and_stops_on_root_change() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let thread = root.path().join("threads/side");
        let id = ThreadId::parse("side").unwrap();
        std::fs::write(root.path().join("config.toml"), "[web]\nport = 0\n").unwrap();
        std::fs::create_dir_all(&thread).unwrap();
        std::fs::write(thread.join("thread.json"), r#"{"base":0,"created":"t"}"#).unwrap();
        let mut web = Web::default();
        let show = WebCommand::Show(WebAccess::default());
        let mut first = Vec::new();
        let mut second = Vec::new();
        web.command(show, (&thread, Some(&id)), true, &mut first)
            .unwrap();
        web.command(show, (root.path(), None), true, &mut second)
            .unwrap();
        assert!(first == second);
        assert!(web.active());
        web.retain_root(other.path(), None);
        assert!(!web.active());
    }
}
