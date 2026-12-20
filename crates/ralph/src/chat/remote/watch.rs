use super::deliver::Lost;
use super::hold::HoldGone;
use super::liveness::reconnect;
use super::{
    inbox, lock, on_frame, remote_event, show, Dialed, Flow, Loss, Reattach, Refused,
    RemoteSession, Step,
};
use crate::chat::pane::Inbound;
use crate::signal;
use crate::turn_sink::ReplyWidth;
use ralph_core::cancel::CancelToken;
use ralph_core::sanitize::strip_controls;
use ralph_core::serve_hold_seat::{HoldId, HoldReport};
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
const HOLD_LOST: &str = "hold ended while disconnected; reports are kept";
pub(super) const REPLY_LOST: &str = "reply lost, not sent again";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watched {
    Nothing,
    Played,
    Stopped,
    Dropped,
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resumed {
    Held(Watched),
    Gone(HoldReport),
}

struct Person<'a> {
    cancel: &'a CancelToken,
    say: &'a mut dyn FnMut(&str),
    prompt: &'a mut dyn FnMut(&BlockedContent),
    gone: &'static str,
}

pub(super) fn first_id() -> u64 {
    RandomState::new().build_hasher().finish()
}

pub(super) fn watch(
    remote: &RemoteSession,
    mut lost: Option<Lost>,
) -> Result<Flow, Box<dyn Error>> {
    loop {
        match watch_until_end(remote, &mut lost)? {
            Watched::Nothing | Watched::Played => return Ok(Flow::Continue),
            Watched::Exit => return Ok(Flow::Exit),
            Watched::Stopped | Watched::Dropped => {}
        }
        let (reattach, missed) = match reconnect(remote)? {
            Dialed::Up(up) => up,
            Dialed::UserQuit => return Ok(Flow::Quit),
            Dialed::Terminated => return Ok(Flow::Exit),
        };
        remote.report(&missed);
        if lost.is_none() {
            return Ok(Flow::Continue);
        }
        if reattach == Reattach::FellBackToMain {
            remote.printer.line(&REPLY_LOST);
            return Ok(Flow::Continue);
        }
    }
}

fn watch_until_end(
    remote: &RemoteSession,
    lost: &mut Option<Lost>,
) -> Result<Watched, Box<dyn Error>> {
    let (mode, cancel) = match &lost {
        None => (WatchMode::Observe, CancelToken::default()),
        Some(Lost {
            request,
            from,
            cancel,
            ..
        }) => (
            WatchMode::Rebind {
                request: *request,
                from: *from,
            },
            cancel.clone(),
        ),
    };
    let _armed = signal::arm(&cancel);
    if lost.is_none() {
        remote.shown.resize.begin();
    }
    let held = lost.as_mut().and_then(|lost| {
        let hold_id = lost.hold?;
        lost.resumes = lost.resumes.next();
        Some((&*lost, hold_id))
    });
    let resumed = held
        .map(|(lost, hold_id)| remote.resume_hold(lost, hold_id))
        .transpose()?;
    let mut person = Person {
        cancel: &cancel,
        say: &mut |line| remote.printer.line(&line),
        prompt: &mut |content| {
            remote.typing.stopped.set(true);
            remote.sink.emit(TurnEvent::Idle);
            remote.asking_outside_a_turn(&cancel, || remote.answer_chat_ask(content));
        },
        gone: match resumed {
            Some(Resumed::Gone(HoldReport::Kept)) => HOLD_LOST,
            _ => REPLY_LOST,
        },
    };
    let watched = match resumed {
        Some(Resumed::Held(watched)) => watched,
        _ => remote.follow(mode, &mut person)?,
    };
    match (watched, &mut *lost) {
        (Watched::Nothing, Some(_)) => {
            lost.take();
            watch_until_end(remote, lost)
        }
        (Watched::Dropped, Some(lost)) => {
            lost.from = lock(&remote.stream).seen.frames;
            Ok(Watched::Dropped)
        }
        (watched, _) => Ok(watched),
    }
}

