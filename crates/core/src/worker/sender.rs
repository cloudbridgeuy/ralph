use super::{WorkerId, WorkerIdError};
use crate::chat_send_it::check_watch_id;
use crate::chat_thread::{ThreadName, THREAD_REPORT_PREFIX};
use crate::inbox_post::{validate_source, EXTERNAL_REPORT_PREFIX};
use crate::schedule::SCHEDULE_ID_PREFIX;
use crate::watch::WATCH_ID_PREFIX;
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

const SERVER_SENDER_PREFIX: &str = "server:";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WatchId(String);

impl WatchId {
    pub fn parse(text: &str) -> Result<Self, SenderError> {
        [WATCH_ID_PREFIX, SCHEDULE_ID_PREFIX]
            .into_iter()
            .filter_map(|prefix| text.strip_prefix(prefix))
            .any(|name| !name.is_empty())
            .then(|| Self(text.to_string()))
            .ok_or_else(|| SenderError::Watch(text.to_string()))
    }

    pub(crate) fn check(step: usize) -> Self {
        Self(check_watch_id(step))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourceName(String);

impl SourceName {
    pub fn parse(text: &str) -> Result<Self, SenderError> {
        validate_source(text)
            .map(|()| Self(text.to_string()))
            .map_err(SenderError::External)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NoticeSender {
    Worker(WorkerId),
    Server { workers: Vec<WorkerId> },
}

impl NoticeSender {
    pub fn server(mut workers: Vec<WorkerId>) -> Result<Self, SenderError> {
        workers.sort();
        workers.dedup();
        if workers.is_empty() {
            return Err(SenderError::EmptyServer);
        }
        Ok(Self::Server { workers })
    }

    pub fn workers(&self) -> &[WorkerId] {
        match self {
            Self::Worker(id) => std::slice::from_ref(id),
            Self::Server { workers } => workers,
        }
    }

    fn parse_server(list: &str) -> Result<Self, SenderError> {
        let workers = list
            .split(',')
            .map(WorkerId::parse)
            .collect::<Result<Vec<_>, _>>()
            .map_err(SenderError::Worker)?;
        Self::server(workers)
    }
}

impl fmt::Display for NoticeSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Worker(id) => f.write_str(id.as_str()),
            Self::Server { workers } => {
                let ids: Vec<&str> = workers.iter().map(WorkerId::as_str).collect();
                write!(f, "{SERVER_SENDER_PREFIX}{}", ids.join(","))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Sender {
    Workers(NoticeSender),
    Watch(WatchId),
    Thread(ThreadName),
    External(SourceName),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SenderError {
    Worker(WorkerIdError),
    Watch(String),
    Thread(String),
    External(String),
    EmptyServer,
}

impl fmt::Display for SenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Worker(error) => error.fmt(f),
            Self::Watch(text) => write!(f, "Watch id '{text}' has no name after its prefix."),
            Self::Thread(reason) | Self::External(reason) => f.write_str(reason),
            Self::EmptyServer => f.write_str("Server sender names no worker."),
        }
    }
}

impl std::error::Error for SenderError {}

impl Sender {
    pub fn parse(text: &str) -> Result<Self, SenderError> {
        if let Some(name) = text.strip_prefix(THREAD_REPORT_PREFIX) {
            return ThreadName::parse(name)
                .map(Self::Thread)
                .map_err(SenderError::Thread);
        }
        if let Some(source) = text.strip_prefix(EXTERNAL_REPORT_PREFIX) {
            return SourceName::parse(source).map(Self::External);
        }
        if let Some(list) = text.strip_prefix(SERVER_SENDER_PREFIX) {
            return NoticeSender::parse_server(list).map(Self::Workers);
        }
        if text.starts_with(WATCH_ID_PREFIX) || text.starts_with(SCHEDULE_ID_PREFIX) {
            return WatchId::parse(text).map(Self::Watch);
        }
        WorkerId::parse(text)
            .map(|id| Self::Workers(NoticeSender::Worker(id)))
            .map_err(SenderError::Worker)
    }

    pub fn workers(&self) -> &[WorkerId] {
        match self {
            Self::Workers(from) => from.workers(),
            Self::Watch(_) | Self::Thread(_) | Self::External(_) => &[],
        }
    }

    pub fn addresses(&self) -> Vec<String> {
        match self {
            Self::Workers(from) => from.workers().iter().map(WorkerId::to_string).collect(),
            Self::Watch(_) | Self::Thread(_) | Self::External(_) => vec![self.to_string()],
        }
    }

    pub fn covers(&self, awaited: &Sender) -> bool {
        self == awaited || matches!(awaited.workers(), [id] if self.workers().contains(id))
    }
}

impl fmt::Display for Sender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Workers(from) => from.fmt(f),
            Self::Watch(id) => f.write_str(id.as_str()),
            Self::Thread(name) => write!(f, "{THREAD_REPORT_PREFIX}{name}"),
            Self::External(source) => write!(f, "{EXTERNAL_REPORT_PREFIX}{}", source.as_str()),
        }
    }
}

