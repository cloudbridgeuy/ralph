use super::*;
use ralph_core::schedule::Task;
use ralph_server::schedule_store::ScheduleStore;

fn hold(line: &str) -> Value {
    json!({"type": "hold", "thread": null, "line": line})
}

fn send(text: &str) -> Value {
    json!({"type": "send", "target": "attached", "text": text})
}

pub(super) fn held_start(config: &str) -> Fixture {
    let fixture = Fixture::start_with(config);
    let store = ScheduleStore::new(fixture.store().join("schedule"));
    for id in ["w1", "w2"] {
        let task: Task = serde_json::from_value(json!({
            "id": id, "kind": "command", "command": "true", "follow_up": null,
            "at": "2099-01-01T00:00:00Z", "timeout_secs": null, "status": "pending", "late": false
        }))
        .expect("task");
        store.save(&task).expect("save task");
    }
    fixture
}

pub(super) fn signal(child: &Reaped, name: &str) {
    let pid = child.0.id().to_string();
    let sent = Command::new("kill").args([name, &pid]).status();
    assert!(sent.expect("kill").success());
}

pub(super) fn sigint(child: &Reaped) {
    signal(child, "-INT");
}

fn live_worker(fixture: &Fixture) {
    let owner = ralph_core::worker::HandoffFiles::opencode(&fixture.store(), "W1").owner;
    std::fs::create_dir_all(owner.parent().expect("owner parent")).expect("owner directory");
    std::fs::write(owner, "").expect("owner");
    assert!(ralph_server::workers::running_workers(&fixture.store())
        .iter()
        .any(
            |worker| worker.id() == "W1" && worker.worker().is_some_and(|worker| worker.is_live())
        ));
}

fn start_prompt_hold(fixture: &Fixture) -> (Reaped, Pty, usize) {
    live_worker(fixture);
    let (child, pty) = fixture.prompt_pane(&[]);
    fixture.shows(&pty, prompt_pane::PANE_READY);
    let from = pty.output.lock().expect("output").len();
    fixture.press(&pty, "/hold W1\r");
    (child, pty, from)
}

fn await_prompt_hold(fixture: &Fixture, pty: &Pty, from: usize) {
    fixture.wait_for("held worker progress", |f| {
        let raw = pty.output.lock().expect("output").clone();
        let text = String::from_utf8_lossy(&raw[from..]);
        (text.contains("\r\x1b[JW1 · held ") || f.visible(&pty.output).contains("W1 · held "))
            .then_some(())
    });
}

#[test]
fn prompt_hold_never_writes_inline_panel_bytes() {
    let fixture = Fixture::start();
    let (_child, pty, from) = start_prompt_hold(&fixture);
    await_prompt_hold(&fixture, &pty, from);
    let raw = pty.output.lock().expect("output").clone();
    let text = String::from_utf8_lossy(&raw[from..]);
    assert!(!text.contains("\r\x1b[JW1 · held "), "{text:?}");
}

#[test]
fn prompt_hold_places_workers_above_hints_and_clears_them() {
    let fixture = Fixture::start();
    let (_child, pty, from) = start_prompt_hold(&fixture);
    await_prompt_hold(&fixture, &pty, from);
    fixture.press(&pty, "\x1b");
    fixture.wait_for("held worker above key hints", |f| {
        let screen = f.visible(&pty.output);
        let lines: Vec<_> = screen.lines().collect();
        let timed = lines.first().is_some_and(|row| {
            let mut words = row.split_whitespace();
            words.next() == Some("HOLD")
                && words
                    .next()
                    .and_then(|elapsed| elapsed.strip_suffix('s'))
                    .is_some_and(|seconds| seconds.parse::<u64>().is_ok())
        });
        (timed
            && lines.windows(2).any(|rows| {
                rows[0].contains("W1 · held ") && rows[1].contains("holding W1 · Ctrl-C ends")
            }))
        .then_some(())
    });
    fixture.report(&fixture.store(), "W1", "FIRST-REPORT");
    fixture.wait_for("held worker to clear", |f| {
        let screen = f.visible(&pty.output);
        (!screen.contains("W1 · held ")
            && !screen.contains("holding W1 · Ctrl-C ends")
            && !screen
                .lines()
                .next()
                .is_some_and(|row| row.trim_start().starts_with("HOLD ")))
        .then_some(())
    });
}

#[test]
fn connected_hold_keeps_inline_panel_bytes() {
    let fixture = Fixture::start();
    live_worker(&fixture);
    let (_child, pty) =
        fixture.attach_with(Pty::open(), &[], &[("TERM", "dumb"), ("NO_COLOR", "1")]);
    let from = pty.output.lock().expect("output").len();
    fixture.press(&pty, "/hold W1\r");
    fixture.wait_for("inline held worker", |_| {
        let raw = pty.output.lock().expect("output");
        String::from_utf8_lossy(&raw[from..])
            .contains("\r\x1b[JW1 · held ")
            .then_some(())
    });
}

#[test]
fn a_hold_reads_only_its_report_even_if_it_was_already_unread() {
    let fixture = Fixture::with_two_reports();
    let refused = fixture.frame(hold("/hold on, check the CI first"));
    assert!(refused.to_string().contains("not sent"), "{refused}");
    assert_eq!(fixture.frame(hold("/hold w2")), turn_done());
    assert_eq!(fixture.turns(), [[false, true]]);
    assert_eq!(fixture.queue(), [true, false]);
}

