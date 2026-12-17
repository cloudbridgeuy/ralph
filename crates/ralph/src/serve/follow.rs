use super::ask::Wire;
use super::clients::write_frame;
use super::liveness::{Contact, HoldProbe};
use super::recording::{Recording, CUT};
use super::Host;
use crate::chat::thread::{label_in, thread_dir};
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_thread::{config_root, ThreadId, ThreadLabel};
use ralph_server::chat::serve_proto::ServerMsg;
use std::io;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const TICK: Duration = Duration::from_millis(20);

#[derive(Default)]
struct Follow {
    session: Option<SessionKey>,
    seen: Option<Arc<Recording>>,
    playing: Option<(Arc<Recording>, usize)>,
}

impl Follow {
    fn step(
        &mut self,
        leader: Option<SessionKey>,
        recording: &dyn Fn(&SessionKey) -> Option<Arc<Recording>>,
        label: &dyn Fn(&ThreadId) -> ThreadLabel,
    ) -> Vec<ServerMsg> {
        let mut frames = Vec::new();
        if self.playing.is_none() {
            if let Some(next) = leader.filter(|next| self.session.as_ref() != Some(next)) {
                frames.push(ServerMsg::Following {
                    thread: match &next {
                        SessionKey::Main => None,
                        SessionKey::Thread(id) => Some(label(id)),
                    },
                });
                self.seen = recording(&next).filter(|turn| turn.page(usize::MAX).end.is_some());
                self.session = Some(next);
            }
            let current = self.session.as_ref().and_then(recording);
            let seen = |turn: &Arc<Recording>| {
                self.seen
                    .as_ref()
                    .is_some_and(|seen| Arc::ptr_eq(seen, turn))
            };
            if let Some(turn) = current.filter(|turn| !seen(turn)) {
                let sent = turn.sent().to_string();
                frames.push(ServerMsg::Watching { sent });
                self.seen = Some(Arc::clone(&turn));
                self.playing = Some((turn, 0));
            }
        }
        if let Some((turn, cursor)) = &mut self.playing {
            let page = turn.page(*cursor);
            if page.cut {
                let text = CUT.to_string();
                frames.push(ServerMsg::Notice { text });
            }
            frames.extend(page.frames.iter().map(|frame| ServerMsg::clone(frame)));
            *cursor = page.next;
            if let Some(end) = page.end {
                frames.push(ServerMsg::clone(&end));
                self.playing = None;
            }
        }
        frames
    }
}

