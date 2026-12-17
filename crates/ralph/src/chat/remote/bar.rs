use super::idle::{lock, Wire};
use super::local::colored;
use super::RemoteSession;
use crate::chat::prompt::screen_columns;
use crate::chat::statusbar::{BarContext, StatusBar};
use ralph_core::chat_pair::{status_segment, PairId};
use ralph_core::chat_status::Status;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::status_queue::QueueCell;
use ralph_server::chat::serve_proto::{encode_frame, Bar, ClientMsg, ServerMsg, BAR_ID as POLL_ID};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const POLL_EVERY: Duration = Duration::from_secs(1);
pub(super) const BAR_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
enum CachedBar {
    #[default]
    Empty,
    Stale(Box<Bar>),
    Fresh(Box<Bar>),
}

impl CachedBar {
    fn as_deref(&self) -> Option<&Bar> {
        match self {
            Self::Empty => None,
            Self::Stale(bar) | Self::Fresh(bar) => Some(bar),
        }
    }

    fn fresh(&self) -> Option<&Bar> {
        match self {
            Self::Fresh(bar) => Some(bar),
            Self::Empty | Self::Stale(_) => None,
        }
    }

    fn mark_stale(&mut self) {
        *self = match std::mem::take(self) {
            Self::Empty => Self::Empty,
            Self::Stale(bar) | Self::Fresh(bar) => Self::Stale(bar),
        };
    }
}

#[derive(Default)]
pub(super) struct Live {
    poll: Option<Poll>,
    facts: CachedBar,
    asked_at: Option<Instant>,
    shared: Arc<Mutex<Option<Bar>>>,
}

struct Poll {
    thread: Option<ThreadRef>,
    due: Instant,
}

impl Live {
    pub(super) fn facts(&self) -> Option<&Bar> {
        self.facts.as_deref()
    }

    pub(super) fn fresh_facts(&self) -> Option<&Bar> {
        self.facts.fresh()
    }

    pub(super) fn over_a_new_wire(self) -> Self {
        let mut live = Self {
            poll: self.poll,
            shared: self.shared,
            ..Self::default()
        };
        live.keep(CachedBar::Empty);
        live
    }

    pub(super) fn shared(&self) -> Arc<Mutex<Option<Bar>>> {
        Arc::clone(&self.shared)
    }

    fn keep(&mut self, facts: CachedBar) {
        *self.shared.lock().unwrap_or_else(PoisonError::into_inner) = facts.as_deref().cloned();
        self.facts = facts;
    }

    pub(super) fn watch(&mut self, thread: Option<ThreadRef>, now: Instant) {
        if self.poll.as_ref().is_some_and(|old| old.thread != thread) {
            self.keep(CachedBar::Empty);
        } else {
            self.facts.mark_stale();
        }
        self.poll = Some(Poll { thread, due: now });
    }

    pub(super) fn request(&mut self, now: Instant) -> Option<String> {
        let poll = self
            .poll
            .as_mut()
            .filter(|poll| self.asked_at.is_none() && now >= poll.due)?;
        poll.due = now + POLL_EVERY;
        self.asked_at = Some(now);
        let thread = poll.thread.clone();
        Some(encode_frame(POLL_ID, &ClientMsg::Bar { thread }))
    }

    pub(super) fn timed_out(&self, now: Instant) -> bool {
        self.asked_at
            .is_some_and(|asked| now.saturating_duration_since(asked) >= BAR_TIMEOUT)
    }

    pub(super) fn takes(&mut self, id: u64, msg: &ServerMsg) -> bool {
        let polled = id == POLL_ID;
        match msg {
            ServerMsg::Status { bar: Some(bar), .. } => {
                self.keep(CachedBar::Fresh(bar.clone()));
            }
            ServerMsg::Status { bar: None, .. } => self.keep(CachedBar::Empty),
            _ if polled => self.keep(CachedBar::Empty),
            _ => {}
        }
        if polled {
            self.asked_at = None;
        }
        polled
    }
}

enum Facts {
    Live(Arc<Mutex<Wire>>),
    Turn(Arc<Mutex<Option<Bar>>>),
}

pub(super) struct RemoteBar {
    facts: Facts,
    style: StatusBar,
    pair: Option<PairId>,
}

fn pane_line(pair: Option<String>, bar: Option<String>) -> Option<String> {
    match (pair, bar) {
        (Some(pair), Some(bar)) => Some(format!("{pair} {bar}")),
        (Some(pair), None) => Some(format!("{pair}\n")),
        (None, bar) => bar,
    }
}

impl RemoteBar {
    pub(super) fn new(remote: &RemoteSession) -> Self {
        Self::showing(remote, Facts::Live(Arc::clone(&remote.stream)))
    }

    pub(super) fn during_turn(remote: &RemoteSession) -> Self {
        Self::showing(remote, Facts::Turn(lock(&remote.stream).live.shared()))
    }

