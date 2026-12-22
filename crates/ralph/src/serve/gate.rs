use super::ServeLog;
use crate::cli::ServeArgs;
use crate::web_tailscale::discover;
use ralph_core::serve_access::{
    judge, AuthRefusal, ConnectTarget, DnsName, ListenAddr, RemoteHost, ServeToken, AUTH_LINE_MAX,
    TOKEN_BYTES,
};
use ralph_core::serve_log::{Scope, ServeEvent};
use ralph_server::chat::serve_proto::{encode_frame, ServerMsg};
use ralph_server::chat::serve_stream::ServeStream;
use ralph_server::chat::session::PeerUid;
use ralph_server::wire::store::current_uid;
use std::fs::{self, DirBuilder};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, SocketAddrV4, TcpListener};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const DEFAULT_PORT: u16 = 7419;
const MAX_PENDING: usize = 8;
const AUTH_DEADLINE: Duration = Duration::from_secs(5);
const REFUSED: &str = "ralph serve: token refused";

pub(super) struct Listen {
    pub(super) addr: ListenAddr,
    fqdn: Option<DnsName>,
}

pub(super) fn requested(args: &ServeArgs) -> Result<Option<Listen>, Box<dyn std::error::Error>> {
    if !args.tailscale {
        return Ok(args.listen.map(|addr| Listen { addr, fqdn: None }));
    }
    let tailnet = discover()?;
    let fqdn = tailnet
        .names
        .fqdn
        .and_then(|name| DnsName::parse(&name).ok());
    let addr = ListenAddr::Tailnet(SocketAddrV4::new(tailnet.ip, DEFAULT_PORT));
    Ok(Some(Listen { addr, fqdn }))
}

pub(super) fn targets(listen: &Listen, at: SocketAddr, token: &ServeToken) -> Vec<ConnectTarget> {
    std::iter::once(RemoteHost::Ip(at.ip()))
        .chain(listen.fqdn.clone().map(RemoteHost::Name))
        .map(|host| ConnectTarget::Remote {
            host,
            port: at.port(),
            token: token.clone(),
        })
        .collect()
}

pub(super) struct Handshake {
    stream: ServeStream,
    addr: SocketAddr,
    token_file: Arc<Path>,
    _pending: Arc<()>,
}

pub(super) enum Accepted {
    Local(ServeStream, PeerUid),
    Remote(Handshake),
}

pub(super) struct Admitted {
    pub(super) stream: ServeStream,
    pub(super) peer: PeerUid,
}

pub(super) struct TcpGate {
    listener: TcpListener,
    token_file: Arc<Path>,
    pending: Arc<()>,
}

impl TcpGate {
    pub(super) fn bind(listen: &Listen, token_file: &Path) -> io::Result<(Self, ServeToken)> {
        let token = load_or_create(token_file)?;
        let listener = TcpListener::bind(listen.addr.socket_addr())?;
        listener.set_nonblocking(true)?;
        let token_file = Arc::from(token_file);
        let pending = Arc::default();
        Ok((
            Self {
                listener,
                token_file,
                pending,
            },
            token,
        ))
    }

