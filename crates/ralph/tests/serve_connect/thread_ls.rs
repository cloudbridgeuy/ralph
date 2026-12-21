use super::*;

struct Client {
    stream: UnixStream,
    replies: BufReader<UnixStream>,
    next_id: u64,
}

impl Client {
    fn connect(socket: &Path) -> Self {
        let stream = UnixStream::connect(socket).expect("connect");
        stream.set_read_timeout(Some(DEADLINE)).expect("timeout");
        let replies = BufReader::new(stream.try_clone().expect("clone"));
        let mut client = Self {
            stream,
            replies,
            next_id: 1,
        };
        let hello = client.ask(json!({"type": "hello", "proto": VERSION}));
        assert_eq!(hello["type"], "hello", "{hello}");
        client
    }

    fn send(&mut self, body: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let frame = json!({"v": VERSION, "id": id, "body": body});
        writeln!(&self.stream, "{frame}").expect("write frame");
        id
    }

    fn read_reply(&mut self, id: u64) -> Value {
        loop {
            let mut line = String::new();
            let n = self.replies.read_line(&mut line).expect("read frame");
            assert!(n > 0, "eof waiting for reply {id}");
            let got: Value = serde_json::from_str(&line).expect("frame");
            let kind = got["body"]["type"].as_str();
            let streamed = matches!(kind, Some("turn" | "notice" | "report"));
            if got["id"] == id && !streamed {
                return got["body"].clone();
            }
        }
    }

    fn ask(&mut self, body: Value) -> Value {
        let id = self.send(body);
        self.read_reply(id)
    }

    fn thread_ls(&mut self, thread: Option<&str>) -> String {
        let reply = self.ask(json!({
            "type": "command",
            "thread": thread,
            "line": "/thread ls",
            "width": 200,
        }));
        assert_eq!(reply["type"], "screen", "{reply}");
        reply["text"].as_str().expect("screen text").to_string()
    }
}

fn cli_thread_ls(fixture: &Fixture) -> String {
    let store = fixture.store().to_string_lossy().into_owned();
    let out = command(fixture.root(), &["thread", "ls", "--store", &store])
        .output()
        .expect("run ralph thread ls");
    assert!(
        out.status.success(),
        "cli failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("utf8")
}

#[test]
fn cli_and_connect_thread_ls_show_busy_attached_open_and_star() {
    let fixture = Fixture::start();
    let mut main_client = Client::connect(&fixture.socket);
    for name in ["alpha", "beta"] {
        let opened = main_client.ask(json!({
            "type": "thread",
            "op": "open",
            "name": name,
            "new": false,
            "model": null,
            "auto": null,
        }));
        assert_eq!(opened["type"], "done", "{opened}");
    }

    let mut t1_client = Client::connect(&fixture.socket);
    let switched = t1_client.ask(json!({"type": "thread", "op": "switch", "name": "t1"}));
    assert_eq!(switched["type"], "done", "{switched}");

    let on_t1 = t1_client.thread_ls(None);
    assert!(
        on_t1.contains("LAST") && !on_t1.contains("ACTIVE"),
        "{on_t1}"
    );
    assert!(on_t1.contains("* t1"), "{on_t1}");
    assert!(on_t1.contains("attached"), "{on_t1}");
    assert!(on_t1.contains("beta") && on_t1.contains("open"), "{on_t1}");

    // Start a held turn on t1 so t1 becomes busy while beta stays open.
    let turn_id = t1_client.send(json!({"type": "send", "target": "attached", "text": "HOLDTURN"}));
    fixture.turns_hold("HOLDTURN");

    let from_main = main_client.thread_ls(None);
    assert!(from_main.contains("busy"), "{from_main}");
    assert!(!from_main.contains("* t1"), "{from_main}");
    assert!(from_main.contains("open"), "{from_main}");

    let mut mid_turn = Client::connect(&fixture.socket);
    let from_t1_mid = mid_turn.thread_ls(Some("t1"));
    assert!(
        from_t1_mid.contains("* t1") && from_t1_mid.contains("busy"),
        "{from_t1_mid}"
    );
    drop(mid_turn);

    let cli_busy = cli_thread_ls(&fixture);
    assert!(
        cli_busy
            .starts_with("| ID | NAME | STATE | FORK | CREATED | LAST | MSGS | WORKERS | UNREAD |"),
        "{cli_busy}"
    );
    assert!(cli_busy.contains("| t1 | alpha | busy |"), "{cli_busy}");
    assert!(cli_busy.contains("| t2 | beta | open |"), "{cli_busy}");
    assert!(!cli_busy.contains("* t1"), "{cli_busy}");

    // Release the turn: t1 returns to attached (client still connected).
    fs::write(fixture.root().join("release"), "").expect("release");
    assert_eq!(t1_client.read_reply(turn_id)["type"], "turn_done");
    let cli_attached = cli_thread_ls(&fixture);
    assert!(
        cli_attached.contains("| t1 | alpha | attached |"),
        "{cli_attached}"
    );
    assert!(
        cli_attached.contains("| t2 | beta | open |"),
        "{cli_attached}"
    );

    // Attach a second client to t1, then close & reopen t1: neither client leaves ghost attached.
    let mut other_on_t1 = Client::connect(&fixture.socket);
    assert_eq!(
        other_on_t1.ask(json!({"type": "thread", "op": "switch", "name": "t1"}))["type"],
        "done"
    );
    let closed =
        t1_client.ask(json!({"type": "thread", "op": "close", "name": "t1", "auto": null}));
    assert_eq!(closed["type"], "close_ask", "{closed}");
    let reopened = main_client.ask(json!({
        "type": "thread",
        "op": "open",
        "name": "t1",
        "new": false,
        "model": null,
        "auto": null,
    }));
    assert_eq!(reopened["type"], "done", "{reopened}");
    let cli_reopened = cli_thread_ls(&fixture);
    assert!(
        cli_reopened.contains("| t1 | alpha | open |"),
        "{cli_reopened}"
    );
    assert!(
        cli_reopened.contains("| t2 | beta | open |"),
        "{cli_reopened}"
    );
    drop(other_on_t1);
    drop(t1_client);
}

#[path = "thread_watch.rs"]
mod thread_watch;
