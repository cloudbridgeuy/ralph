use super::hold::signal;
use super::*;

const ENDS: [&str; 4] = ["turn_done", "screen", "done", "error"];

fn kind(frame: &Value) -> &str {
    frame["body"]["type"].as_str().unwrap_or_default()
}

fn kinds(frames: &[Value]) -> Vec<&str> {
    frames.iter().map(kind).collect()
}

fn rebind(request: u64, from: usize) -> Value {
    let mode = json!({"rebind": {"request": request, "from": from}});
    json!({"type": "watch", "thread": null, "mode": mode})
}

struct Raw {
    stream: UnixStream,
    replies: BufReader<UnixStream>,
}

impl Raw {
    fn ask(&mut self, id: u64, body: &Value) {
        let frame = json!({"v": VERSION, "id": id, "body": body});
        writeln!(&self.stream, "{frame}").expect("write frame");
    }

    fn frame(&mut self) -> Value {
        let mut line = String::new();
        self.replies.read_line(&mut line).expect("read frame");
        serde_json::from_str(&line).expect("frame")
    }

    fn until(&mut self, wanted: &[&str]) -> Vec<Value> {
        let mut frames = Vec::new();
        let deadline = Instant::now() + DEADLINE;
        loop {
            assert!(Instant::now() < deadline, "no {wanted:?} in {frames:?}");
            let frame = self.frame();
            let last = wanted.contains(&kind(&frame));
            frames.push(frame);
            if last {
                return frames;
            }
        }
    }
}

impl Fixture {
    fn raw(&self) -> Raw {
        let stream = UnixStream::connect(&self.socket).expect("connect");
        stream.set_read_timeout(Some(DEADLINE)).expect("timeout");
        let replies = BufReader::new(stream.try_clone().expect("stream"));
        let mut raw = Raw { stream, replies };
        raw.ask(1, &json!({"type": "hello", "proto": VERSION}));
        raw.until(&["hello"]);
        raw
    }

    fn sent_then_dropped(&self, id: u64, text: &str) {
        self.raw().ask(
            id,
            &json!({"type": "send", "target": "attached", "text": text}),
        );
        self.turns_hold(text);
    }
}

#[test]
fn a_next_step_is_kept_for_a_sender_that_left() {
    let fixture = Fixture::start();
    fixture.sent_then_dropped(40, "HOLDTURN NEXTSTEP");
    let mut back = fixture.raw();
    back.ask(41, &rebind(40, 0));
    back.until(&["watching"]);
    fixture.release();
    let frames = back.until(&ENDS);
    let kinds = kinds(&frames);
    assert!(kinds.ends_with(&["prefill", "turn_done"]), "{kinds:?}");
}

fn resume(hold_id: &Value, number: u64) -> Value {
    json!({"type": "hold_resume", "thread": null, "hold_id": hold_id, "number": number})
}

impl Raw {
    fn hold(&mut self, id: u64) -> Value {
        let hold = json!({"type": "hold", "thread": null, "line": "/hold w1"});
        self.ask(id, &hold);
        self.last(&["holding"])["body"]["hold_id"].clone()
    }

    fn last(&mut self, wanted: &[&str]) -> Value {
        self.until(wanted).pop().expect("frame")
    }

    fn reply(&mut self, id: u64, body: &Value) -> Value {
        self.ask(id, body);
        self.last(&[&["holding", "hold_gone"], &ENDS[..]].concat())
    }
}

#[test]
fn a_dropped_hold_is_kept_for_a_client_that_comes_back() {
    let fixture = Fixture::start();
    let hold_id = fixture.raw().hold(40);
    let mut back = fixture.raw();
    let reply = back.reply(40, &resume(&hold_id, 1));
    assert_eq!(
        reply["body"],
        json!({"type": "holding", "hold_id": hold_id})
    );
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    let frames = back.until(&ENDS);
    assert_eq!(kinds(&frames).last(), Some(&"turn_done"));
    assert!(frames
        .iter()
        .all(|frame| frame["id"] == 40 || frame["id"] == 0));
    assert_eq!(fixture.turns(), [[true, false]]);
    let mut late = fixture.raw();
    late.ask(42, &rebind(40, 0));
    assert_eq!(kind(&late.until(&ENDS)[0]), "watching");
}

