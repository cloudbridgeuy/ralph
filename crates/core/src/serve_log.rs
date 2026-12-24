use crate::chat_pair::{PairRole, PairSeat};
use crate::chat_process::SessionKey;
use crate::chat_status::Status;
use crate::code_frame::Columns;
use crate::pane_style::{clip, rule_header, Line, Part, RuleHeader, Tone};
use crate::serve_access::AuthRefusal;
use crate::worker::{Choice, ReportKind, WorkerId, WorkerIdError};
use chrono::NaiveTime;
use std::collections::{BTreeSet, VecDeque};
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy)]
pub struct ClientNo(pub u64);
#[derive(Clone)]
pub enum Scope {
    Serve,
    Session(SessionKey),
    Client(ClientNo),
}
#[derive(Clone, Copy)]
pub enum Severity {
    Info,
    Warning,
    Failed,
    Frame,
}
pub enum Failure {
    AcceptUnix(ErrorKind),
    AcceptTcp(ErrorKind),
    StartConnection(ErrorKind),
    Connection {
        kind: ErrorKind,
        os_code: Option<i32>,
    },
    Close,
}
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

pub enum CutReason {
    Gone,
    Stalled,
    Other(ErrorKind),
}

impl CutReason {
    pub fn peer(kind: ErrorKind) -> Option<Self> {
        match kind {
            ErrorKind::BrokenPipe
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::NotConnected
            | ErrorKind::UnexpectedEof => Some(Self::Gone),
            _ => None,
        }
    }

    fn write(kind: ErrorKind) -> Self {
        match kind {
            ErrorKind::WouldBlock | ErrorKind::TimedOut => Self::Stalled,
            _ => Self::peer(kind).unwrap_or(Self::Other(kind)),
        }
    }
}

#[derive(Default)]
pub struct FirstCut(Option<ErrorKind>);

impl FirstCut {
    pub fn record(&mut self, kind: ErrorKind, seat: Option<PairSeat>) -> Option<ClientEvent> {
        if self.0.is_some() {
            return None;
        }
        let first = *self.0.insert(kind);
        Some(ClientEvent::Cut(seat, CutReason::write(first)))
    }

    pub fn reason(&self) -> Option<ErrorKind> {
        self.0
    }
}

pub enum ClientEvent {
    Left,
    Cut(Option<PairSeat>, CutReason),
    Refused,
    PairInUse,
    HoldStarted,
    HoldParked,
    HoldResumed,
    HoldEnded,
    Connected(Arrival, Endpoint),
    AttachedTo(SessionKey),
    Question(QuestionKind),
    Answer(QuestionKind),
    PermissionAnswered(Option<Choice>),
}
pub enum FrameFailure {
    TooLarge,
    Malformed,
    VersionMismatch,
    BadBody,
}
#[derive(Clone, Copy)]
pub enum Arrival {
    Joined,
    Reconnected,
}

pub enum Endpoint {
    Local,
    Remote,
    Pane(PairRole),
}

pub enum Detail {
    Events,
    Frames,
}

#[derive(Default)]
pub struct PaneHistory(VecDeque<u64>);

impl PaneHistory {
    pub fn claim(&mut self, pane: u64) -> Arrival {
        let arrival = if let Some(index) = self.0.iter().position(|old| *old == pane) {
            self.0.remove(index);
            Arrival::Reconnected
        } else {
            Arrival::Joined
        };
        self.0.push_front(pane);
        self.0.truncate(256);
        arrival
    }
}

pub enum Activity {
    Discover,
    Replay,
    Paired(PairRole, Arrival),
    Act,
}

pub struct Presence {
    arrival: Arrival,
    pending: Option<Transport>,
    discovered: bool,
}

impl Presence {
    pub fn new(transport: Transport) -> Self {
        Self {
            arrival: Arrival::Joined,
            pending: Some(transport),
            discovered: false,
        }
    }

