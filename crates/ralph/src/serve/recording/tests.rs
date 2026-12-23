use super::*;
use crate::serve::held::held_asks;
use crate::serve::open::{chat_ask, serve_output, ChatAsk};
use ralph_core::chat_process::SessionKey;
use ralph_core::turn_event::{TurnEvent, TurnSink};
use ralph_core::worker::{decode_line, Classes, ClaudeLine, Grants};
use ralph_server::chat::serve_proto::decode_frame;
use ralph_server::subprocess::{Outcome, OutputGate};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

struct Frames(Sender<Value>);

impl Write for Frames {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let line = std::str::from_utf8(buf).map_err(io::Error::other)?;
        let frame = decode_frame::<ServerMsg>(line.trim_end()).map_err(io::Error::other)?;
        let body = serde_json::to_value(frame.body)?;
        self.0.send(body).map_err(io::Error::other)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn client() -> (Writer, Receiver<Value>) {
    let (frames, seen) = channel();
    (Arc::new(Mutex::new(Frames(frames))), seen)
}

fn sender_that_left() -> Writer {
    client().0
}

fn said(text: &str) -> TurnEvent {
    TurnEvent::Warning(text.into())
}

fn turn(text: &str) -> Value {
    json!({"type": "turn", "event": {"Warning": text}})
}

fn watching(sent: &str) -> Value {
    json!({"type": "watching", "sent": sent})
}

fn rebind(request: u64, from: usize) -> WatchMode {
    WatchMode::Rebind {
        request,
        from: TurnCursor(from),
    }
}

fn played(sink: &SocketSink, mode: WatchMode) -> Vec<Value> {
    let (writer, seen) = client();
    let reply = watch(sink, mode, 5, &writer, Vec::new).unwrap();
    drop(writer);
    seen.iter()
        .chain([serde_json::to_value(reply).unwrap()])
        .collect()
}

fn nothing() -> Vec<Value> {
    vec![json!({"type": "done", "message": ""})]
}

fn whole(sent: &str, text: &str) -> Vec<Value> {
    vec![watching(sent), turn(text), json!({"type": "turn_done"})]
}

fn end(sink: &SocketSink) {
    end_turn(Some(sink), || Ok(()), Ok(ServerMsg::TurnDone));
}

fn run(sink: &SocketSink, request: u64, sender: Writer) {
    sink.start(request, "go");
    sink.bind(request, sender);
    sink.emit(said("hi"));
    sink.unbind();
    end(sink);
}

#[test]
fn an_ended_turn_is_kept_until_the_next_one() {
    let sink = SocketSink::default();
    let (sender, _seen) = client();
    run(&sink, 7, sender.clone());
    assert_eq!(played(&sink, rebind(7, 0)), whole("go", "hi"));
    run(&sink, 8, sender);
    assert_eq!(played(&sink, rebind(7, 0)), nothing());
}

#[test]
fn a_watcher_gets_the_start_then_the_live_frames_then_the_end() {
    let sink = SocketSink::default();
    sink.start(7, "go");
    sink.bind(7, sender_that_left());
    sink.emit(said("before"));
    let (writer, seen) = client();
    let frames = thread::scope(|scope| {
        let sink = &sink;
        let watcher =
            scope.spawn(move || watch(sink, WatchMode::Observe, 5, &writer, Vec::new).unwrap());
        let mut frames: Vec<Value> = seen.iter().take(2).collect();
        sink.emit(said("after"));
        end(sink);
        let reply = watcher.join().unwrap();
        frames.extend(seen.iter());
        frames.push(serde_json::to_value(reply).unwrap());
        frames
    });
    assert_eq!(
        frames,
        [
            watching("go"),
            turn("before"),
            turn("after"),
            json!({"type": "turn_done"})
        ]
    );
}

#[test]
fn a_turn_whose_sender_is_gone_is_kept() {
    let sink = SocketSink::default();
    run(&sink, 7, sender_that_left());
    assert_eq!(played(&sink, WatchMode::Observe), whole("go", "hi"));
}

#[test]
fn a_played_turn_is_not_played_to_the_next_fresh_client() {
    let sink = SocketSink::default();
    run(&sink, 7, sender_that_left());
    assert_eq!(
        (
            played(&sink, WatchMode::Observe),
            played(&sink, WatchMode::Observe)
        ),
        (whole("go", "hi"), nothing())
    );
}

#[test]
fn a_late_end_does_not_close_the_next_turn() {
    let sink = SocketSink::default();
    sink.start(7, "go");
    let (writer, seen) = client();
    let reply = thread::scope(|scope| {
        let sink = &sink;
        let watcher = scope.spawn(move || watch(sink, rebind(7, 0), 5, &writer, Vec::new).unwrap());
        seen.iter().take(1).for_each(drop);
        let next = || {
            sink.start(8, "next");
            Ok(())
        };
        end_turn(Some(sink), next, Ok(ServerMsg::TurnDone));
        watcher.join().unwrap()
    });
    assert!(matches!(reply, ServerMsg::TurnDone));
    assert!(sink.playing(None).is_some(), "the next turn was closed");
}

#[test]
fn the_slot_is_free_before_the_watcher_sees_the_end() {
    let sink = SocketSink::default();
    sink.start(7, "go");
    let mut running_when_freed = false;
    let free = || {
        running_when_freed = sink.playing(None).is_some();
        Ok(())
    };
    end_turn(Some(&sink), free, Ok(ServerMsg::TurnDone));
    assert_eq!(
        (running_when_freed, sink.playing(None).is_some()),
        (true, false)
    );
}

fn main_ask() -> ChatAsk {
    chat_ask(&SessionKey::Main, Path::new(""))
}

fn asking_turn(sender: Writer) -> (Arc<SocketSink>, Arc<OutputGate>) {
    let sink = Arc::new(SocketSink::default());
    let output = serve_output(
        Arc::clone(&sink),
        Grants::default(),
        ralph_core::worker::PermissionMode::Ask,
        main_ask(),
    );
    sink.start(7, "go");
    sink.bind(7, sender);
    (sink, output.gate)
}

fn raise(gate: &OutputGate) -> bool {
    let line = json!({"type": "control_request", "request_id": "r", "request": {
        "subtype": "can_use_tool",
        "tool_name": "mcp__mcptools__execute",
        "input": {"allowWrites": true},
    }});
    let ClaudeLine::Permission(ask) = decode_line(&line.to_string()) else {
        panic!("not a permission request");
    };
    gate.request_permission(ask, Classes::default())
}

fn asks(frames: impl IntoIterator<Item = Value>) -> usize {
    frames
        .into_iter()
        .filter(|frame| frame["type"] == "chat_ask")
        .count()
}

fn raise_before(watchers: usize, sink: &SocketSink, gate: &OutputGate) -> (bool, Vec<usize>) {
    thread::scope(|scope| {
        let watching: Vec<_> = (0..watchers)
            .map(|_| {
                let (writer, seen) = client();
                let watcher =
                    scope.spawn(move || watch(sink, WatchMode::Observe, 5, &writer, Vec::new));
                seen.iter().take(1).for_each(drop);
                (watcher, seen)
            })
            .collect();
        let raised = raise(gate);
        end(sink);
        let seen = watching.into_iter().map(|(watcher, seen)| {
            watcher.join().unwrap().unwrap();
            asks(seen)
        });
        (raised, seen.collect())
    })
}

#[test]
fn an_ask_goes_to_the_watcher_when_the_sender_is_gone() {
    let (sink, gate) = asking_turn(sender_that_left());
    assert_eq!(raise_before(1, &sink, &gate), (true, vec![1]));
}

#[test]
fn an_ask_goes_to_every_watcher() {
    let (sink, gate) = asking_turn(sender_that_left());
    assert_eq!(raise_before(2, &sink, &gate).1, [1, 1]);
}

#[test]
fn an_ask_with_a_live_sender_also_reaches_the_watcher() {
    let (sender, seen) = client();
    let (sink, gate) = asking_turn(sender);
    let (_, watched) = raise_before(1, &sink, &gate);
    assert_eq!((asks(seen.try_iter()), watched), (1, vec![1]));
}

#[test]
fn a_watcher_that_leaves_keeps_the_ask_held() {
    let (sink, gate) = asking_turn(sender_that_left());
    let (writer, seen) = client();
    let left = thread::scope(|scope| {
        let watcher = scope.spawn(|| watch(&sink, WatchMode::Observe, 5, &writer, Vec::new));
        seen.iter().take(1).for_each(drop);
        raise(&gate);
        drop(seen);
        sink.emit(said("more"));
        watcher.join().unwrap().is_err()
    });
    assert_eq!((left, gate.held().len()), (true, 1));
}

#[test]
fn a_new_watcher_gets_the_held_asks() {
    let (sender, _seen) = client();
    let (sink, gate) = asking_turn(sender);
    raise(&gate);
    end(&sink);
    let (writer, seen) = client();
    watch(&sink, rebind(7, 0), 5, &writer, || {
        held_asks(&gate, &main_ask())
    })
    .unwrap();
    assert_eq!(asks(seen.try_iter()), 1);
}

#[test]
fn an_ask_nobody_gets_is_denied() {
    let (_sink, gate) = asking_turn(sender_that_left());
    assert_eq!((raise(&gate), gate.held().len()), (false, 0));
}

#[test]
fn the_second_answer_is_refused() {
    let (sender, _seen) = client();
    let (_sink, gate) = asking_turn(sender);
    raise(&gate);
    let token = gate.held()[0].request_id.clone();
    gate.answer_permission(&token, "allow_once");
    let second = gate.answer_permission(&token, "allow_once");
    assert!(matches!(second, Outcome::Refused(_)));
}

#[test]
fn an_ask_is_not_recorded() {
    let (sender, _seen) = client();
    let (sink, gate) = asking_turn(sender);
    raise(&gate);
    end(&sink);
    assert_eq!(asks(played(&sink, rebind(7, 0))), 0);
}

#[test]
fn a_cut_notice_has_no_request_id() {
    let sink = SocketSink::default();
    sink.start(7, "go");
    for _ in 0..5 {
        sink.emit(said(&"x".repeat(1024 * 1024)));
    }
    end(&sink);
    let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
    let writer: Writer = buffer.clone();
    watch(&sink, rebind(7, 0), 5, &writer, Vec::new).unwrap();
    let written = String::from_utf8(buffer.lock().unwrap().clone()).unwrap();
    let ids: Vec<u64> = written
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|frame| frame["body"]["type"] == "notice")
        .map(|frame| frame["id"].as_u64().unwrap())
        .collect();
    assert_eq!(ids, [0]);
}