impl RemoteSession {
    fn resume_hold(&self, lost: &Lost, hold_id: HoldId) -> Result<Resumed, Box<dyn Error>> {
        let request = ClientMsg::HoldResume {
            thread: self.attached.borrow().clone(),
            hold_id,
            number: lost.resumes,
        };
        let error = match self.exchange_as((lost.request, lost.from), &request, &lost.cancel) {
            Ok(None) => return Ok(Resumed::Held(Watched::Exit)),
            Ok(Some(reply)) => {
                self.show_screen(reply);
                return Ok(Resumed::Held(Watched::Played));
            }
            Err(error) => error,
        };
        if error.is::<Loss>() {
            return Ok(Resumed::Held(Watched::Dropped));
        }
        if let Some(HoldGone(report)) = error.downcast_ref() {
            return Ok(Resumed::Gone(*report));
        }
        if !error.is::<Refused>() {
            return Err(error);
        }
        if lock(&self.stream).seen.hold.is_none() {
            return Ok(Resumed::Gone(HoldReport::Kept));
        }
        self.printer.line(&error);
        Ok(Resumed::Held(Watched::Played))
    }

    fn follow(&self, mode: WatchMode, person: &mut Person) -> Result<Watched, Box<dyn Error>> {
        let own = mode != WatchMode::Observe;
        let mut found = !own;
        let played = self.play(mode, person, &mut found);
        if let Some(panel) = &self.typing.link {
            let _ = panel.to.send(Inbound::Watching(false));
        }
        let watched = match played {
            Err(error) if error.is::<Loss>() => Watched::Dropped,
            played => played?,
        };
        let left = match watched {
            Watched::Stopped => Some(STOPPED),
            Watched::Dropped if !own => Some(DROPPED),
            Watched::Dropped => {
                self.sink.emit(TurnEvent::Idle);
                return Ok(watched);
            }
            Watched::Nothing | Watched::Played | Watched::Exit => None,
        };
        if let Some(line) = left {
            self.sink.emit(TurnEvent::Idle);
            (person.say)(line);
        }
        if !found && watched != Watched::Exit {
            (person.say)(person.gone);
        }
        Ok(watched)
    }

    fn play(
        &self,
        mode: WatchMode,
        person: &mut Person,
        found: &mut bool,
    ) -> Result<Watched, Box<dyn Error>> {
        let own = mode != WatchMode::Observe;
        let from = match mode {
            WatchMode::Observe => TurnCursor(0),
            WatchMode::Rebind { from, .. } => from,
        };
        self.count_from(self.next_id.get(), from);
        let request = ClientMsg::Watch { thread: None, mode };
        self.write(&request)?;
        let mut prompted = BTreeSet::new();
        let mut sent = false;
        loop {
            let stop = || signal::is_terminated() || (!own && person.cancel.is_cancelled());
            let cancel = (own && *found).then_some((person.cancel, &mut sent));
            let Some(msg) = self.read_frame_with(cancel, stop)? else {
                return Ok(match signal::is_terminated() {
                    true => Watched::Exit,
                    false => Watched::Stopped,
                });
            };
            match msg {
                ServerMsg::Watching { sent, .. } => {
                    if let Some(panel) = &self.typing.link {
                        let _ = panel.to.send(Inbound::Watching(true));
                    }
                    if own {
                        *found = true;
                        (person.say)("reconnected");
                    } else {
                        (person.say)(&self.watching_line(&sent));
                    }
                    continue;
                }
                ServerMsg::Done { .. } => return Ok(Watched::Nothing),
                _ => {}
            }
            match on_frame(msg) {
                Step::Render(event) => self.sink.emit(remote_event(event, self.stdout_is_tty)),
                Step::Finished => {
                    if own {
                        self.turns.set(self.turns.get() + 1);
                    }
                    return Ok(Watched::Played);
                }
                step @ (Step::Prefill(_) | Step::Hold(_) | Step::Unanswered) if own => {
                    self.obey(step);
                }
                Step::Question(prompt) if own => {
                    self.answer_question(&prompt, (&request, person.cancel), &mut sent)?;
                }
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
