use super::{CheckedBundle, SourceFile};
use crate::chat_socket::StoreKey;
use crate::chat_thread::ThreadId;
use crate::serve_access::{ConnectTarget, RemoteHost};
use crate::serve_remote::Sha256Hex;
use crate::worker::WorkerId;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TourId(pub [u8; 16]);

impl TourId {
    pub fn parse(raw: &str) -> Result<Self, String> {
        if raw.len() != 32 || !raw.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')) {
            return Err("Expected a full saved tour ID".into());
        }
        u128::from_str_radix(raw, 16)
            .map(|v| Self(v.to_be_bytes()))
            .map_err(|e| e.to_string())
    }
}

impl TryFrom<String> for TourId {
    type Error = String;
    fn try_from(raw: String) -> Result<Self, String> {
        Self::parse(&raw)
    }
}

impl fmt::Display for TourId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", u128::from_be_bytes(self.0))
    }
}

impl From<TourId> for String {
    fn from(id: TourId) -> Self {
        id.to_string()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Host {
    Local,
    Socket(PathBuf),
    Remote {
        host: RemoteHost,
        #[serde(deserialize_with = "remote_port")]
        port: u16,
    },
}

fn remote_port<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u16, D::Error> {
    std::num::NonZeroU16::deserialize(deserializer).map(std::num::NonZeroU16::get)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ChatOrigin {
    Bound {
        host: Host,
        store: StoreKey,
        thread: Option<ThreadId>,
    },
    Unavailable,
}

impl ChatOrigin {
    pub fn local(path: &Path, thread: Option<&ThreadId>) -> Self {
        Self::Bound {
            host: Host::Local,
            store: StoreKey::of(path),
            thread: thread.cloned(),
        }
    }
    pub fn connected(target: &ConnectTarget, store: StoreKey, thread: Option<ThreadId>) -> Self {
        let host = match target {
            ConnectTarget::Socket(path) => Host::Socket(path.clone()),
            ConnectTarget::Remote { host, port, .. } => Host::Remote {
                host: host.clone(),
                port: *port,
            },
        };
        Self::Bound {
            host,
            store,
            thread,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "String")]
pub struct Title(Box<str>);

impl TryFrom<String> for Title {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if !super::bounded(&value, 100) || value.contains(['\u{2028}', '\u{2029}']) {
            return Err("Expected a nonblank tour title of at most 100 characters on one line");
        }
        Ok(Self(value.into()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "String")]
pub struct Description(Box<str>);

impl TryFrom<String> for Description {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if !super::bounded(&value, 300) || value.contains(['\u{2028}', '\u{2029}']) {
            return Err("Expected a nonblank tour description of at most 300 characters on one line without control characters");
        }
        Ok(Self(value.into()))
    }
}

impl CheckedBundle {
    pub fn summary(
        &self,
        excluded: impl Fn(&SourceFile) -> bool,
    ) -> Result<(Title, Description), String> {
        if self.files.iter().any(excluded) {
            return Err("Tour contains excluded source".into());
        }
        Ok((self.title.clone(), self.description.clone()))
    }
}

#[derive(Serialize, Deserialize)]
pub enum Version {
    #[serde(rename = "1")]
    Original,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub version: Version,
    pub id: TourId,
    pub created: DateTime<Utc>,
    pub worker: WorkerId,
    pub origin: ChatOrigin,
    pub title: Title,
    pub description: Description,
    pub digest: Sha256Hex,
}

pub fn digest(bundle: &[u8], notices: &[u8]) -> Sha256Hex {
    let mut bytes = Vec::with_capacity(bundle.len() + notices.len() + 16);
    for part in [bundle, notices] {
        bytes.extend_from_slice(&(part.len() as u64).to_be_bytes());
        bytes.extend_from_slice(part);
    }
    Sha256Hex::of_bytes(&bytes)
}

impl ChatOrigin {
    fn label(&self) -> Option<String> {
        let Self::Bound {
            host,
            store,
            thread,
        } = self
        else {
            return Some("origin unavailable".into());
        };
        let key = store.as_str();
        if key.len() != 12 || !key.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')) {
            return None;
        }
        let address = match host {
            Host::Local => "local".into(),
            Host::Socket(path) => path.to_str()?.to_owned(),
            Host::Remote { host, port } => format!("{host}:{port}"),
        };
        if !super::text_ok(&address) {
            return None;
        }
        Some(format!(
            "{address} · {}",
            thread.as_ref().map_or("main", ThreadId::as_str)
        ))
    }
}

impl Metadata {
    pub fn valid_for(&self, id: TourId) -> bool {
        self.id == id && self.origin.label().is_some()
    }

    pub fn matches(&self, filter: &super::command::Filter) -> bool {
        use super::command::Filter;
        match filter {
            Filter::All => true,
            Filter::Worker(id) => self.worker == *id,
            Filter::Search(terms) => {
                let fields = [
                    self.title.0.to_lowercase(),
                    self.description.0.to_lowercase(),
                    self.worker.as_str().to_lowercase(),
                ];
                terms
                    .iter()
                    .all(|term| fields.iter().any(|field| field.contains(term.0.as_ref())))
            }
        }
    }

    pub fn row(&self, bytes: u64, width: usize) -> String {
        use crate::{chat_pane::wrap_rows, code_frame::Columns, pane_style::clip};
        use unicode_width::UnicodeWidthStr;
        let width = u16::try_from(width.max(48)).unwrap_or(u16::MAX);
        let title = wrap_rows(&self.title.0, width).join("\n");
        let description = wrap_rows(&self.description.0, width - 2).join("\n  ");
        let date = self.created.format("%Y-%m-%d %H:%M UTC");
        let size = format!(" · {bytes} bytes");
        let budget = width.saturating_sub(31 + size.len() as u16);
        let worker = clip(self.worker.as_str(), Columns(budget));
        let prefix = format!("  {worker} · {date} · ");
        let room = usize::from(width).saturating_sub(prefix.width() + size.width());
        let origin = clip(
            &self.origin.label().unwrap_or_default(),
            Columns(room as u16),
        );
        format!(
            "{title}\n  {description}\n{prefix}{origin}{size}\n  /tour open {}",
            self.id
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saved_hosts_round_trip_without_a_token() -> Result<(), Box<dyn std::error::Error>> {
        for address in ["192.0.2.1", "chat.example.test"] {
            let token = "a".repeat(64);
            let target = ConnectTarget::parse(&format!("ralph://{address}:7001/?token={token}"))
                .map_err(|e| e.to_string())?;
            let origin = ChatOrigin::connected(&target, StoreKey::of(Path::new("/project")), None);
            let encoded = serde_json::to_string(&origin)?;
            assert!(!encoded.contains(&token));
            let decoded: ChatOrigin = serde_json::from_str(&encoded)?;
            let value = serde_json::to_value(decoded)?;
            assert_eq!(
                value["Bound"]["host"]["Remote"],
                json!({"host":address,"port":7001})
            );
        }
        Ok(())
    }

    #[test]
    fn malformed_remote_hosts_and_ports_are_rejected() {
        for (host, port) in [
            ("bad..name", 22),
            ("-bad", 22),
            ("example.org", 0),
            ("example.org", 65536),
        ] {
            let value = json!({"Remote":{"host":host,"port":port}});
            assert!(serde_json::from_value::<Host>(value).is_err());
        }
        assert!(serde_json::from_value::<Host>(json!({"Remote":"bad..name:22"})).is_err());
    }
}