impl Serialize for Sender {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Sender {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SenderVisitor;

        impl Visitor<'_> for SenderVisitor {
            type Value = Sender;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a report sender")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Sender::parse(value).map_err(E::custom)
            }
        }

        deserializer.deserialize_str(SenderVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::WorkerId;
    use std::collections::HashMap;

    #[test]
    fn sender_round_trips_each_prefix() {
        for raw in [
            "w1",
            "GUZ-1911",
            "watch:ci",
            "schedule:nightly",
            "thread:side",
            "external:ci",
            "server:o1",
            "server:o1,o2",
        ] {
            let sender = Sender::parse(raw).unwrap();
            assert_eq!(sender.to_string(), raw);
            let encoded = serde_json::to_string(&sender).unwrap();
            assert_eq!(encoded, format!("\"{raw}\""));
            assert_eq!(serde_json::from_str::<Sender>(&encoded).unwrap(), sender);
        }
    }

    #[test]
    fn sender_parse_picks_the_variant_by_prefix() {
        assert!(matches!(
            Sender::parse("w1"),
            Ok(Sender::Workers(NoticeSender::Worker(_)))
        ));
        assert!(matches!(
            Sender::parse("server:w1"),
            Ok(Sender::Workers(NoticeSender::Server { .. }))
        ));
        assert!(matches!(Sender::parse("watch:ci"), Ok(Sender::Watch(_))));
        assert!(matches!(Sender::parse("schedule:n"), Ok(Sender::Watch(_))));
        assert!(matches!(
            Sender::parse("thread:side"),
            Ok(Sender::Thread(_))
        ));
        assert!(matches!(
            Sender::parse("external:ci"),
            Ok(Sender::External(_))
        ));
    }

    #[test]
    fn malformed_senders_are_refused() {
        for raw in [
            "",
            "bad id!",
            "watch:",
            "schedule:",
            "thread:",
            "thread:Bad",
            "thread:main",
            "external:",
            "external:Bad",
            "server:",
            "server:o1,",
            "server:o1, o2",
            "server:watch:ci",
        ] {
            assert!(Sender::parse(raw).is_err(), "raw={raw:?}");
            assert!(serde_json::from_value::<Sender>(serde_json::json!(raw)).is_err());
        }
    }

    #[test]
    fn workers_are_listed_only_for_worker_senders() {
        let worker = WorkerId::parse("w1").unwrap();
        assert_eq!(Sender::parse("w1").unwrap().workers(), [worker]);
        for raw in ["watch:ci", "schedule:n", "thread:side", "external:ci"] {
            assert!(
                Sender::parse(raw).unwrap().workers().is_empty(),
                "raw={raw:?}"
            );
        }
    }

    #[test]
    fn a_server_sender_is_sorted_unique_and_not_empty() {
        let ids = ["o2", "o1", "o2"].map(|id| WorkerId::parse(id).unwrap());
        let from = NoticeSender::server(ids.to_vec()).unwrap();
        assert_eq!(from.to_string(), "server:o1,o2");
        assert_eq!(
            Sender::parse("server:o2,o1,o2").unwrap(),
            Sender::Workers(from)
        );
        assert_eq!(
            NoticeSender::server(Vec::new()),
            Err(SenderError::EmptyServer)
        );
    }

    #[test]
    fn a_server_sender_covers_each_of_its_workers() {
        let server = Sender::parse("server:o1,o2").unwrap();
        assert!(server.covers(&Sender::parse("o2").unwrap()));
        assert!(!server.covers(&Sender::parse("o3").unwrap()));
        assert!(!Sender::parse("o1").unwrap().covers(&server));
    }

    #[test]
    fn worker_id_keys_a_hash_map() {
        let states: HashMap<WorkerId, u8> = [(WorkerId::parse("w1").unwrap(), 1)].into();
        assert_eq!(states.get(&WorkerId::parse("w1").unwrap()), Some(&1));
    }
}
