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
        loop {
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
        self.raw()
            .ask(id, &json!({"type": "send", "thread": null, "text": text}));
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