#[test]
fn a_rebind_plays_only_frames_after_its_cursor() {
    let sink = SocketSink::default();
    sink.start(7, "go");
    for text in ["a", "b", "c"] {
        sink.emit(said(text));
    }
    end(&sink);
    assert_eq!(played(&sink, rebind(7, 2)), whole("go", "c"));
}

#[test]
fn a_cursor_past_the_end_gets_only_newer_frames() {
    let sink = SocketSink::default();
    sink.start(7, "go");
    sink.emit(said("old"));
    let (writer, seen) = client();
    let frames = thread::scope(|scope| {
        let sink = &sink;
        scope.spawn(move || watch(sink, rebind(7, 2), 5, &writer, Vec::new).unwrap());
        let mut frames: Vec<Value> = seen.iter().take(1).collect();
        sink.emit(said("sent"));
        sink.emit(said("new"));
        end(sink);
        frames.extend(seen.iter());
        frames
    });
    assert_eq!(frames, [watching("go"), turn("new")]);
}

#[test]
fn a_cursor_past_the_end_still_gets_the_end() {
    let sink = SocketSink::default();
    run(&sink, 7, sender_that_left());
    assert_eq!(
        played(&sink, rebind(7, 9)),
        [watching("go"), json!({"type": "turn_done"})]
    );
}

#[test]
fn a_rebind_before_the_kept_frames_says_so() {
    let sink = SocketSink::default();
    sink.start(7, "go");
    for _ in 0..10 {
        sink.emit(said(&"x".repeat(512 * 1024)));
    }
    end(&sink);
    let cut = |from| {
        played(&sink, rebind(7, from))
            .iter()
            .filter(|frame| frame["type"] == "notice")
            .count()
    };
    assert_eq!((cut(1), cut(5)), (1, 0));
}

#[test]
fn a_rebind_to_an_older_turn_finds_nothing() {
    let sink = SocketSink::default();
    run(&sink, 7, sender_that_left());
    sink.start(8, "next");
    assert_eq!(played(&sink, rebind(7, 0)), nothing());
}
