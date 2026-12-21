use super::ask::Wire;
use super::clients::write_frame;
use super::liveness::{Contact, HoldProbe};
use super::recording::{Recording, CUT};
use super::Host;
use crate::chat::thread::{label_in, thread_dir};
use ralph_core::chat_pair::{presence_line, thread_facts, LastTurn, PairId, PairRole};
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_status::Status;
use ralph_core::chat_thread::{config_root, ThreadId, ThreadLabel};
use ralph_core::serve_supervisor::SHUTTING_DOWN;
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::serve_proto::{FollowMark, ServerMsg};
use std::collections::HashMap;
use std::io;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const TICK: Duration = Duration::from_millis(20);
const SENT_CHARS: usize = 80;

struct Sources<'a> {
    recording: &'a dyn Fn(&SessionKey) -> Option<Arc<Recording>>,
    label: &'a dyn Fn(&ThreadId) -> ThreadLabel,
    status: &'a dyn Fn(&SessionKey) -> Status,
}

fn last_turn(turn: Option<&Arc<Recording>>) -> LastTurn {
    match turn {
        None => LastTurn::None,
        Some(turn) if turn.page(usize::MAX).end.is_some() => LastTurn::Done {
            sent: turn
                .sent()
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(SENT_CHARS)
                .collect(),
        },
        Some(_) => LastTurn::Running,
    }
}

#[derive(Default)]
struct Parked {
    seen: Option<Arc<Recording>>,
    playing: Option<(Arc<Recording>, usize)>,
}

#[derive(Default)]
struct Follow {
    session: Option<SessionKey>,
    seen: Option<Arc<Recording>>,
    playing: Option<(Arc<Recording>, usize)>,
    present: Option<bool>,
    resume: Option<FollowMark>,
    parked: HashMap<SessionKey, Parked>,
}

impl Follow {
    fn resumed(
        &mut self,
        next: &SessionKey,
        recording: &dyn Fn(&SessionKey) -> Option<Arc<Recording>>,
    ) -> bool {
        let Some(mark) = self.resume.take() else {
            return false;
        };
        let Some(turn) = recording(next).filter(|turn| turn.turn() == mark.turn) else {
            return false;
        };
        self.session = Some(next.clone());
        self.seen = Some(Arc::clone(&turn));
        self.playing = (!mark.done).then_some((turn, mark.frames));
        true
    }