pub(super) fn follow(host: &Host, client: Option<u64>, wire: &mut Wire) -> io::Result<ServerMsg> {
    let leader = || {
        client
            .ok_or_else(|| "follow needs a greeted connection".to_string())
            .and_then(|client| host.clients.leader_session(client))
    };
    if let Err(message) = leader() {
        return Ok(ServerMsg::Error { message });
    }
    let recording = |key: &SessionKey| host.sessions.get(key)?.sink.recording();
    let label = |id: &ThreadId| label_in(&thread_dir(&config_root(&host.store_dir), id), id);
    let mut follow = Follow::default();
    let mut probe = HoldProbe::new(wire.timeout);
    while !host.draining() && probe.check(wire) == Contact::Up {
        for frame in follow.step(leader().ok(), &recording, &label) {
            write_frame(wire.writer, wire.id, &frame)?;
        }
        thread::sleep(TICK);
    }
    Ok(ServerMsg::Done {
        message: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::turn_event::TurnEvent;
    use serde_json::{json, Value};

    fn thread(name: &str) -> SessionKey {
        SessionKey::Thread(ThreadId::parse(name).unwrap())
    }

    fn notice(text: &str) -> ServerMsg {
        ServerMsg::Notice { text: text.into() }
    }

    fn turn(sent: &str) -> Arc<Recording> {
        Arc::new(Recording::new(1, sent))
    }

    fn stepped(
        follow: &mut Follow,
        leader: Option<SessionKey>,
        turns: &[(SessionKey, Arc<Recording>)],
    ) -> Vec<Value> {
        let recording = |key: &SessionKey| {
            let found = turns.iter().rev().find(|(session, _)| session == key);
            found.map(|(_, turn)| Arc::clone(turn))
        };
        follow
            .step(leader, &recording, &|id| ThreadLabel::of(id))
            .iter()
            .map(|frame| serde_json::to_value(frame).unwrap())
            .collect()
    }

    fn following(thread: Option<&str>) -> Value {
        json!({"type": "following", "thread": thread})
    }

    fn watching(sent: &str) -> Value {
        json!({"type": "watching", "sent": sent})
    }

    fn noted(text: &str) -> Value {
        json!({"type": "notice", "text": text})
    }

    #[test]
    fn a_follower_plays_each_new_turn_once_from_its_start() {
        let mut follow = Follow::default();
        let main = Some(SessionKey::Main);
        assert_eq!(stepped(&mut follow, main.clone(), &[]), [following(None)]);
        assert!(stepped(&mut follow, main.clone(), &[]).is_empty());
        let first = turn("hello");
        first.push(notice("a"), true);
        let turns = [(SessionKey::Main, Arc::clone(&first))];
        assert_eq!(
            stepped(&mut follow, main.clone(), &turns),
            [watching("hello"), noted("a")]
        );
        assert!(stepped(&mut follow, main.clone(), &turns).is_empty());
        first.push(
            ServerMsg::Turn {
                event: TurnEvent::Idle,
            },
            false,
        );
        first.finish(ServerMsg::TurnDone);
        let rest = stepped(&mut follow, main.clone(), &turns);
        assert_eq!(rest.len(), 2, "{rest:?}");
        assert_eq!(rest[1], json!({"type": "turn_done"}));
        assert!(stepped(&mut follow, main.clone(), &turns).is_empty());
        let turns = [(SessionKey::Main, turn("again"))];
        assert_eq!(stepped(&mut follow, main, &turns), [watching("again")]);
    }

    #[test]
    fn a_turn_that_ended_before_the_follower_came_is_not_played_and_a_running_one_is() {
        let ended = turn("old");
        ended.push(notice("a"), true);
        ended.finish(ServerMsg::TurnDone);
        let turns = [(SessionKey::Main, ended)];
        let mut follow = Follow::default();
        let main = Some(SessionKey::Main);
        assert_eq!(
            stepped(&mut follow, main.clone(), &turns),
            [following(None)]
        );
        assert!(stepped(&mut follow, main.clone(), &turns).is_empty());
        let running = turn("now");
        running.push(notice("b"), true);
        let turns = [(SessionKey::Main, running)];
        assert_eq!(
            stepped(&mut Follow::default(), main, &turns),
            [following(None), watching("now"), noted("b")]
        );
    }

    #[test]
    fn a_follower_moves_with_the_prompt_pane_and_stays_when_it_leaves() {
        let mut follow = Follow::default();
        stepped(&mut follow, Some(SessionKey::Main), &[]);
        assert_eq!(
            stepped(&mut follow, Some(thread("t1")), &[]),
            [following(Some("t1"))]
        );
        let turns = [
            (SessionKey::Main, turn("on main")),
            (thread("t1"), turn("on t1")),
        ];
        assert_eq!(stepped(&mut follow, None, &turns), [watching("on t1")]);
        assert!(stepped(&mut follow, Some(SessionKey::Main), &turns).is_empty());
        turns[1].1.finish(ServerMsg::TurnDone);
        assert_eq!(
            stepped(&mut follow, Some(SessionKey::Main), &turns),
            [json!({"type": "turn_done"})]
        );
        assert_eq!(
            stepped(&mut follow, Some(SessionKey::Main), &turns),
            [following(None), watching("on main")]
        );
    }

    #[test]
    fn two_followers_of_one_session_get_the_same_frames() {
        let shared = turn("both");
        shared.push(notice("a"), true);
        shared.finish(ServerMsg::TurnDone);
        let running = turn("next");
        running.push(notice("b"), true);
        let (mut one, mut two) = (Follow::default(), Follow::default());
        let main = Some(SessionKey::Main);
        for turns in [[(SessionKey::Main, shared)], [(SessionKey::Main, running)]] {
            let first = stepped(&mut one, main.clone(), &turns);
            assert_eq!(first, stepped(&mut two, main.clone(), &turns));
            assert!(!first.is_empty());
        }
    }
}