#[test]
fn the_last_resume_takes_a_hold_from_a_live_connection() {
    let fixture = Fixture::start();
    let mut old = fixture.raw();
    let hold_id = old.hold(40);
    let mut back = fixture.raw();
    assert_eq!(kind(&back.reply(40, &resume(&hold_id, 1))), "holding");
    let moved = old.last(&ENDS);
    assert_eq!(
        moved["body"]["message"],
        "the hold moved to another connection"
    );
    let busy = fixture.frame(inbox("/inbox 9"));
    assert_eq!(busy["message"], "main is busy");
}

#[test]
fn a_late_first_resume_does_not_take_the_hold_from_the_second() {
    let fixture = Fixture::start();
    let hold_id = fixture.raw().hold(40);
    let mut live = fixture.raw();
    let mut late = fixture.raw();
    assert_eq!(kind(&live.reply(40, &resume(&hold_id, 2))), "holding");
    let refused = late.reply(40, &resume(&hold_id, 1));
    assert_eq!(
        refused["body"]["message"],
        "the hold moved to another connection"
    );
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    assert_eq!(kind(&live.last(&ENDS)), "turn_done");
    assert_eq!(fixture.turns(), [[true, false]]);
}

#[test]
fn an_unknown_hold_is_refused_and_the_connection_stays() {
    let fixture = Fixture::start();
    let mut raw = fixture.raw();
    let gone = json!({"type": "hold_gone", "report": "kept"});
    assert_eq!(raw.reply(40, &resume(&json!(7), 1))["body"], gone);
    raw.hold(41);
}

#[test]
fn a_cancel_ends_a_parked_hold() {
    let fixture = Fixture::start();
    let hold_id = fixture.raw().hold(40);
    let mut back = fixture.raw();
    assert_eq!(kind(&back.reply(40, &resume(&hold_id, 1))), "holding");
    drop(back);
    let cancelled = fixture.frame(json!({"type": "cancel", "thread": null}));
    assert_eq!(cancelled["type"], "done");
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    let none = shows("No report 9. /inbox list shows the queue.");
    fixture.wait_for("the end of the hold", |f| {
        (f.frame(inbox("/inbox 9")) == none).then_some(())
    });
    assert_eq!(fixture.queue(), [true, false]);
    assert_eq!(fixture.turns().len(), 0);
}

#[test]
fn a_stop_ends_a_parked_hold() {
    let mut fixture = Fixture::start();
    let hold_id = fixture.raw().hold(40);
    let mut back = fixture.raw();
    assert_eq!(kind(&back.reply(40, &resume(&hold_id, 1))), "holding");
    drop(back);
    fixture.serve.stop();
    assert!(fixture.serve.0.wait().expect("serve").success());
}

#[test]
fn the_notice_of_a_hold_has_no_request_id() {
    let fixture = Fixture::start();
    let mut raw = fixture.raw();
    raw.ask(
        7,
        &json!({"type": "hold", "thread": null, "line": "/hold w1"}),
    );
    let frames = raw.until(&["notice"]);
    let notice = &frames[frames.len() - 1];
    assert!(notice.to_string().contains("holding for w1"), "{notice}");
    assert_eq!(notice["id"], 0);
}

#[test]
fn rebound_sender_resumes_without_duplicate_output_and_receives_prefill() {
    let mut fixture = Fixture::start();
    let (_child, pty, links) = fixture.attach_by_relay();
    fixture.press(&pty, "HALFWAY HOLDTURN NEXTSTEP\r");
    fixture.shows(&pty, "HALFREPLY-ZK9Q");
    fixture.cut(&pty, &links);
    fixture.release();
    fixture.enter(&pty, "", REPLY);
    fixture.turns_hold("push origin main");
    let screen = fixture.screen(&pty.output);
    assert_eq!(screen.matches("HALFREPLY-ZK9Q").count(), 1, "{screen}");
    assert_eq!(fixture.turn_count(), 2);
}

#[test]
fn a_turn_that_ended_while_away_still_gives_its_next_step() {
    let fixture = Fixture::start();
    let mut raw = fixture.raw();
    let send = json!({"type": "send", "target": "attached", "text": "NEXTSTEP"});
    raw.ask(40, &send);
    let frames = raw.until(&ENDS);
    let had = frames.iter().filter(|frame| kind(frame) == "turn").count();
    raw.ask(41, &rebind(40, had));
    let frames = raw.until(&ENDS);
    let kinds = kinds(&frames).join(" ");
    assert_eq!(kinds, "watching prefill turn_done");
}