    pub fn observe(&mut self, activity: Activity) -> Option<ClientEvent> {
        match activity {
            Activity::Discover => {
                self.discovered = true;
                None
            }
            Activity::Replay => {
                self.arrival = Arrival::Reconnected;
                None
            }
            Activity::Paired(role, arrival) => {
                if matches!(arrival, Arrival::Reconnected) {
                    self.arrival = arrival;
                }
                self.join(Some(role))
            }
            Activity::Act => self.join(None),
        }
    }

    fn join(&mut self, role: Option<PairRole>) -> Option<ClientEvent> {
        let endpoint = match (self.pending.take()?, role) {
            (_, Some(role)) => Endpoint::Pane(role),
            (Transport::Unix, None) => Endpoint::Local,
            (Transport::Tcp, None) => Endpoint::Remote,
        };
        Some(ClientEvent::Connected(self.arrival, endpoint))
    }

    pub fn finish(mut self, detail: Detail) -> Vec<ClientEvent> {
        if !self.discovered
            && matches!(
                (&self.pending, self.arrival, detail),
                (Some(Transport::Unix), Arrival::Joined, Detail::Events)
            )
        {
            return Vec::new();
        }
        self.join(None)
            .into_iter()
            .chain([ClientEvent::Left])
            .collect()
    }
}

