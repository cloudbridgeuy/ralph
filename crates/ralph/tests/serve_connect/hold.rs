use super::*;
use ralph_core::schedule::Task;
use ralph_server::schedule_store::ScheduleStore;

fn hold(line: &str) -> Value {
    json!({"type": "hold", "thread": null, "line": line})
}

fn send(text: &str) -> Value {
    json!({"type": "send", "thread": null, "text": text})
}

fn held_start(config: &str) -> Fixture {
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

fn sigint(child: &Reaped) {
    let pid = child.0.id().to_string();
    let sent = Command::new("kill").args(["-INT", &pid]).status();
    assert!(sent.expect("kill").success());
}

#[test]
fn a_hold_reads_only_its_report_even_if_it_was_already_unread() {
    let fixture = Fixture::with_two_reports();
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
    assert_eq!(
        fixture.frame(json!({"type": "status", "thread": null}))["type"],
        "status"
    );
    fixture.report(&fixture.store(), "w2", "SECOND-REPORT");
    fixture.report(&fixture.store(), "w1", "FIRST-REPORT");
    fixture.wait_for("the reply", |f| {
        f.screen(&pty.output).contains(REPLY).then_some(())
    });
    fixture.enter(&pty, "/stage", "");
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
fn a_hold_on_a_name_that_is_not_listed_is_neither_held_nor_sent() {
    let fixture = Fixture::with_two_reports();
    let refused = fixture.frame(hold("/hold on, check the CI first"));
    assert!(
        refused["message"].to_string().contains("not sent"),
        "{refused}"
    );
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