    pub(super) fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub(super) fn accept(&self) -> io::Result<Option<Accepted>> {
        if Arc::strong_count(&self.pending) > MAX_PENDING {
            return Ok(None);
        }
        match self.listener.accept() {
            Ok((stream, addr)) => {
                stream.set_nonblocking(false)?;
                stream.set_nodelay(true)?;
                Ok(Some(Accepted::Remote(Handshake {
                    stream: stream.into(),
                    addr,
                    token_file: Arc::clone(&self.token_file),
                    _pending: Arc::clone(&self.pending),
                })))
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }
}

pub(super) fn admit(
    accepted: Accepted,
    log: ServeLog,
) -> io::Result<Result<Admitted, AuthRefusal>> {
    let (mut stream, addr, token_file) = match accepted {
        Accepted::Local(stream, peer) => return Ok(Ok(Admitted { stream, peer })),
        Accepted::Remote(shake) => (shake.stream, shake.addr, shake.token_file),
    };
    let line = read_auth_line(&mut stream);
    let expected = read_token(&token_file)?;
    stream.set_read_timeout(None)?;
    match judge(&expected, &line) {
        Ok(()) => {
            log.emit(Scope::Serve, ServeEvent::Admitted(addr));
            let peer = PeerUid(current_uid());
            Ok(Ok(Admitted { stream, peer }))
        }
        Err(refusal) => {
            log.emit(Scope::Serve, ServeEvent::Refused(addr, refusal));
            let message = REFUSED.to_string();
            stream.write_all(encode_frame(0, &ServerMsg::Error { message }).as_bytes())?;
            Ok(Err(refusal))
        }
    }
}

fn read_auth_line(stream: &mut ServeStream) -> String {
    let deadline = Instant::now() + AUTH_DEADLINE;
    let mut line = Vec::new();
    let mut byte = [0];
    while line.len() <= AUTH_LINE_MAX && !line.ends_with(b"\n") {
        let left = deadline.saturating_duration_since(Instant::now());
        match stream
            .set_read_timeout(Some(left))
            .and_then(|()| stream.read(&mut byte))
        {
            Ok(1) => line.push(byte[0]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&line).into_owned()
}

fn fresh() -> io::Result<ServeToken> {
    let mut bytes = [0; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(ServeToken::from_bytes(bytes))
}

fn write_atomic(path: &Path, token: &ServeToken) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let mut temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o600))
        .tempfile_in(dir)?;
    temp.write_all(token.to_hex().as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist(path).map(drop).map_err(|e| e.error)
}

fn read_token(path: &Path) -> io::Result<ServeToken> {
    ServeToken::parse(fs::read_to_string(path)?.trim())
        .map_err(|e| io::Error::new(ErrorKind::InvalidData, format!("{}: {e}", path.display())))
}

pub(super) fn load_or_create(path: &Path) -> io::Result<ServeToken> {
    match read_token(path) {
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::InvalidData) => rotate(path),
        read => read,
    }
}

pub(super) fn rotate(path: &Path) -> io::Result<ServeToken> {
    let token = fresh()?;
    write_atomic(path, &token)?;
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::serve_access::{auth_line, TOKEN_BYTES};
    use ralph_server::chat::serve_proto::{encode_frame, ServerMsg};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    fn handshake(token_file: &Path, line: &str) -> (Accepted, UnixStream) {
        let (server, mut client) = UnixStream::pair().unwrap();
        client.write_all(line.as_bytes()).unwrap();
        let addr = SocketAddr::from(([100, 64, 0, 1], DEFAULT_PORT));
        let shake = Handshake {
            stream: server.into(),
            addr,
            token_file: Arc::from(token_file),
            _pending: Arc::default(),
        };
        (Accepted::Remote(shake), client)
    }

    #[test]
    fn a_token_file_torn_by_a_crash_gets_a_fresh_token() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("serve-k.token");
        for torn in ["", "ab12"] {
            fs::write(&file, torn).unwrap();
            let made = load_or_create(&file);
            assert!(made.is_ok(), "{torn:?}: {made:?}");
            assert_eq!(read_token(&file).ok(), made.ok());
        }
        let kept = read_token(&file).ok();
        assert_eq!(load_or_create(&file).ok(), kept);
    }

    #[test]
    fn admit_refuses_wrong_token_with_error_frame() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("run").join("serve-k.token");
        let token = load_or_create(&file).unwrap();
        let wrong = ServeToken::from_bytes([7; TOKEN_BYTES]);
        let (accepted, client) = handshake(&file, &auth_line(&wrong));
        assert!(matches!(
            admit(accepted, ServeLog::new(crate::cli::LogDetail::Events)).unwrap(),
            Err(AuthRefusal::WrongToken)
        ));
        let mut reply = String::new();
        BufReader::new(client).read_line(&mut reply).unwrap();
        let message = REFUSED.to_string();
        assert_eq!(reply, encode_frame(0, &ServerMsg::Error { message }));
        let (accepted, _client) = handshake(&file, &auth_line(&token));
        let admitted = admit(accepted, ServeLog::new(crate::cli::LogDetail::Events))
            .unwrap()
            .unwrap();
        assert_eq!(admitted.peer, PeerUid(current_uid()));
        assert_eq!(rotate(&file).unwrap(), load_or_create(&file).unwrap());
        let (accepted, _client) = handshake(&file, &auth_line(&token));
        assert!(matches!(
            admit(accepted, ServeLog::new(crate::cli::LogDetail::Events)).unwrap(),
            Err(AuthRefusal::WrongToken)
        ));
    }
}
