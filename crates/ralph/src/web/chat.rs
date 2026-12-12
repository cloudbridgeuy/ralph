use super::{listen_urls, prepare, prepare_store, Running};
use ralph_core::chat_status::WebCommand;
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
        if command == WebCommand::Usage {
            return writeln!(out, "{}", ralph_core::chat_help::WEB_HELP);
        }
        if !tty {
            return writeln!(out, "Web links require a terminal.");
        }
        if command == WebCommand::ListLan {
            warning(out)?;
            return list_lan(out, super::lan::addresses());
        }
        let WebCommand::Show(access) = command else {
            return Ok(());
        };
        let was_active = self.active();
        self.retain_root(store, thread);
        if was_active && !self.active() {
            return writeln!(
                out,
                "Web stopped because the store changed or a listener failed."
            );
        }
        if let Some(running) = &self.0 {
            if running.access != access {
                return writeln!(
                    out,
                    "Web is already running with a different network scope; use /web stop first."
                );
            }
        }
        if access.lan.is_some() {
            if let Err(error) = warning(out) {
                self.stop();
                return Err(error);
            }
        }
        if self.0.is_none() {
            let started = (|| {
                let root = validated_root(store, thread)?;
                let (root, app, css) =
                    prepare_store(Some(root)).map_err(|_| io::Error::other("store unavailable"))?;
                let prepared = prepare(root, app, css, None, access).map_err(|error| {
                    let message = if error.is::<ralph_api::TailnetError>() {
                        "Tailscale discovery failed."
                    } else if error.is::<super::lan::Unavailable>() {
                        "Selected LAN address is not currently eligible."
                    } else {
                        "Could not bind web listeners or prepare the store."
                    };
                    io::Error::other(message)
                })?;
                Running::start(prepared)
            })();
            match started {
                Ok(running) => self.0 = Some(running),
                Err(error) => return writeln!(out, "Could not start web: {error}"),
            }
        }
        if let Some(running) = &self.0 {
            let mut urls = listen_urls(
                running.bound,
                running.tailnet.as_ref().map(|tail| (tail.ip, &tail.names)),
                running.token.as_str(),
            );
            if let Some(ip) = running.access.lan {
                urls.push(super::listen_url(
                    std::net::SocketAddr::new(ip.into(), running.bound.port()),
                    running.token.as_str(),
                ));
            }
            let result = urls.into_iter().try_for_each(|url| writeln!(out, "{url}"));
            if result.is_err() {
                self.stop();
            }
            result
        } else {
            Ok(())
        }
    }
}

fn list_lan(out: &mut dyn Write, addresses: io::Result<Vec<std::net::Ipv4Addr>>) -> io::Result<()> {
    match addresses {
        Ok(addresses) if !addresses.is_empty() => {
            addresses.iter().try_for_each(|ip| writeln!(out, "{ip}"))
        }
        _ => writeln!(out, "No eligible LAN addresses available."),
    }
}

fn warning(out: &mut dyn Write) -> io::Result<()> {
    writeln!(out, "LAN HTTP is plaintext and exposes the token, cookie and store data to Wi-Fi/LAN observers. Use Tailscale when possible. Links can remain in terminal scrollback, recordings and browser history.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_status::WebAccess;
    #[test]
    fn lan_command_listing_does_not_start_server() {
        let mut web = Web::default();
        let mut out = Vec::new();
        web.command(
            WebCommand::ListLan,
            (Path::new("/nonexistent"), None),
            true,
            &mut out,
        )
        .unwrap();
        assert!(!web.active());
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("plaintext"), "{text}");
        assert!(
            text.contains("No eligible LAN addresses")
                || text
                    .lines()
                    .any(|line| line.parse::<std::net::Ipv4Addr>().is_ok()),
            "{text}"
        );
        assert!(!text.contains("token="));
    }
    #[test]
    fn lan_command_refuses_nonprivate_address() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("config.toml"), "[web]\nport = 0\n").unwrap();
        let mut web = Web::default();
        let mut out = Vec::new();
        web.command(
            WebCommand::Show(WebAccess {
                tailscale: false,
                lan: Some(std::net::Ipv4Addr::new(203, 0, 113, 1)),
            }),
            (root.path(), None),
            true,
            &mut out,
        )
        .unwrap();
        assert!(!web.active());
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("Selected LAN address is not currently eligible."),
            "{text}"
        );
        assert!(!text.contains("token="));
    }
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
        let mut refused = Vec::new();
        slot.command(
            WebCommand::Show(WebAccess {
                tailscale: true,
                lan: None,
            }),
            at,
            true,
            &mut refused,
        )
        .unwrap();
        assert!(String::from_utf8(refused).unwrap().contains("/web stop"));
        assert!(slot.active());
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
    #[test]
    fn chat_web_loopback_auth_and_drop() {
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::time::{Duration, Instant};

        fn request(port: u16, path: &str, host: &str, cookie: &str) -> String {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n").unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        }
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("config.toml"), "[web]\nport = 0\n").unwrap();
        let thread = root.path().join("threads/side");
        std::fs::create_dir_all(&thread).unwrap();
        std::fs::write(thread.join("thread.json"), r#"{"base":0,"created":"t"}"#).unwrap();
        std::fs::write(root.path().join("log.jsonl"), "").unwrap();
        std::fs::write(thread.join("log.jsonl"), "").unwrap();
        let id = ThreadId::parse("side").unwrap();
        let show = WebCommand::Show(WebAccess::default());
        let mut web = Web::default();
        let mut out = Vec::new();
        web.command(show, (&thread, Some(&id)), true, &mut out)
            .unwrap();
        let url = String::from_utf8(out).unwrap();
        let (authority, path) = url
            .trim()
            .strip_prefix("http://")
            .unwrap()
            .split_once('/')
            .unwrap();
        let port: u16 = authority.rsplit_once(':').unwrap().1.parse().unwrap();
        let login = request(port, &format!("/{path}"), authority, "");
        assert!(login.starts_with("HTTP/1.1 302"));
        let cookie = login
            .lines()
            .find_map(|line| {
                line.strip_prefix("Set-Cookie: ")
                    .or_else(|| line.strip_prefix("set-cookie: "))
            })
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        assert!(request(port, "/api/threads", authority, "").starts_with("HTTP/1.1 401"));
        assert!(request(port, "/api/threads", "invalid", cookie).starts_with("HTTP/1.1 403"));
        let threads = request(port, "/api/threads", authority, cookie);
        assert!(threads.starts_with("HTTP/1.1 200"));
        assert!(threads.contains("side"));
        let token = path.strip_prefix("?token=").unwrap();
        let mut dirs = vec![root.path().to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    let contents = std::fs::read(path).unwrap();
                    assert!(!contents
                        .windows(token.len())
                        .any(|window| window == token.as_bytes()));
                    assert!(!contents
                        .windows(url.trim().len())
                        .any(|window| window == url.trim().as_bytes()));
                }
            }
        }
        web.stop();
        let mut next = Vec::new();
        web.command(show, (root.path(), None), true, &mut next)
            .unwrap();
        let next = String::from_utf8(next).unwrap();
        let next_authority = next
            .trim()
            .strip_prefix("http://")
            .unwrap()
            .split('/')
            .next()
            .unwrap();
        let next_port: u16 = next_authority.rsplit_once(':').unwrap().1.parse().unwrap();
        assert!(
            request(next_port, &format!("/{path}"), next_authority, "").starts_with("HTTP/1.1 401")
        );
        drop(web);
        let deadline = Instant::now() + Duration::from_secs(2);
        while TcpListener::bind(("127.0.0.1", next_port)).is_err() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
