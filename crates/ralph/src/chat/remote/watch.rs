use super::liveness::reconnect;
use super::{inbox, on_frame, remote_event, show, Dialed, Flow, Loss, RemoteSession, Step};
use crate::signal;
use crate::turn_sink::ReplyWidth;
use ralph_core::cancel::CancelToken;
use ralph_core::sanitize::strip_controls;
use ralph_core::stream::blocks::truncate_string;
use ralph_core::turn_event::TurnEvent;
use ralph_core::worker::BlockedContent;
use ralph_server::chat::serve_proto::{ClientMsg, ServerMsg, TurnCursor, WatchMode};
use std::collections::BTreeSet;
use std::error::Error;
use std::hash::{BuildHasher, Hasher, RandomState};

const SENT_CHARS: usize = 80;
const STOPPED: &str = "stopped watching, the turn goes on";
const DROPPED: &str = "connection lost, stopped watching. The turn may still be running.";
pub(super) const REPLY_LOST: &str = "reply lost, not sent again";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watched {
    Nothing,
    Played,
    Stopped,
    Dropped,
    Exit,
}

struct Person<'a> {
    cancel: &'a CancelToken,
    say: &'a mut dyn FnMut(&str),
    prompt: &'a mut dyn FnMut(&BlockedContent),
}

pub(super) fn first_id() -> u64 {
    RandomState::new().build_hasher().finish()
}

pub(super) fn watch(remote: &RemoteSession, lost: Option<u64>) -> Result<Flow, Box<dyn Error>> {
    match watch_until_end(remote, lost)? {
        Watched::Nothing | Watched::Played => Ok(Flow::Continue),
        Watched::Exit => Ok(Flow::Exit),
        Watched::Stopped | Watched::Dropped => Ok(match reconnect(remote)? {
            Dialed::Up((_, missed)) => {
                remote.report(&missed);
                Flow::Continue
            }
            Dialed::UserQuit => Flow::Quit,
            Dialed::Terminated => Flow::Exit,
        }),
    }
}

fn watch_until_end(remote: &RemoteSession, lost: Option<u64>) -> Result<Watched, Box<dyn Error>> {
    let cancel = CancelToken::default();
    let _armed = signal::arm(&cancel);
    if lost.is_none() {
        remote.shown.resize.begin();
    }
    let mut person = Person {
        cancel: &cancel,
        say: &mut |line| println!("{line}"),
        prompt: &mut |content| {
            remote.typing.stopped.set(true);
            remote.sink.emit(TurnEvent::Idle);
            remote.asking_outside_a_turn(&cancel, || remote.answer_chat_ask(content));
        },
    };
    match remote.follow(lost, &mut person)? {
        Watched::Nothing if lost.is_some() => remote.follow(None, &mut person),
        watched => Ok(watched),
    }
}

impl RemoteSession {
    fn follow(&self, request: Option<u64>, person: &mut Person) -> Result<Watched, Box<dyn Error>> {
        let mut found = request.is_none();
        let watched = match self.play(request, person, &mut found) {
            Err(error) if error.is::<Loss>() => Watched::Dropped,
            played => played?,
        };
        let left = match watched {
            Watched::Stopped => Some(STOPPED),
            Watched::Dropped => Some(DROPPED),
            Watched::Nothing | Watched::Played | Watched::Exit => None,
        };
        if let Some(line) = left {
            self.sink.emit(TurnEvent::Idle);
            (person.say)(line);
        }
        if !found && watched != Watched::Exit {
            (person.say)(REPLY_LOST);
        }
        Ok(watched)
    }

    fn play(
        &self,
        request: Option<u64>,
        person: &mut Person,
        found: &mut bool,
    ) -> Result<Watched, Box<dyn Error>> {
        let mode = request.map_or(WatchMode::Observe, |request| WatchMode::Rebind {
            request,
            from: TurnCursor(0),
        });
        self.write(&ClientMsg::Watch { thread: None, mode })?;
        let mut prompted = BTreeSet::new();
        let mut sent = false;
        loop {
            let own_turn = request.is_some() && *found;
            let stop = || signal::is_terminated() || (!own_turn && person.cancel.is_cancelled());
            let cancel = own_turn.then_some((person.cancel, &mut sent));
            let Some(msg) = self.read_frame_with(cancel, stop)? else {
                return Ok(match signal::is_terminated() {
                    true => Watched::Exit,
                    false => Watched::Stopped,
                });
            };
            match msg {
                ServerMsg::Watching { sent } => {
                    if !std::mem::replace(found, true) {
                        (person.say)("reconnected");
                    }
                    (person.say)(&self.watching_line(&sent));
                    continue;
                }
                ServerMsg::Done { .. } => return Ok(Watched::Nothing),
                _ => {}
            }
            match on_frame(msg) {
                Step::Render(event) => self.sink.emit(remote_event(event, self.stdout_is_tty)),
                Step::Finished => return Ok(Watched::Played),
                Step::Screen(screen) => {
                    (person.say)(screen.for_terminal(self.stdout_is_tty));
                    return Ok(Watched::Played);
                }
                Step::Failed(message) => {
                    (person.say)(&message);
                    return Ok(Watched::Played);
                }
                Step::Push(push) => show(&self.alert, push),
                Step::Report(report) => inbox::show(self, &report),
                Step::ChatAsk(content) => {
                    if prompted.insert(content.request_id.clone()) {
                        (person.prompt)(&content);
                    }
                }
                Step::Prefill(_)
                | Step::Hold(_)
                | Step::Unanswered
                | Step::Question(_)
                | Step::Edit { .. }
                | Step::Ignored => {}
            }
        }
    }

    fn watching_line(&self, sent: &str) -> String {
        let attached = self.attached.borrow();
        let label = attached
            .as_ref()
            .map_or_else(|| "main".to_string(), ToString::to_string);
        let sent = strip_controls(sent);
        format!("watching {label}: {}", truncate_string(&sent, SENT_CHARS))
    }
}

#[cfg(test)]
mod tests;
