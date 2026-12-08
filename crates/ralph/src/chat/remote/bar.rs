use super::idle::{lock, Wire};
use super::local::colored;
use super::RemoteSession;
use crate::chat::prompt::screen_columns;
use crate::chat::statusbar::{BarContext, StatusBar};
use ralph_core::chat_status::Status;
use ralph_core::chat_thread::ThreadRef;
use ralph_server::chat::serve_proto::{encode_frame, Bar, ClientMsg, ServerMsg};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const POLL_ID: u64 = u64::MAX;
const POLL_EVERY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Live {
    poll: Option<Poll>,
    facts: Option<Box<Bar>>,
    asked: bool,
}

struct Poll {
    thread: Option<ThreadRef>,
    due: Instant,
}

impl Live {
    pub(super) fn facts(&self) -> Option<&Bar> {
        self.facts.as_deref()
    }

    pub(super) fn over_a_new_wire(self) -> Self {
        Self {
            poll: self.poll,
            ..Self::default()
        }
    }

    pub(super) fn watch(&mut self, thread: Option<ThreadRef>, now: Instant) {
        if self.poll.as_ref().is_some_and(|old| old.thread != thread) {
            self.facts = None;
        }
        self.poll = Some(Poll { thread, due: now });
    }

    pub(super) fn request(&mut self, now: Instant) -> Option<String> {
        let poll = self
            .poll
            .as_mut()
            .filter(|poll| !self.asked && now >= poll.due)?;
        poll.due = now + POLL_EVERY;
        self.asked = true;
        let thread = poll.thread.clone();
        Some(encode_frame(POLL_ID, &ClientMsg::Bar { thread }))
    }

    pub(super) fn takes(&mut self, id: u64, msg: &ServerMsg) -> bool {
        let polled = id == POLL_ID;
        match msg {
            ServerMsg::Status { bar, .. } => self.facts = bar.clone(),
            _ if polled => self.facts = None,
            _ => {}
        }
        self.asked &= !polled;
        polled
    }
}

pub(super) struct RemoteBar {
    wire: Arc<Mutex<Wire>>,
    style: StatusBar,
}

impl RemoteBar {
    pub(super) fn new(remote: &RemoteSession) -> Self {
        let config = &remote.config;
        let context = BarContext {
            name: "",
            thread: None,
            model_args: &[],
            identity: Arc::default(),
        };
        Self {
            wire: Arc::clone(&remote.stream),
            style: StatusBar::new(
                &config.theme.status,
                &config.chat,
                colored(remote.stdout_is_tty),
                &context,
            ),
        }
    }

    pub(super) fn line(&self) -> Option<String> {
        let facts = lock(&self.wire).bar().cloned()?;
        let context = facts.label.clone().into();
        Some(
            self.style
                .line_for(&Status::from(facts), &context, screen_columns()),
        )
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
}