    fn step(&mut self, leader: Option<SessionKey>, sources: &Sources<'_>) -> Vec<ServerMsg> {
        let recording = sources.recording;
        let mut frames = Vec::new();
        if let Some(next) = leader.filter(|next| self.session.as_ref() != Some(next)) {
            if !self.resumed(&next, recording) {
                frames.extend(self.switch(next, sources));
            }
        }
        if self.playing.is_none() {
            let chained = self.seen.as_ref().and_then(|seen| seen.next());
            let current = chained.or_else(|| self.session.as_ref().and_then(recording));
            let seen = |turn: &Arc<Recording>| {
                self.seen
                    .as_ref()
                    .is_some_and(|seen| Arc::ptr_eq(seen, turn))
            };
            if let Some(turn) = current.filter(|turn| !seen(turn)) {
                let sent = turn.sent().to_string();
                frames.push(ServerMsg::Watching { sent, turn: None });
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

    fn switch(&mut self, next: SessionKey, sources: &Sources<'_>) -> Vec<ServerMsg> {
        if let Some(left) = self.session.take() {
            let parked = Parked {
                seen: self.seen.take(),
                playing: self.playing.take(),
            };
            self.parked.insert(left, parked);
        }
        let turn = (sources.recording)(&next);
        let mut frames = vec![ServerMsg::Following {
            thread: match &next {
                SessionKey::Main => None,
                SessionKey::Thread(id) => Some((sources.label)(id)),
            },
            facts: Some(thread_facts(
                &(sources.status)(&next),
                last_turn(turn.as_ref()),
            )),
        }];
        match self.parked.remove(&next) {
            Some(parked) => {
                self.seen = parked.seen;
                self.playing = parked.playing;
                if let Some((turn, _)) = &self.playing {
                    let sent = turn.sent().to_string();
                    frames.push(ServerMsg::Watching { sent, turn: None });
                }
            }
            None => self.seen = turn.filter(|turn| turn.page(usize::MAX).end.is_some()),
        }
        self.session = Some(next);
        frames
    }

    fn rejoin(&mut self, present: bool) {
        if self.playing.is_none() && self.present == Some(false) && present {
            self.session = None;
        }
    }

    fn presence(&mut self, id: &PairId, present: bool) -> Option<ServerMsg> {
        if self.playing.is_some() {
            return None;
        }
        let line = presence_line(id, self.present, present);
        self.present = Some(present);
        line.map(|text| ServerMsg::Notice { text })
    }

    fn marked(&self, frame: ServerMsg) -> ServerMsg {
        match frame {
            ServerMsg::Watching { sent, .. } => ServerMsg::Watching {
                sent,
                turn: self.seen.as_ref().map(|turn| turn.turn()),
            },
            frame => frame,
        }
    }
}

pub(super) fn follow(
    host: &Host,
    client: Option<u64>,
    wire: &mut Wire,
    resume: Option<FollowMark>,
) -> io::Result<Option<ServerMsg>> {
    let seat = client.and_then(|client| host.clients.seat(client));
    let (Some(client), Some(seat)) = (client, seat.filter(|seat| seat.role == PairRole::Output))
    else {
        return Ok(Some(ServerMsg::Error {
            message: "follow needs a pair claim with the output role".to_string(),
        }));
    };
    let follow = Follow {
        resume,
        ..Follow::default()
    };
    host.clients.start_feed(client);
    let followed = play(host, client, wire, follow, &seat.id);
    host.clients.stop_feed(client);
    if followed? == Contact::Gone {
        return Ok(None);
    }
    let message = match host.draining() {
        true => SHUTTING_DOWN.to_string(),
        false => String::new(),
    };
    Ok(Some(ServerMsg::Done { message }))
}

fn play(
    host: &Host,
    client: u64,
    wire: &mut Wire,
    mut follow: Follow,
    id: &PairId,
) -> io::Result<Contact> {
    let recording = |key: &SessionKey| host.sessions.get(key)?.sink.recording();
    let label = |id: &ThreadId| label_in(&thread_dir(&config_root(&host.store_dir), id), id);
    let status = |key: &SessionKey| {
        let open = host.sessions.get(key);
        open.map(|open| open.session.status()).unwrap_or_default()
    };
    let sources = Sources {
        recording: &recording,
        label: &label,
        status: &status,
    };
    let mut probe = HoldProbe::new(wire.timeout);
    loop {
        if host.draining() {
            return Ok(Contact::Ended);
        }
        let contact = probe.check(wire);
        if contact != Contact::Up {
            return Ok(contact);
        }
        let leader = host.clients.leader_session(client).ok();
        let present = leader.is_some();
        follow.rejoin(present);
        let mut frames = follow.step(leader, &sources);
        frames.extend(follow.presence(id, present));
        frames.extend(
            host.clients
                .take_feed(client)
                .into_iter()
                .map(ServerMsg::Screen),
        );
        for frame in frames {
            write_frame(wire.writer, wire.id, &follow.marked(frame))?;
        }
        thread::sleep(TICK);
    }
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

    fn without_facts(frame: &ServerMsg) -> Value {
        let mut value = serde_json::to_value(frame).unwrap();
        if let Some(fields) = value.as_object_mut() {
            fields.remove("facts");
        }
        value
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
        let sources = Sources {
            recording: &recording,
            label: &|id| ThreadLabel::of(id),
            status: &|_| Status::default(),
        };
        follow
            .step(leader, &sources)
            .iter()
            .map(without_facts)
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
    fn a_follower_gets_the_turn_state_of_the_thread_it_arrives_on() {
        let ended = turn(&format!("bump the proto version\n{}", "x".repeat(90)));
        ended.finish(ServerMsg::TurnDone);
        let long = turn(&"y".repeat(100));
        long.finish(ServerMsg::TurnDone);
        let turns = [
            (SessionKey::Main, ended),
            (thread("t1"), turn("now")),
            (thread("t3"), long),
        ];
        let recording = |key: &SessionKey| {
            let found = turns.iter().find(|(session, _)| session == key);
            found.map(|(_, turn)| Arc::clone(turn))
        };
        let status = |key: &SessionKey| Status {
            unread: usize::from(*key == SessionKey::Main) * 3,
            ..Status::default()
        };
        let sources = Sources {
            recording: &recording,
            label: &|id| ThreadLabel::of(id),
            status: &status,
        };
        let facts = |leader: SessionKey| {
            let frames = Follow::default().step(Some(leader), &sources);
            serde_json::to_value(&frames[0]).unwrap()["facts"].clone()
        };
        let quiet = json!({"running": 0, "blocked": 0});
        assert_eq!(
            facts(SessionKey::Main),
            json!({"last": {"turn": "done", "sent": "bump the proto version"},
                   "workers": quiet, "unread": 3})
        );
        assert_eq!(
            facts(thread("t1")),
            json!({"last": {"turn": "running"}, "workers": quiet, "unread": 0})
        );
        assert_eq!(facts(thread("t2"))["last"], json!({"turn": "none"}));
        assert_eq!(facts(thread("t3"))["last"]["sent"], json!("y".repeat(80)));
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
    }

    #[test]
    fn a_follower_leaves_a_playing_turn_when_the_prompt_pane_switches() {
        let mut follow = Follow::default();
        let held = turn("hold");
        held.push(notice("a1"), true);
        let turns = [(SessionKey::Main, Arc::clone(&held))];
        assert_eq!(
            stepped(&mut follow, Some(SessionKey::Main), &turns),
            [following(None), watching("hold"), noted("a1")]
        );
        assert_eq!(
            stepped(&mut follow, Some(thread("t1")), &turns),
            [following(Some("t1"))]
        );
        held.push(notice("a2"), true);
        assert!(stepped(&mut follow, Some(thread("t1")), &turns).is_empty());
    }

    #[test]
    fn back_on_main_a_follower_plays_the_rest_of_the_turn_it_left() {
        let mut follow = Follow::default();
        let held = turn("hold");
        held.push(notice("a1"), true);
        let turns = [(SessionKey::Main, Arc::clone(&held))];
        stepped(&mut follow, Some(SessionKey::Main), &turns);
        stepped(&mut follow, Some(thread("t1")), &turns);
        held.push(notice("a2"), true);
        assert_eq!(
            stepped(&mut follow, Some(SessionKey::Main), &turns),
            [following(None), watching("hold"), noted("a2")]
        );
        held.finish(ServerMsg::TurnDone);
        assert_eq!(
            stepped(&mut follow, Some(SessionKey::Main), &turns),
            [json!({"type": "turn_done"})]
        );
    }

    fn main_sink_step(
        follow: &mut Follow,
        sink: &super::super::sink::SocketSink,
        leader: SessionKey,
    ) -> Vec<Value> {
        let recording = |key: &SessionKey| (*key == SessionKey::Main).then(|| sink.recording())?;
        let sources = Sources {
            recording: &recording,
            label: &|id| ThreadLabel::of(id),
            status: &|_| Status::default(),
        };
        follow
            .step(Some(leader), &sources)
            .iter()
            .map(without_facts)
            .collect()
    }

    #[test]
    fn back_on_main_a_follower_plays_turns_that_ended_while_away_in_order() {
        let sink = super::super::sink::SocketSink::default();
        let mut follow = Follow::default();
        let mut step = |leader| main_sink_step(&mut follow, &sink, leader);
        assert_eq!(step(SessionKey::Main), [following(None)]);
        sink.start(1, "a");
        sink.record(notice("a1"));
        sink.recording().unwrap().finish(ServerMsg::TurnDone);
        let done = json!({"type": "turn_done"});
        assert_eq!(
            step(SessionKey::Main),
            [watching("a"), noted("a1"), done.clone()]
        );
        assert_eq!(step(thread("t1")), [following(Some("t1"))]);
        for (id, sent) in [(2, "b"), (3, "c")] {
            sink.start(id, sent);
            sink.record(notice(&format!("{sent}1")));
            sink.recording().unwrap().finish(ServerMsg::TurnDone);
        }
        let played: Vec<Value> = (0..4).flat_map(|_| step(SessionKey::Main)).collect();
        assert_eq!(
            played,
            [
                following(None),
                watching("b"),
                noted("b1"),
                done.clone(),
                watching("c"),
                noted("c1"),
                done
            ]
        );
    }

    #[test]
    fn a_follower_new_to_a_session_still_skips_an_ended_turn() {
        let ended = turn("old");
        ended.push(notice("a"), true);
        ended.finish(ServerMsg::TurnDone);
        let turns = [(SessionKey::Main, ended)];
        let mut follow = Follow::default();
        stepped(&mut follow, Some(thread("t1")), &turns);
        assert_eq!(
            stepped(&mut follow, Some(SessionKey::Main), &turns),
            [following(None)]
        );
        assert!(stepped(&mut follow, Some(SessionKey::Main), &turns).is_empty());
    }

    #[derive(Clone, Copy, Debug)]
    enum Move {
        Main,
        Side,
        Push,
        Finish,
        Start,
    }

    const MOVES: [Move; 5] = [
        Move::Main,
        Move::Side,
        Move::Push,
        Move::Finish,
        Move::Start,
    ];

    fn orders(length: u32) -> impl Iterator<Item = Vec<Move>> {
        (0..MOVES.len().pow(length)).map(move |mut code| {
            (0..length)
                .map(|_| {
                    let pick = MOVES[code % MOVES.len()];
                    code /= MOVES.len();
                    pick
                })
                .collect()
        })
    }

    fn noticed(frames: &[Value]) -> impl Iterator<Item = String> + '_ {
        frames
            .iter()
            .filter(|frame| frame["type"] == "notice")
            .filter_map(|frame| frame["text"].as_str().map(str::to_string))
    }

    fn replayed(moves: &[Move]) -> (Vec<String>, Vec<String>) {
        let sink = super::super::sink::SocketSink::default();
        sink.start(0, "t0");
        sink.recording().unwrap().finish(ServerMsg::TurnDone);
        let mut follow = Follow::default();
        let mut leader = SessionKey::Main;
        let mut frames = main_sink_step(&mut follow, &sink, leader.clone());
        let (mut pushed, mut turns, mut running) = (Vec::new(), 0, false);
        for step in moves {
            match step {
                Move::Main => leader = SessionKey::Main,
                Move::Side => leader = thread("t1"),
                Move::Push if running => {
                    let text = format!("n{}", pushed.len());
                    sink.record(notice(&text));
                    pushed.push(text);
                }
                Move::Finish if running => {
                    sink.recording().unwrap().finish(ServerMsg::TurnDone);
                    running = false;
                }
                Move::Start if !running => {
                    turns += 1;
                    sink.start(turns, &format!("t{turns}"));
                    running = true;
                }
                Move::Push | Move::Finish | Move::Start => {}
            }
            frames.extend(main_sink_step(&mut follow, &sink, leader.clone()));
        }
        for _ in 0..=moves.len() {
            frames.extend(main_sink_step(&mut follow, &sink, SessionKey::Main));
        }
        (noticed(&frames).collect(), pushed)
    }

    #[test]
    fn every_order_of_switches_and_frames_plays_each_frame_once() {
        for length in 0..=7 {
            for moves in orders(length) {
                let (played, pushed) = replayed(&moves);
                assert_eq!(played, pushed, "{moves:?}");
            }
        }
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

    #[test]
    fn a_turn_that_starts_and_ends_while_the_last_one_plays_is_played_in_full_and_in_order() {
        let sink = super::super::sink::SocketSink::default();
        let mut follow = Follow::default();
        let step = |follow: &mut Follow| -> Vec<Value> {
            let sources = Sources {
                recording: &|_| sink.recording(),
                label: &|id| ThreadLabel::of(id),
                status: &|_| Status::default(),
            };
            follow
                .step(Some(SessionKey::Main), &sources)
                .iter()
                .map(without_facts)
                .collect()
        };
        assert_eq!(step(&mut follow), [following(None)]);
        sink.start(1, "a");
        sink.record(notice("a1"));
        assert_eq!(step(&mut follow), [watching("a"), noted("a1")]);
        sink.record(notice("a2"));
        sink.recording().unwrap().finish(ServerMsg::TurnDone);
        sink.start(2, "b");
        sink.record(notice("b1"));
        sink.recording().unwrap().finish(ServerMsg::TurnDone);
        sink.start(3, "c");
        sink.record(notice("c1"));
        let played: Vec<Value> = (0..8).flat_map(|_| step(&mut follow)).collect();
        let done = json!({"type": "turn_done"});
        assert_eq!(
            played,
            [
                noted("a2"),
                done.clone(),
                watching("b"),
                noted("b1"),
                done,
                watching("c"),
                noted("c1")
            ]
        );
    }

    #[test]
    fn a_follower_gone_quiet_past_the_liveness_window_gets_no_done_frame() {
        use super::super::clients::client_writer;
        use ralph_core::chat_pair::PairSeat;
        use ralph_core::serve_supervisor::Supervisor;
        use ralph_server::chat::serve_proto::{hello_reply, VERSION};
        use ralph_server::chat::serve_stream::ServeStream;
        use std::io::BufReader;
        use std::os::unix::net::UnixStream;

        let dir = tempfile::tempdir().unwrap();
        let host = Host::over(dir.path().to_path_buf(), Supervisor::start().0);
        let (server, _quiet_peer) = UnixStream::pair().unwrap();
        let mut reader = BufReader::new(ServeStream::from(server.try_clone().unwrap()));
        let writer = client_writer(server);
        let client = host
            .clients
            .greet(&writer, 1, &hello_reply(VERSION))
            .unwrap();
        let seat = PairSeat {
            id: PairId::parse("calm-otter").unwrap(),
            role: PairRole::Output,
        };
        host.clients.claim_pair(client, seat).unwrap();
        let mut wire = Wire {
            id: 1,
            reader: &mut reader,
            writer: &writer,
            timeout: Duration::from_millis(100),
        };
        let reply = follow(&host, Some(client), &mut wire, None).unwrap();
        assert!(
            reply.is_none(),
            "a follower judged gone must not be told the follow ended: {}",
            serde_json::to_string(&reply).unwrap()
        );
    }
}