#[test]
fn a_hold_on_two_workers_ends_on_the_first_report_from_either() {
    let fixture = held_start("");
    fixture.report(&fixture.store(), "w3", "THIRD-REPORT");
    let held = std::thread::scope(|scope| {
        let held = scope.spawn(|| fixture.frame(hold("/hold schedule:w1 schedule:w2")));
        fixture.report(&fixture.store(), "schedule:w2", "SECOND-REPORT");
        held.join().expect("hold")
    });
    assert_eq!(held, turn_done());
    assert_eq!(fixture.turns(), [[false, true]]);
    let listed = fixture.frame(typed(None, "/inbox list")).to_string();
    assert!(listed.contains("w3"), "{listed}");
}

#[test]
fn a_held_client_gets_one_reply_to_its_report() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach();
    fixture.enter(&pty, "/hold w1", "holding for w1");
    assert_eq!(fixture.frame(send("hi"))["message"], "main is busy");
    let status = json!({"type": "status", "thread": null});
    assert_eq!(fixture.frame(status)["type"], "status");
    fixture.report(&fixture.store(), "w2", "SECOND-REPORT");
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    fixture.wait_for("the reply", |f| {
        f.screen(&pty.output).contains(REPLY).then_some(())
    });
    assert_eq!(fixture.turns(), [[true, false]]);
    assert_eq!(fixture.queue(), [false, true]);
}

#[test]
fn a_hold_whose_client_is_killed_starts_no_turn() {
    let fixture = Fixture::start();
    let (mut child, pty) = fixture.attach();
    fixture.enter(&pty, "/hold w1", "holding for w1");
    child.0.kill().expect("kill");
    child.0.wait().expect("wait");
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    fixture.frame(json!({"type": "cancel", "thread": null}));
    let none = shows("No report 9. /inbox list shows the queue.");
    fixture.wait_for("the end of the hold", |f| {
        (f.frame(inbox("/inbox 9")) == none).then_some(())
    });
    assert_eq!(fixture.turns().len(), 0);
    assert_eq!(fixture.queue(), [true, false]);
}

#[test]
fn ctrl_c_and_a_serve_stop_end_a_hold_with_no_turn() {
    let mut fixture = Fixture::start();
    let (child, pty) = fixture.attach();
    fixture.enter(&pty, "/hold w1", "holding for w1");
    sigint(&child);
    fixture.wait_for("the end of the hold", |f| {
        f.screen(&pty.output).contains("hold ended").then_some(())
    });
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    fixture.enter(&pty, "/hold w2", "holding for w2");
    assert_eq!(fixture.queue(), [true, false]);
    fixture.serve.stop();
    assert!(fixture.serve.0.wait().expect("serve").success());
    assert_eq!(fixture.turns().len(), 0);
}

#[test]
fn serve_names_the_next_step_of_a_turn() {
    for (config, kind) in [("", "hold"), ("[chat]\nauto_hold = false\n", "prefill")] {
        let next = json!({"type": kind, "line": "/hold schedule:w1"});
        assert_eq!(held_start(config).frame(send("SUGGEST")), next);
    }
    let fixture = Fixture::start();
    std::thread::scope(|scope| {
        let turn = scope.spawn(|| fixture.frame(send("HOLDTURN")));
        fixture.wait_for("the turn to start", |f| {
            f.read("turns.log").contains("HOLDTURN").then_some(())
        });
        fixture.frame(json!({"type": "cancel", "thread": null}));
        assert_eq!(turn.join().expect("turn"), json!({"type": "unanswered"}));
    });
}

#[test]
fn ctrl_c_ends_a_prompt_hold_and_allows_another() {
    let fixture = Fixture::start();
    live_worker(&fixture);
    let (mut child, pty) = fixture.prompt_pane(&[]);
    pty.keys().write_all(b"/hold W1\r").expect("hold");
    fixture.wait_for("held worker", |f| {
        f.visible(&pty.output).contains("W1 · held ").then_some(())
    });
    pty.keys().write_all(b"\x03").expect("interrupt");
    struct ScreenOnPanic<'a>(&'a Fixture, &'a Output);
    impl Drop for ScreenOnPanic<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                eprintln!("last visible prompt screen:\n{}", self.0.visible(self.1));
            }
        }
    }
    let screen_on_panic = ScreenOnPanic(&fixture, &pty.output);
    fixture.wait_for("hold row to clear with no turn running", |f| {
        let screen = f.visible(&pty.output);
        (!screen.contains("W1 · held ")
            && screen
                .lines()
                .next()
                .is_some_and(|line| !line.contains("turn running")))
        .then_some(())
    });
    drop(screen_on_panic);
    assert!(child.0.try_wait().expect("prompt status").is_none());
    pty.keys().write_all(b"/hold W1\r").expect("second hold");
    fixture.wait_for("second held worker", |f| {
        f.visible(&pty.output).contains("W1 · held ").then_some(())
    });
    assert!(child.0.try_wait().expect("prompt status").is_none());
}