#[test]
fn a_rebind_beside_a_live_old_socket_plays_once() {
    let fixture = Fixture::start();
    let mut old = fixture.raw();
    let send = json!({"type": "send", "target": "attached", "text": "HOLDTURN"});
    old.ask(40, &send);
    fixture.turns_hold("HOLDTURN");
    let mut back = fixture.raw();
    back.ask(41, &rebind(40, 0));
    back.until(&["watching"]);
    fixture.release();
    let turns = |frames: &[Value]| {
        let bodies = frames.iter().filter(|frame| kind(frame) == "turn");
        bodies
            .map(|frame| frame["body"].clone())
            .collect::<Vec<_>>()
    };
    let (played, sent) = (back.until(&ENDS), old.until(&ENDS));
    assert_eq!(turns(&played), turns(&sent));
}

#[test]
fn a_rebound_sender_gets_the_schedule_question() {
    let mut fixture = Fixture::start();
    let (_child, pty, links) = fixture.attach_by_relay();
    fixture.press(&pty, "HOLDTURN\r");
    fixture.turns_hold("HOLDTURN");
    fixture.propose("p1");
    fixture.cut(&pty, &links);
    fixture.release();
    fixture.shows(&pty, "Arm it?");
    fixture.enter(&pty, "y", "Armed p1");
    fixture.enter(&pty, "again", REPLY);
}

#[test]
fn two_rebinds_ask_the_question_once() {
    let fixture = Fixture::start();
    fixture.sent_then_dropped(40, "HOLDTURN");
    fixture.propose("p1");
    let mut back = [fixture.raw(), fixture.raw()];
    for raw in &mut back {
        raw.ask(41, &rebind(40, 0));
        raw.until(&["watching"]);
    }
    fixture.release();
    let last = [&["ask"], &ENDS[..]].concat();
    let asked = back.each_mut().map(|raw| {
        let frames = raw.until(&last);
        kinds(&frames).contains(&"ask")
    });
    assert_eq!(asked.iter().filter(|asked| **asked).count(), 1);
    for (raw, _) in back.iter_mut().zip(asked).filter(|(_, asked)| *asked) {
        raw.ask(41, &json!({"type": "reply", "answer": {"line": "y"}}));
        let frames = raw.until(&ENDS);
        assert_eq!(kinds(&frames), ["notice", "turn_done"]);
        raw.ask(42, &rebind(40, 0));
        assert!(!kinds(&raw.until(&last)).contains(&"ask"));
    }
}

#[test]
fn hold_survives_brief_disconnect_and_resumes_on_reconnect() {
    let mut fixture = Fixture::start();
    let (_child, pty, links) = fixture.attach_by_relay();
    fixture.enter(&pty, "/hold w1", "holding for w1");
    fixture.cut(&pty, &links);
    assert_eq!(fixture.frame(inbox("/inbox 9"))["message"], "main is busy");
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    fixture.shows(&pty, REPLY);
    assert_eq!(fixture.turns(), [[true, false]]);
    fixture.enter(&pty, "again", REPLY);
    let screen = fixture.screen(&pty.output);
    assert!(!screen.contains("reply lost"), "{screen}");
}

#[test]
fn a_hold_that_ended_while_disconnected_is_said_and_not_started_again() {
    let mut fixture = Fixture::start();
    let (child, pty, links) = fixture.attach_by_relay();
    fixture.enter(&pty, "/hold w1", "holding for w1");
    signal(&child, "-STOP");
    links.cut();
    fixture.frame(json!({"type": "cancel", "thread": null}));
    let none = shows("No report 9. /inbox list shows the queue.");
    let free = |f: &Fixture| (f.frame(inbox("/inbox 9")) == none).then_some(());
    fixture.wait_for("the end of the hold", free);
    signal(&child, "-CONT");
    let ended = "hold ended while disconnected; reports are kept";
    fixture.shows(&pty, ended);
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    fixture.enter(&pty, "again", REPLY);
    assert_eq!(fixture.queue(), [true, false]);
    let screen = fixture.screen(&pty.output);
    assert!(!screen.contains("reply lost"), "{screen}");
}

