use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::PathBuf;

pub const TOKEN_BYTES: usize = 32;
pub const AUTH_LINE_MAX: usize = 96;
const AUTH_PREFIX: &str = "ralph-auth ";
const SCHEME: &str = "ralph://";
const TOKEN_QUERY: &str = "?token=";
const MASK: &str = "…";

#[derive(Clone, PartialEq, Eq)]
pub struct ServeToken([u8; TOKEN_BYTES]);

impl fmt::Debug for ServeToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ServeToken(..)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadToken;

impl fmt::Display for BadToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a serve token is {} lowercase hex characters",
            2 * TOKEN_BYTES
        )
    }
}

impl ServeToken {
    pub fn from_bytes(bytes: [u8; TOKEN_BYTES]) -> Self {
        Self(bytes)
    }

    pub fn parse(hex: &str) -> Result<Self, BadToken> {
        if hex.len() != 2 * TOKEN_BYTES
            || !hex.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(BadToken);
        }
        let mut bytes = [0u8; TOKEN_BYTES];
        for (byte, at) in bytes.iter_mut().zip((0..hex.len()).step_by(2)) {
            *byte = u8::from_str_radix(&hex[at..at + 2], 16).map_err(|_| BadToken)?;
        }
        Ok(Self(bytes))
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    pub fn admits(&self, offered: &ServeToken) -> bool {
        self.0
            .iter()
            .zip(offered.0.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthRefusal {
    Malformed,
    WrongToken,
}

pub fn auth_line(token: &ServeToken) -> String {
    format!("{AUTH_PREFIX}{}\n", token.to_hex())
}

pub fn judge(expected: &ServeToken, line: &str) -> Result<(), AuthRefusal> {
    if line.len() > AUTH_LINE_MAX {
        return Err(AuthRefusal::Malformed);
    }
    let offered = line
        .strip_suffix('\n')
        .and_then(|line| line.strip_prefix(AUTH_PREFIX))
        .and_then(|hex| ServeToken::parse(hex).ok())
        .ok_or(AuthRefusal::Malformed)?;
    if expected.admits(&offered) {
        Ok(())
    } else {
        Err(AuthRefusal::WrongToken)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsName(String);

impl DnsName {
    pub fn parse(text: &str) -> Result<Self, TargetError> {
        let name = text.strip_suffix('.').unwrap_or(text).to_ascii_lowercase();
        let label_ok = |label: &str| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        };
        if name.is_empty() || name.len() > 253 || !name.split('.').all(label_ok) {
            return Err(TargetError::Address(text.to_string()));
        }
        Ok(Self(name))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteHost {
    Ip(IpAddr),
    Name(DnsName),
}

impl RemoteHost {
    fn parse(text: &str) -> Result<Self, TargetError> {
        text.parse::<Ipv4Addr>()
            .map(|ip| Self::Ip(IpAddr::V4(ip)))
            .or_else(|_| DnsName::parse(text).map(Self::Name))
    }
}

impl serde::Serialize for RemoteHost {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for RemoteHost {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let host = <String as serde::Deserialize>::deserialize(deserializer)?;
        Self::parse(&host).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for RemoteHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ip(ip) => write!(f, "{ip}"),
            Self::Name(name) => f.write_str(&name.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetError {
    NotATarget(String),
    MissingToken,
    Token(BadToken),
    Address(String),
}

impl fmt::Display for TargetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotATarget(text) => write!(f, "{text:?}: give a socket path or a ralph:// URL"),
            Self::MissingToken => write!(f, "a ralph:// URL needs {TOKEN_QUERY}<hex>"),
            Self::Token(error) => write!(f, "{error}"),
            Self::Address(text) => write!(f, "{text}: give IPV4:PORT or NAME:PORT, port 1-65535"),
        }
    }
}

impl std::error::Error for TargetError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectTarget {
    Socket(PathBuf),
    Remote {
        host: RemoteHost,
        port: u16,
        token: ServeToken,
    },
}

impl ConnectTarget {
    pub fn parse(arg: &str) -> Result<Self, TargetError> {
        let Some(rest) = arg.strip_prefix(SCHEME) else {
            if arg.is_empty() || arg.contains("://") {
                return Err(TargetError::NotATarget(arg.to_string()));
            }
            return Ok(Self::Socket(PathBuf::from(arg)));
        };
        let (authority, hex) = rest
            .split_once(TOKEN_QUERY)
            .ok_or(TargetError::MissingToken)?;
        let authority = authority.strip_suffix('/').unwrap_or(authority);
        let bad = || TargetError::Address(authority.to_string());
        let (host, port) = authority.rsplit_once(':').ok_or_else(bad)?;
        let port = port
            .parse()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(bad)?;
        Ok(Self::Remote {
            host: RemoteHost::parse(host)?,
            port,
            token: ServeToken::parse(hex).map_err(TargetError::Token)?,
        })
    }

    pub fn url(&self) -> String {
        match self {
            Self::Remote { token, .. } => self.to_string().replace(MASK, &token.to_hex()),
            Self::Socket(_) => self.to_string(),
        }
    }
}

impl fmt::Display for ConnectTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Socket(path) => write!(f, "{}", path.display()),
            Self::Remote { host, port, .. } => {
                write!(f, "{SCHEME}{host}:{port}/{TOKEN_QUERY}{MASK}")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenAddr {
    Tailnet(SocketAddrV4),
    Loopback(SocketAddr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListenRefusal {
    Unspecified(SocketAddr),
    OutsideTailnet(IpAddr),
}

impl fmt::Display for ListenRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unspecified(addr) => write!(f, "refusing {addr}: name one tailnet address"),
            Self::OutsideTailnet(ip) => write!(f, "refusing {ip}: not tailnet or loopback"),
        }
    }
}

impl std::error::Error for ListenRefusal {}

impl ListenAddr {
    pub fn socket_addr(&self) -> SocketAddr {
        match self {
            Self::Tailnet(addr) => SocketAddr::V4(*addr),
            Self::Loopback(addr) => *addr,
        }
    }
}

pub fn check_listen(addr: SocketAddr) -> Result<ListenAddr, ListenRefusal> {
    match addr {
        _ if addr.ip().is_unspecified() => Err(ListenRefusal::Unspecified(addr)),
        _ if addr.ip().is_loopback() => Ok(ListenAddr::Loopback(addr)),
        SocketAddr::V4(v4) if in_tailnet_range(*v4.ip()) => Ok(ListenAddr::Tailnet(v4)),
        _ => Err(ListenRefusal::OutsideTailnet(addr.ip())),
    }
}

pub fn in_tailnet_range(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 100 && (octets[1] & 0xC0) == 64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(byte: u8) -> ServeToken {
        ServeToken::from_bytes([byte; TOKEN_BYTES])
    }

    fn addr(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[test]
    fn serve_token_admits_only_the_same_bytes() {
        let mut other = [7u8; TOKEN_BYTES];
        other[TOKEN_BYTES - 1] = 8;
        assert!(token(7).admits(&token(7)));
        assert!(!token(7).admits(&ServeToken::from_bytes(other)));
        let hex = token(0xab).to_hex();
        assert_eq!(hex.len(), 2 * TOKEN_BYTES);
        assert_eq!(ServeToken::parse(&hex), Ok(token(0xab)));
        assert_eq!(ServeToken::parse("abc"), Err(BadToken));
        assert_eq!(ServeToken::parse(&hex.to_uppercase()), Err(BadToken));
        assert_eq!(format!("{:?}", token(1)), "ServeToken(..)");
    }

    #[test]
    fn auth_line_round_trips() {
        let line = auth_line(&token(3));
        assert!(line.ends_with('\n'));
        assert!(line.len() <= AUTH_LINE_MAX);
        assert_eq!(judge(&token(3), &line), Ok(()));
        assert_eq!(judge(&token(4), &line), Err(AuthRefusal::WrongToken));
    }

    #[test]
    fn auth_line_over_the_cap_is_malformed() {
        let long = format!("{}\n", "a".repeat(AUTH_LINE_MAX));
        assert_eq!(judge(&token(3), &long), Err(AuthRefusal::Malformed));
        assert_eq!(
            judge(&token(3), "{\"v\":18,\"id\":1}\n"),
            Err(AuthRefusal::Malformed)
        );
    }

    #[test]
    fn connect_target_parses_url_and_path() {
        let hex = token(9).to_hex();
        assert_eq!(
            ConnectTarget::parse(&format!("ralph://100.101.102.103:7419/?token={hex}")),
            Ok(ConnectTarget::Remote {
                host: RemoteHost::Ip(IpAddr::V4(Ipv4Addr::new(100, 101, 102, 103))),
                port: 7419,
                token: token(9),
            })
        );
        let named = ConnectTarget::parse(&format!("ralph://Box.tail1.ts.net.:7419?token={hex}"));
        let shown = "ralph://box.tail1.ts.net:7419/?token=…";
        assert_eq!(
            named.map(|target| target.to_string()),
            Ok(shown.to_string())
        );
        assert_eq!(
            ConnectTarget::parse("/tmp/serve.sock"),
            Ok(ConnectTarget::Socket(PathBuf::from("/tmp/serve.sock")))
        );
    }

    #[test]
    fn connect_target_refuses_bad_urls() {
        let hex = token(9).to_hex();
        for bad in [
            String::new(),
            "http://host:1/?token=x".to_string(),
            "ralph://host:7419/".to_string(),
            format!("ralph://host/?token={hex}"),
            format!("ralph://host:0/?token={hex}"),
            format!("ralph://-host:7419/?token={hex}"),
            format!("ralph://ho_st:7419/?token={hex}"),
            "ralph://host:7419/?token=short".to_string(),
        ] {
            assert!(ConnectTarget::parse(&bad).is_err(), "{bad} parsed");
        }
    }

    #[test]
    fn connect_target_display_masks_the_token() {
        let hex = token(9).to_hex();
        let url = format!("ralph://100.101.102.103:7419/?token={hex}");
        let target = ConnectTarget::parse(&url).unwrap();
        assert_eq!(target.to_string(), "ralph://100.101.102.103:7419/?token=…");
        assert_eq!(target.url(), url);
    }

    fn listens(texts: &[&str]) -> Vec<bool> {
        texts
            .iter()
            .map(|t| check_listen(addr(t)).is_ok())
            .collect()
    }

    #[test]
    fn check_listen_refuses_unspecified() {
        let any = addr("0.0.0.0:7419");
        assert_eq!(check_listen(any), Err(ListenRefusal::Unspecified(any)));
        assert_eq!(listens(&["[::]:7419"]), [false]);
    }

    #[test]
    fn check_listen_refuses_lan_address() {
        let lan = [
            "192.168.1.5:1",
            "[fd7a:115c:a1e0::1]:1",
            "100.128.0.1:1",
            "100.63.0.1:1",
        ];
        assert_eq!(listens(&lan), [false; 4]);
    }

    #[test]
    fn check_listen_takes_tailnet_and_loopback() {
        let tailnet = addr("100.64.0.1:7419");
        assert_eq!(
            check_listen(tailnet).map(|at| at.socket_addr()),
            Ok(tailnet)
        );
        assert_eq!(
            listens(&["100.127.255.254:1", "127.0.0.1:0", "[::1]:0"]),
            [true; 3]
        );
    }
}
