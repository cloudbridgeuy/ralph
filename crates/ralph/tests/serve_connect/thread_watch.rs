use super::super::*;
use super::Client;
use ralph_core::worker::BLOCKED_DIR;

const CONFIG: &str = "[chat]
harness = 'claude'
tag_entries = false
keepalive_hours = 0
[nap]
harness = 'opencode'
[workers]
verify_on_drift = false
";

fn visible(output: &Output) -> String {
    let bytes = output.lock().map(|bytes| bytes.clone()).unwrap_or_default();
    vt::visible_text(&bytes)
}

fn wait_visible(what: &str, root: &Path, output: &Output, pred: impl Fn(&str) -> bool) -> String {
    wait_until(what, root, || {
        let screen = visible(output);
        pred(&screen).then_some(screen)
    })
}

fn send_keys(pty: &Pty, keys: &str) {
    let mut writer = pty.keys();
    writer.write_all(keys.as_bytes()).expect("write keys");
}

#[test]
fn thread_watch_pty_shows_threads_needs_and_survives_serve_restart() {
    let dir = tempfile::tempdir_in("/tmp").expect("short fixture");
    let root = dir.path();
    Fixture::prepare(root, CONFIG);
    let store = root.join("store");
    let store_arg = store.to_string_lossy().into_owned();

    // Start ralph thread watch BEFORE serve starts: Q1 a shows "serve down".
    let pty = Pty::open();
    let mut watch_cmd = command(root, &["thread", "watch", "--store", &store_arg]);
    pty.attach(&mut watch_cmd);
    let mut watch = Reaped(watch_cmd.spawn().expect("spawn thread watch"));

    let down_screen = wait_visible("serve down at startup", root, &pty.output, |screen| {
        screen.contains("serve down") && screen.contains("space workers")
    });
    assert!(!down_screen.contains("enter"), "{down_screen}");

    // Start serve on the same prepared store; watch auto-connects.
    let mut fixture = Fixture::start_prepared(dir, &[]);
    let live_screen = wait_visible("serve live", fixture.root(), &pty.output, |screen| {
        screen.contains("serve live") && screen.contains("main") && screen.contains("IDLE")
    });
    assert!(live_screen.contains("IDLE"), "{live_screen}");

    // Open thread alpha and verify it appears on the board.
    let mut client = Client::connect(&fixture.socket);
    let opened = client.ask(json!({
        "type": "thread",
        "op": "open",
        "name": "alpha",
        "new": false,
        "model": null,
        "auto": null,
    }));
    assert_eq!(opened["type"], "done", "{opened}");
    wait_visible("alpha thread row", fixture.root(), &pty.output, |screen| {
        screen.contains("t1") && screen.contains("alpha")
    });

    // Start HOLDTURN on main: verify WORK + turn running.
    let turn_id = client.send(json!({"type": "send", "target": "main", "text": "HOLDTURN"}));
    wait_until("HOLDTURN in turns.log", fixture.root(), || {
        fixture.read("turns.log").contains("HOLDTURN").then_some(())
    });
    wait_visible(
        "WORK and turn running",
        fixture.root(),
        &pty.output,
        |screen| screen.contains("WORK") && screen.contains("turn running"),
    );

    // Drop a synthetic blocked worker marker: verify ASK + GUZ-2187 appear, then clear on removal.
    let blocked_dir = fixture.store().join(BLOCKED_DIR);
    fs::create_dir_all(&blocked_dir).expect("blocked dir");
    let marker = blocked_dir.join("GUZ-2187");
    let payload = json!({
        "request_id": "req-1",
        "tool": "Bash",
        "summary": "cargo test --workspace",
        "options": [],
    });
    fs::write(&marker, payload.to_string()).expect("write marker");
    wait_visible("ASK need appears", fixture.root(), &pty.output, |screen| {
        screen.contains("ASK") && screen.contains("GUZ-2187") && screen.contains("Bash")
    });
    fs::remove_file(&marker).expect("remove marker");
    wait_visible("ASK need clears", fixture.root(), &pty.output, |screen| {
        !screen.contains("GUZ-2187")
    });

    // Release HOLDTURN so main returns to IDLE (1 stub turn total, $0 cost).
    fs::write(fixture.root().join("release"), "").expect("release");
    assert_eq!(client.read_reply(turn_id)["type"], "turn_done");
    drop(client);

    // Stop serve and verify watch drops to "serve down", then restart serve and verify recovery.
    fixture.serve.stop();
    wait_visible(
        "serve down after stop",
        fixture.root(),
        &pty.output,
        |screen| screen.contains("serve down"),
    );
    let serve_err_len = fixture.read("serve.err").len();
    let store_s = fixture.store().to_string_lossy().into_owned();
    let out_file = File::options()
        .create(true)
        .append(true)
        .open(fixture.root().join("serve.out"))
        .expect("serve.out");
    let err_file = File::options()
        .create(true)
        .append(true)
        .open(fixture.root().join("serve.err"))
        .expect("serve.err");
    fixture.serve = Reaped(
        command(fixture.root(), &["serve", "--store", &store_s])
            .stdout(out_file)
            .stderr(err_file)
            .spawn()
            .expect("restart serve"),
    );
    wait_until("restarted serve to listen", fixture.root(), || {
        let err = fixture.read("serve.err");
        listening_path(&err[serve_err_len.min(err.len())..])
    });
    wait_visible(
        "serve live after restart",
        fixture.root(),
        &pty.output,
        |screen| screen.contains("serve live") && screen.contains("alpha"),
    );

    // Enter must do nothing (unbound for GUZ-2189); j + Space keep running; q exits cleanly.
    send_keys(&pty, "\r");
    send_keys(&pty, "j ");
    sleep(Duration::from_millis(100));
    assert!(
        watch.0.try_wait().expect("watch status").is_none(),
        "Enter/j/Space must not exit ralph thread watch"
    );
    send_keys(&pty, "q");
    let end = Instant::now() + DEADLINE;
    let status = loop {
        if let Some(status) = watch.0.try_wait().expect("watch exit") {
            break status;
        }
        assert!(
            Instant::now() < end,
            "timed out waiting for watch clean exit"
        );
        sleep(POLL);
    };
    assert!(status.success(), "watch exit status: {status}");

    // Verify $0 stub cost gates: 1 HOLDTURN, usage.jsonl absent or empty.
    let turns = fixture.read("turns.log");
    assert_eq!(turns.lines().count(), 1, "{turns}");
    assert_eq!(turns.matches("HOLDTURN").count(), 1, "{turns}");
    let ledger = fixture.root().join("config/usage.jsonl");
    if let Ok(meta) = fs::metadata(&ledger) {
        assert_eq!(meta.len(), 0, "usage.jsonl must remain empty");
    }
}