#[test]
fn a_report_read_by_a_lost_turn_is_not_called_kept() {
    let mut fixture = Fixture::start();
    let (child, pty, links) = fixture.attach_by_relay();
    fixture.enter(&pty, "/hold w1", "holding for w1");
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT HOLDTURN");
    fixture.turns_hold("FIRST-REPORT");
    signal(&child, "-STOP");
    links.cut();
    fixture.release();
    let other = json!({"type": "send", "target": "attached", "text": "other"});
    fixture.wait_for("another turn", |f| {
        (f.frame(other.clone()) == turn_done()).then_some(())
    });
    signal(&child, "-CONT");
    fixture.shows(&pty, "reply lost, not sent again");
    let screen = fixture.screen(&pty.output);
    assert!(!screen.contains("reports are kept"), "{screen}");
    assert_eq!(fixture.queue(), [false, false]);
}

#[test]
fn closing_the_terminal_in_a_hold_frees_the_session_at_once() {
    for name in ["-HUP", "-TERM"] {
        let fixture = Fixture::start();
        let (mut child, pty) = fixture.attach();
        fixture.enter(&pty, "/hold w1", "holding for w1");
        signal(&child, name);
        child.0.wait().expect("wait");
        let none = shows("No report 9. /inbox list shows the queue.");
        fixture.wait_for("the end of the hold", |f| {
            (f.frame(inbox("/inbox 9")) == none).then_some(())
        });
        assert_eq!(fixture.turns().len(), 0);
    }
}

#[test]
fn closing_the_terminal_after_the_report_turn_started_leaves_it_running() {
    for name in ["-HUP", "-TERM"] {
        let fixture = Fixture::start();
        let (mut child, pty) = fixture.attach();
        fixture.enter(&pty, "/hold w1", "holding for w1");
        fixture.report(&fixture.store(), "w1", "FIRST-REPORT HOLDTURN");
        fixture.turns_hold("FIRST-REPORT");
        signal(&child, name);
        child.0.wait().expect("wait");
        assert_eq!(fixture.frame(inbox("/inbox 9"))["message"], "main is busy");
        fixture.release();
        fixture.wait_for("the end of the turn", |f| {
            (f.queue() == [false, false]).then_some(())
        });
    }
}

#[test]
fn a_hold_end_during_the_report_turn_does_not_stop_it() {
    let fixture = Fixture::start();
    let mut raw = fixture.raw();
    raw.hold(40);
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT HOLDTURN");
    fixture.turns_hold("FIRST-REPORT");
    let end = json!({"type": "hold_end"});
    raw.ask(41, &end);
    fixture.release();
    assert_eq!(kind(&raw.last(&ENDS)), "turn_done");
    raw.hold(42);
    assert_eq!(kind(&raw.reply(43, &end)), "screen");
}

#[test]
fn a_hold_end_followed_by_eof_still_ends_the_hold() {
    let fixture = Fixture::start();
    let mut raw = fixture.raw();
    raw.hold(40);
    raw.ask(41, &json!({"type": "hold_end"}));
    drop(raw);
    let none = shows("No report 9. /inbox list shows the queue.");
    fixture.wait_for("the end of the hold", |f| {
        (f.frame(inbox("/inbox 9")) == none).then_some(())
    });
}

#[test]
fn a_resume_while_the_report_is_read_finds_the_turn() {
    let fixture = Fixture::start();
    let mut raw = fixture.raw();
    let hold_id = raw.hold(40);
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT HOLDTURN");
    fixture.turns_hold("FIRST-REPORT");
    let mut back = fixture.raw();
    let gone = json!({"type": "hold_gone", "report": "read"});
    assert_eq!(back.reply(40, &resume(&hold_id, 1))["body"], gone);
    back.ask(40, &rebind(40, 0));
    back.until(&["watching"]);
    fixture.release();
    assert_eq!(kind(&back.last(&ENDS)), "turn_done");
}

#[test]
fn a_rebound_sender_gets_the_held_ask() {
    let fixture = Fixture::start();
    let mut raw = fixture.raw();
    let send = json!({"type": "send", "target": "attached", "text": "ASKTURN"});
    raw.ask(40, &send);
    let asked = raw.last(&["chat_ask"]);
    drop(raw);
    let mut back = fixture.raw();
    back.ask(41, &rebind(40, 0));
    let held = back.last(&[&["chat_ask"], &ENDS[..]].concat());
    assert_eq!(held["body"], asked["body"]);
}