pub enum Transport {
    Unix,
    Tcp,
}
#[derive(Clone, Copy)]
pub enum QuestionKind {
    Line,
    Edit,
}
pub enum PromptDetail<'a> {
    Preview(&'a str),
    Characters(usize),
}
pub enum TurnEnd {
    Replied,
    Denied,
    NoReply,
    Cancelled,
    Failed,
    Exit,
}
pub enum ServeEvent<'a> {
    Reported(&'a WorkerId, ReportKind, usize),
    Blocked(&'a WorkerId, &'a str),
    Settled(&'a WorkerId),
    WorkerSeen(&'a WorkerId),
    WorkerGone(&'a WorkerId),
    NapStarted,
    NapEnded(Duration),
    Request(&'static str),
    FrameError(FrameFailure),
    Client(ClientEvent),
    TurnRejected,
    TurnStarted(&'a SessionKey, PromptDetail<'a>),
    TurnEnded(&'a SessionKey, TurnEnd, Duration),
    Store(&'a str),
    Listening(&'a str),
    Config(&'a str),
    AlsoListening(&'a str),
    UrlHint,
    Opened,
    NotOpened,
    CloseOffered,
    Closed,
    Draining(usize),
    Stopped,
    Admitted(SocketAddr),
    Refused(SocketAddr, AuthRefusal),
    Failed(Failure),
    Warned(&'a str),
    Notice(&'a str),
}
#[derive(Clone)]
pub struct Sample {
    pub workers: BTreeSet<WorkerId>,
    pub nap_since: Option<Duration>,
}

pub fn observe(
    before: Option<&Sample>,
    now: Duration,
    status: &Status,
) -> Result<Sample, WorkerIdError> {
    let workers = status
        .workers
        .iter()
        .filter(|worker| !worker.is_gone())
        .map(|worker| WorkerId::parse(&worker.id))
        .collect::<Result<_, _>>()?;
    let nap_since = status
        .napping
        .then(|| before.and_then(|sample| sample.nap_since).unwrap_or(now));
    Ok(Sample { workers, nap_since })
}

pub fn changes<'a>(before: &'a Sample, after: &'a Sample, now: Duration) -> Vec<ServeEvent<'a>> {
    let mut events = Vec::new();
    events.extend(
        before
            .workers
            .difference(&after.workers)
            .map(ServeEvent::WorkerGone),
    );
    events.extend(
        after
            .workers
            .difference(&before.workers)
            .map(ServeEvent::WorkerSeen),
    );
    match (before.nap_since, after.nap_since) {
        (None, Some(_)) => events.push(ServeEvent::NapStarted),
        (Some(start), None) => events.push(ServeEvent::NapEnded(now.saturating_sub(start))),
        _ => {}
    }
    events
}
pub fn severity(event: &ServeEvent<'_>) -> Severity {
    match event {
        ServeEvent::Config(_) | ServeEvent::Warned(_) | ServeEvent::Refused(..) => {
            Severity::Warning
        }
        ServeEvent::Request(_) => Severity::Frame,
        ServeEvent::Blocked(..)
        | ServeEvent::TurnRejected
        | ServeEvent::FrameError(_)
        | ServeEvent::Client(
            ClientEvent::Refused | ClientEvent::PairInUse | ClientEvent::Cut(..),
        ) => Severity::Warning,
        ServeEvent::NotOpened
        | ServeEvent::Failed(_)
        | ServeEvent::TurnEnded(_, TurnEnd::Failed, _) => Severity::Failed,
        _ => Severity::Info,
    }
}
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect()
}
pub fn startup(protocol: u32, pid: u32, width: Columns) -> Line {
    rule_header(
        &RuleHeader {
            title: "ralph serve",
            origin: Some(&format!("v{protocol}")),
            tail: Some(&format!("pid {pid}")),
        },
        width,
    )
}
pub fn turn_scope(key: &SessionKey, sender: ClientNo, prompts: usize) -> Scope {
    if prompts > 1 {
        Scope::Client(sender)
    } else {
        Scope::Session(key.clone())
    }
}

fn elapsed(duration: Duration) -> String {
    let seconds = duration
        .as_secs()
        .saturating_add(u64::from(duration.subsec_millis() >= 500));
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    }
}

fn thread_name(key: &SessionKey) -> String {
    match key {
        SessionKey::Main => "main".into(),
        SessionKey::Thread(id) => id.to_string(),
    }
}

fn style(scope: &Scope, event: &ServeEvent<'_>) -> (&'static str, Tone) {
    match severity(event) {
        Severity::Warning => ("!", Tone::Warning),
        Severity::Failed => ("×", Tone::Failed),
        Severity::Frame => ("·", Tone::Dim),
        Severity::Info => match event {
            ServeEvent::TurnStarted(..) => ("▶", Tone::Active),
            ServeEvent::TurnEnded(_, TurnEnd::Replied, _) => ("✓", Tone::Done),
            ServeEvent::TurnEnded(..) => ("■", Tone::Plain),
            ServeEvent::NapStarted | ServeEvent::NapEnded(_) => ("☾", Tone::Dim),
            ServeEvent::Admitted(_) => ("●", Tone::Dim),
            _ if matches!(scope, Scope::Client(_)) => ("●", Tone::Dim),
            _ => ("●", Tone::Plain),
        },
    }
}

fn message(event: &ServeEvent<'_>) -> String {
    let owned;
    let (verb, detail) = match event {
        ServeEvent::Reported(id, kind, unread) => {
            owned = format!("{id} {} {unread} unread", kind.as_str());
            ("reported", owned.as_str())
        }
        ServeEvent::Blocked(id, detail) => {
            owned = format!("{id} {detail}");
            ("blocked", owned.as_str())
        }
        ServeEvent::Settled(id) => {
            owned = id.to_string();
            ("settled", owned.as_str())
        }
        ServeEvent::WorkerSeen(id) => {
            owned = id.to_string();
            ("worker seen", owned.as_str())
        }
        ServeEvent::WorkerGone(id) => {
            owned = id.to_string();
            ("worker gone", owned.as_str())
        }
        ServeEvent::NapStarted => ("nap started", ""),
        ServeEvent::NapEnded(duration) => {
            owned = format!("· {}", elapsed(*duration));
            ("nap ended", owned.as_str())
        }

        ServeEvent::Request(s) => ("request", *s),
        ServeEvent::FrameError(failure) => (
            "request failed",
            match failure {
                FrameFailure::TooLarge => "too large",
                FrameFailure::Malformed => "malformed",
                FrameFailure::VersionMismatch => "version mismatch",
                FrameFailure::BadBody => "bad body",
            },
        ),
        ServeEvent::TurnRejected => ("turn rejected", ""),
        ServeEvent::TurnStarted(_, prompt) => {
            return match prompt {
                PromptDetail::Preview(text) => clean(text),
                PromptDetail::Characters(count) => format!("{count} characters"),
            }
        }
        ServeEvent::TurnEnded(_, end, duration) => {
            let outcome = match end {
                TurnEnd::Replied => "replied",
                TurnEnd::Denied => "denied",
                TurnEnd::NoReply => "no reply",
                TurnEnd::Cancelled => "cancelled",
                TurnEnd::Failed => "failed",
                TurnEnd::Exit => "exit",
            };
            owned = format!("· {}", elapsed(*duration));
            (outcome, owned.as_str())
        }
        ServeEvent::Client(event) => (
            match event {
                ClientEvent::Left => "left",
                ClientEvent::Cut(..) => "cut",
                ClientEvent::Refused | ClientEvent::PairInUse => "refused",
                ClientEvent::HoldStarted => "hold started",
                ClientEvent::HoldParked => "hold parked",
                ClientEvent::HoldResumed => "hold resumed",
                ClientEvent::HoldEnded => "hold ended",
                ClientEvent::Connected(Arrival::Joined, _) => "joined",
                ClientEvent::Connected(Arrival::Reconnected, _) => "reconnected",
                ClientEvent::AttachedTo(_) => "attached",
                ClientEvent::Question(_) => "asked",
                ClientEvent::Answer(_) => "answered",
                ClientEvent::PermissionAnswered(_) => "permission answered",
            },
            {
                owned = match event {
                    ClientEvent::PairInUse => "· pair already in use".into(),
                    ClientEvent::Cut(seat, reason) => {
                        let pane = seat
                            .as_ref()
                            .map(|seat| {
                                let role = match seat.role {
                                    PairRole::Prompt => "prompt",
                                    PairRole::Output => "output",
                                };
                                format!("{role} {} · ", seat.id)
                            })
                            .unwrap_or_default();
                        let reason = match reason {
                            CutReason::Gone => "client gone".into(),
                            CutReason::Stalled => {
                                format!("took nothing for {} seconds", WRITE_TIMEOUT.as_secs())
                            }
                            CutReason::Other(kind) => format!("write failed ({kind:?})"),
                        };
                        format!("· {pane}{reason}")
                    }
                    ClientEvent::Connected(_, endpoint) => match endpoint {
                        Endpoint::Local => "",
                        Endpoint::Remote => "· tcp",
                        Endpoint::Pane(PairRole::Prompt) => "· prompt",
                        Endpoint::Pane(PairRole::Output) => "· output",
                    }
                    .into(),
                    ClientEvent::AttachedTo(session) => session.to_string(),
                    ClientEvent::Question(kind) | ClientEvent::Answer(kind) => match kind {
                        QuestionKind::Line => "line",
                        QuestionKind::Edit => "edit",
                    }
                    .into(),
                    ClientEvent::PermissionAnswered(choice) => {
                        choice.map_or("permission", Choice::option_id).into()
                    }
                    _ => String::new(),
                };
                owned.as_str()
            },
        ),
        ServeEvent::Config(s) => ("config", *s),
        ServeEvent::Store(s) => ("store", *s),
        ServeEvent::Listening(s) => ("listening on", *s),
        ServeEvent::AlsoListening(s) => ("also on", *s),
        ServeEvent::UrlHint => ("run again", "with --print-url for the URL with its token"),
        ServeEvent::Opened => ("opened", ""),
        ServeEvent::NotOpened => ("open failed", ""),
        ServeEvent::CloseOffered => ("close offered", ""),
        ServeEvent::Closed => ("closed", ""),
        ServeEvent::Draining(n) => {
            owned = format!("{n} session{}", if *n == 1 { "" } else { "s" });
            ("draining", owned.as_str())
        }
        ServeEvent::Stopped => ("stopped", ""),
        ServeEvent::Admitted(addr) => {
            owned = addr.to_string();
            ("admitted", owned.as_str())
        }
        ServeEvent::Refused(addr, reason) => {
            let reason = match reason {
                AuthRefusal::Malformed => "malformed authentication",
                AuthRefusal::WrongToken => "wrong token",
            };
            owned = format!("{addr}: {reason}");
            ("refused", owned.as_str())
        }
        ServeEvent::Failed(failure) => {
            owned = match failure {
                Failure::AcceptUnix(kind) => {
                    format!("accept unix: {}", std::io::Error::from(*kind))
                }
                Failure::AcceptTcp(kind) => format!("accept tcp: {}", std::io::Error::from(*kind)),
                Failure::StartConnection(kind) => {
                    format!("start connection: {}", std::io::Error::from(*kind))
                }
                Failure::Connection { kind, os_code } => match os_code {
                    Some(code) => format!("connection: {kind:?} (os code {code})"),
                    None => format!("connection: {kind:?} (no OS code)"),
                },
                Failure::Close => "close".into(),
            };
            ("failed", owned.as_str())
        }
        ServeEvent::Warned(s) => ("warning", *s),
        ServeEvent::Notice(s) => ("notice", *s),
    };
    if detail.is_empty() {
        verb.to_owned()
    } else {
        format!("{verb} {}", clean(detail))
    }
}

pub fn log_line(at: NaiveTime, scope: &Scope, event: &ServeEvent<'_>, width: Columns) -> Line {
    let wide = width.0 >= 67;
    let time = at.format(if wide { "%H:%M:%S" } else { "%H:%M" });
    let (mark, tone) = style(scope, event);
    let turn = match event {
        ServeEvent::TurnStarted(key, _) | ServeEvent::TurnEnded(key, ..) => Some(*key),
        _ => None,
    };
    let (name, name_tone) = match (turn, scope) {
        (Some(key), _) | (_, Scope::Session(key)) => {
            let name = clean(&thread_name(key));
            let name = if wide { name } else { clip(&name, Columns(9)) };
            (
                name,
                if tone == Tone::Dim {
                    Tone::Dim
                } else {
                    Tone::Title
                },
            )
        }
        (_, Scope::Serve) => ("serve".into(), Tone::Dim),
        (_, Scope::Client(ClientNo(n))) if *n < 100 => (format!("client {n}"), Tone::Dim),
        (_, Scope::Client(ClientNo(n))) => (format!("#{n}"), Tone::Dim),
    };
    let gap = " ".repeat(10usize.saturating_sub(name.width()).max(1));
    let mut body = message(event);
    if let (Some(_), Scope::Client(ClientNo(n))) = (turn, scope) {
        body = format!("client {n} · {body}");
    }
    let body_tone = if tone == Tone::Active {
        Tone::Plain
    } else {
        tone
    };
    let mut parts = Vec::new();
    let mut room = width.0;
    for (tone, text) in [
        (Tone::Dim, format!("{time}  ")),
        (tone, format!("{mark}  ")),
        (name_tone, format!("{name}{gap}")),
        (body_tone, body),
    ] {
        if room == 0 {
            break;
        }
        let text = clip(&text, Columns(room));
        room = room.saturating_sub(u16::try_from(text.width()).unwrap_or(u16::MAX));
        parts.push(Part { text, tone });
    }
    Line(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn serve_log_fits_widths_and_sanitizes_controls() {
        let at = NaiveTime::from_hms_opt(12, 34, 56).unwrap();
        let event = ServeEvent::Listening("/very/long/漢字\npath\twith\u{1b}[2Jcontrols");
        for w in 0..=80 {
            let row = log_line(at, &Scope::Serve, &event, Columns(w)).plain();
            assert!(row.width() <= usize::from(w), "{w}: {row}");
            assert!(!row.chars().any(char::is_control));
        }
        assert!(log_line(at, &Scope::Serve, &event, Columns(67))
            .plain()
            .starts_with("12:34:56  ●  serve     listening on "));
        assert!(log_line(at, &Scope::Serve, &event, Columns(40))
            .plain()
            .starts_with("12:34  ●  serve     listening on "));
        let wide = log_line(
            at,
            &Scope::Serve,
            &ServeEvent::Listening("漢".repeat(60).as_str()),
            Columns(40),
        )
        .plain();
        assert!(wide.ends_with('…'));
        assert!(wide.width() <= 40);
    }
    #[test]
    fn lifecycle_details_are_classified() {
        let addr = "127.0.0.1:1234".parse().unwrap();
        let render = |event| log_line(NaiveTime::MIN, &Scope::Serve, &event, Columns(100)).plain();
        assert!(render(ServeEvent::Admitted(addr)).ends_with("admitted 127.0.0.1:1234"));
        assert!(render(ServeEvent::Refused(addr, AuthRefusal::WrongToken))
            .ends_with("refused 127.0.0.1:1234: wrong token"));
        assert!(render(ServeEvent::Failed(Failure::AcceptTcp(
            ErrorKind::PermissionDenied
        )))
        .contains("failed accept tcp:"));
        assert!(render(ServeEvent::Draining(1)).ends_with("draining 1 session"));
        assert!(render(ServeEvent::Closed).ends_with("closed"));
        assert!(matches!(
            severity(&ServeEvent::Failed(Failure::Close)),
            Severity::Failed
        ));
        assert!(matches!(
            severity(&ServeEvent::Refused(addr, AuthRefusal::Malformed)),
            Severity::Warning
        ));
    }

    #[test]
    fn store_event_renders_at_info_severity() {
        assert!(matches!(
            severity(&ServeEvent::Store("/tmp/a/.ralph")),
            Severity::Info
        ));
        let at = NaiveTime::from_hms_opt(12, 34, 56).unwrap();
        let row = log_line(
            at,
            &Scope::Serve,
            &ServeEvent::Store("/tmp/a/.ralph"),
            Columns(80),
        )
        .plain();
        assert_eq!(row, "12:34:56  ●  serve     store /tmp/a/.ralph");
    }
    #[test]
    fn serve_log_header_uses_protocol_and_pid() {
        let text = startup(21, 1234, Columns(67)).plain();
        assert!(text.contains("v21"));
        assert!(text.contains("pid 1234"));
        for w in 0..=67 {
            assert!(startup(21, 1234, Columns(w)).plain().width() <= usize::from(w));
        }
    }
}

#[cfg(test)]
mod path_tests {
    use super::*;
    #[test]
    fn serve_log_preserves_spaces_in_discovery_paths() {
        let path = "/tmp/a  b/socket";
        let row = log_line(
            NaiveTime::MIN,
            &Scope::Serve,
            &ServeEvent::Listening(path),
            Columns(u16::MAX),
        );
        assert!(row.plain().ends_with(path));
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;
    use crate::chat_status::{Status, WorkerActivity, WorkerState};
    use crate::worker::{ReportKind, WorkerId};
    use crate::workers_view::RowState;
    use std::collections::BTreeSet;

    fn status(ids: &[&str], napping: bool) -> Status {
        Status {
            workers: ids
                .iter()
                .map(|id| WorkerState {
                    id: (*id).into(),
                    state: RowState::Live(WorkerActivity::Running),
                })
                .collect(),
            napping,
            ..Status::default()
        }
    }

    fn ids(names: &[&str]) -> BTreeSet<WorkerId> {
        names
            .iter()
            .map(|name| WorkerId::parse(name).expect("valid worker ID"))
            .collect()
    }

    fn rows(events: &[ServeEvent<'_>]) -> Vec<String> {
        events
            .iter()
            .map(|event| log_line(NaiveTime::MIN, &Scope::Serve, event, Columns(100)).plain())
            .collect()
    }

    #[test]
    fn worker_sets_diff_by_typed_identity() {
        let first = observe(None, Duration::from_secs(1), &status(&["a", "b"], false))
            .expect("valid test sample");
        assert_eq!(first.workers, ids(&["a", "b"]));
        let mut retained = status(&["a", "b"], false);
        retained.workers.push(WorkerState {
            id: "gone".into(),
            state: RowState::Gone,
        });
        let live = observe(None, Duration::from_secs(1), &retained).expect("valid test sample");
        assert_eq!(live.workers, ids(&["a", "b"]));
        let reorder = observe(
            Some(&first),
            Duration::from_secs(2),
            &status(&["b", "a"], false),
        )
        .expect("valid test sample");
        assert!(changes(&first, &reorder, Duration::from_secs(2)).is_empty());
        let added = observe(
            Some(&reorder),
            Duration::from_secs(3),
            &status(&["a", "b", "c"], false),
        )
        .expect("valid test sample");
        assert_eq!(
            rows(&changes(&reorder, &added, Duration::from_secs(3))),
            ["00:00:00  ●  serve     worker seen c"]
        );
        let replaced = observe(
            Some(&added),
            Duration::from_secs(4),
            &status(&["a", "c", "d"], false),
        )
        .expect("valid test sample");
        let result = rows(&changes(&added, &replaced, Duration::from_secs(4)));
        assert_eq!(result.len(), 2);
        assert!(result.contains(&"00:00:00  ●  serve     worker gone b".to_string()));
        assert!(result.contains(&"00:00:00  ●  serve     worker seen d".to_string()));
        let removed = observe(
            Some(&replaced),
            Duration::from_secs(5),
            &status(&["a", "c"], false),
        )
        .expect("valid test sample");
        assert_eq!(
            rows(&changes(&replaced, &removed, Duration::from_secs(5))),
            ["00:00:00  ●  serve     worker gone d"]
        );
        assert!(observe(
            Some(&removed),
            Duration::from_secs(6),
            &status(&["bad id"], true)
        )
        .is_err());
        assert_eq!(removed.workers, ids(&["a", "c"]));
        assert_eq!(removed.nap_since, None);
    }

    #[test]
    fn nap_baseline_and_edges_preserve_start_time() {
        let first = observe(None, Duration::from_secs(10), &status(&["a"], true))
            .expect("valid test sample");
        assert_eq!(first.nap_since, Some(Duration::from_secs(10)));
        let still = observe(Some(&first), Duration::from_secs(12), &status(&["a"], true))
            .expect("valid test sample");
        assert!(changes(&first, &still, Duration::from_secs(12)).is_empty());
        let ended = observe(
            Some(&still),
            Duration::from_secs(15),
            &status(&["a"], false),
        )
        .expect("valid test sample");
        assert_eq!(
            rows(&changes(&still, &ended, Duration::from_secs(15))),
            ["00:00:00  ☾  serve     nap ended · 5s"]
        );
        let started = observe(Some(&ended), Duration::from_secs(20), &status(&["a"], true))
            .expect("valid test sample");
        assert_eq!(started.nap_since, Some(Duration::from_secs(20)));
        assert_eq!(
            rows(&changes(&ended, &started, Duration::from_secs(20))),
            ["00:00:00  ☾  serve     nap started"]
        );
    }

    #[test]
    fn activity_events_render_details() {
        let id = WorkerId::parse("worker-a").expect("valid test sample");
        assert_eq!(
            rows(&[
                ServeEvent::Reported(&id, ReportKind::Warning, 2),
                ServeEvent::Blocked(&id, "permission"),
                ServeEvent::Settled(&id)
            ]),
            [
                "00:00:00  ●  serve     reported worker-a warning 2 unread",
                "00:00:00  !  serve     blocked worker-a permission",
                "00:00:00  ●  serve     settled worker-a"
            ]
        );
    }
}

#[cfg(test)]
mod scan;