    fn showing(remote: &RemoteSession, facts: Facts) -> Self {
        let config = &remote.config;
        let context = BarContext {
            name: "",
            thread: None,
            model_args: &[],
            identity: Arc::default(),
            alerts: remote.alert.clone(),
        };
        Self {
            facts,
            pair: remote.pair.clone(),
            style: StatusBar::new(
                &config.theme.status,
                &config.chat,
                colored(remote.stdout_is_tty),
                &context,
            ),
        }
    }

    pub(super) fn line(&self) -> Option<String> {
        let (facts, turn) = match &self.facts {
            Facts::Live(wire) => (lock(wire).bar().cloned(), false),
            Facts::Turn(shared) => (
                shared
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone(),
                true,
            ),
        };
        let seen = facts.as_ref().and_then(|facts| facts.pair.as_ref());
        let pair = self.pair.as_ref().map(|id| status_segment(id, seen));
        let taken = pair.as_ref().map_or(0, |pair| pair.chars().count() + 1);
        let bar = facts.map(|facts| {
            let context = facts.label.clone().into();
            let columns = screen_columns().saturating_sub(taken);
            let mut status = Status::from(facts);
            if turn {
                status.queue = Some(QueueCell {
                    running: true,
                    count: 0,
                    held: false,
                });
            }
            self.style.line_for(&status, context, columns)
        });
        pane_line(pair, bar)
    }
}

#[cfg(test)]
mod tests {
    use super::super::idle::IdleStep;
    use super::*;
    use ralph_core::chat_status::Status;
    use ralph_core::program_status::Phase;
    use ralph_server::chat::serve_proto::status_frame;
    use std::io::Write;
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;

    #[test]
    fn a_prompt_pane_leads_its_status_line_with_the_pair() {
        let pair = || Some("pair calm-otter".to_string());
        let bar = || Some("main\n".to_string());
        assert_eq!(
            pane_line(pair(), bar()).as_deref(),
            Some("pair calm-otter main\n")
        );
        assert_eq!(
            pane_line(pair(), None).as_deref(),
            Some("pair calm-otter\n")
        );
        assert_eq!(pane_line(None, bar()), bar());
        assert_eq!(pane_line(None, None), None);
    }

    #[test]
    fn a_bar_poll_is_silent_and_a_drop_hides_the_bar() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut wire = Wire::new(client);
        let now = Instant::now();
        assert_eq!(wire.live.request(now), None);
        wire.live.watch(None, now);
        assert!(wire.live.request(now).is_some());
        assert_eq!(wire.live.request(now + POLL_EVERY), None);
        let status = status_frame(&Status::default(), 0, Phase::Prompt);
        server
            .write_all(encode_frame(POLL_ID, &status).as_bytes())
            .unwrap();
        assert!(wire.drain_idle().is_empty());
        assert!(wire.bar().is_some());
        assert!(wire.live.request(now + POLL_EVERY).is_some());
        server.shutdown(Shutdown::Write).unwrap();
        assert!(matches!(wire.drain_idle()[..], [IdleStep::End(_)]));
        assert_eq!(wire.bar(), None);
    }

    #[test]
    fn a_refused_poll_or_another_thread_clears_the_bar() {
        let mut live = Live::default();
        let now = Instant::now();
        let status = status_frame(&Status::default(), 0, Phase::Prompt);
        live.watch(None, now);
        live.takes(2, &status);
        live.watch(None, now);
        assert!(live.facts().is_some());
        live.watch(ThreadRef::parse("side").ok(), now);
        assert!(live.facts().is_none());
        live.takes(2, &status);
        let message = "thread side is not open".into();
        assert!(live.takes(POLL_ID, &ServerMsg::Error { message }));
        assert!(live.facts().is_none());
    }

    #[test]
    fn watch_marks_cached_bar_stale_until_the_next_status_reply() {
        let mut live = Live::default();
        let now = Instant::now();
        let status = status_frame(&Status::default(), 0, Phase::Prompt);
        assert!(live.facts().is_none());
        assert!(live.fresh_facts().is_none());

        live.takes(2, &status);
        assert!(live.facts().is_some());
        assert!(live.fresh_facts().is_some());

        live.watch(None, now);
        assert!(live.facts().is_some());
        assert!(live.fresh_facts().is_none());

        // Calling watch again while already stale preserves cached facts.
        live.watch(None, now);
        assert!(live.facts().is_some());
        assert!(live.fresh_facts().is_none());

        assert!(live.takes(POLL_ID, &status));
        assert!(live.facts().is_some());
        assert!(live.fresh_facts().is_some());

        let message = "thread side is not open".into();
        assert!(live.takes(POLL_ID, &ServerMsg::Error { message }));
        assert!(live.facts().is_none());
        assert!(live.fresh_facts().is_none());

        live.takes(2, &status);
        let reset = live.over_a_new_wire();
        assert!(reset.facts().is_none());
        assert!(reset.fresh_facts().is_none());
    }
}
