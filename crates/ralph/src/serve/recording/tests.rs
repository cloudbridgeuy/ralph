use super::*;
use ralph_core::turn_event::{TurnEvent, TurnSink};
use ralph_server::chat::serve_proto::decode_frame;
use serde_json::{json, Value};
use std::io::Write;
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

fn played(sink: &SocketSink, wanted: Option<u64>) -> Vec<Value> {
    let (writer, seen) = client();
    let reply = watch(sink, wanted, 5, &writer).unwrap();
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
    assert_eq!(played(&sink, Some(7)), whole("go", "hi"));
    run(&sink, 8, sender);
    assert_eq!(played(&sink, Some(7)), nothing());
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
        let watcher = scope.spawn(move || watch(sink, None, 5, &writer).unwrap());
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
    assert_eq!(played(&sink, None), whole("go", "hi"));
}

#[test]
fn a_played_turn_is_not_played_to_the_next_fresh_client() {
    let sink = SocketSink::default();
    run(&sink, 7, sender_that_left());
    assert_eq!(
        (played(&sink, None), played(&sink, None)),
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
        let watcher = scope.spawn(move || watch(sink, Some(7), 5, &writer).unwrap());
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
