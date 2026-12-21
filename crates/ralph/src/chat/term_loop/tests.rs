use super::{run_turn, save_now, try_turn, try_turn_in};
use crate::chat::editor::history;
use crate::chat::queue::{unsent, Queue, Queued};
use ralph_core::cancel::CancelToken;
use ralph_core::chat_memory::Trigger;
use ralph_core::chat_send_it::SendItRunId;
use ralph_core::chat_status::Status;
use ralph_core::program_status::Phase;
use ralph_core::worker::Report;
use ralph_server::chat::port::{SessionPort, TurnCall};
use ralph_server::chat::turn::TurnOutcome;
use std::cell::RefCell;
use std::error::Error;

struct FakePort {
    log: RefCell<Vec<String>>,
    outcome: Option<TurnOutcome>,
}

impl FakePort {
    fn new(outcome: impl Into<Option<TurnOutcome>>) -> Self {
        Self {
            log: RefCell::new(Vec::new()),
            outcome: outcome.into(),
        }
    }

    fn note(&self, line: &str) {
        self.log.borrow_mut().push(line.to_owned());
    }
}

impl SessionPort for FakePort {
    fn around(&self, run: &mut dyn FnMut()) {
        self.note("snapshot start");
        run();
        self.note("snapshot end");
    }

    fn turn(&self, call: &TurnCall, _cancel: &CancelToken) -> Result<TurnOutcome, Box<dyn Error>> {
        self.note(&format!(
            "turn {:?} {:?} {}",
            call.trigger, call.logged, call.sent
        ));
        self.outcome.ok_or_else(|| "store is read-only".into())
    }

    fn turn_in_run(
        &self,
        call: &TurnCall,
        run: Option<&SendItRunId>,
        cancel: &CancelToken,
    ) -> Result<TurnOutcome, Box<dyn Error>> {
        if run.is_some() {
            self.note(&format!("run {:?}", run.map(SendItRunId::as_str)));
        }
        self.turn(call, cancel)
    }

    fn set_phase(&self, _phase: Phase) {}

    fn refresh(&self) {}

    fn status(&self) -> Status {
        Status::default()
    }

    fn unread(&self) -> Vec<Report> {
        Vec::new()
    }

    fn take_cost(&self) -> Option<f64> {
        None
    }

    fn turns(&self) -> u64 {
        0
    }

    fn end_session(&self) {}
}

const LOGGED: [String; 0] = [];

fn call(sent: &str) -> TurnCall<'_> {
    TurnCall {
        trigger: Trigger::User,
        logged: &LOGGED,
        sent,
    }
}

#[test]
fn run_turn_runs_the_turn_inside_the_keys_inside_the_snapshot() {
    let port = FakePort::new(TurnOutcome::Exit);
    let (outcome, queue) = run_turn(&port, &call("hi"), |run| {
        port.note("keys");
        run(&CancelToken::default());
        Queue {
            entries: vec![Queued::attached("typed")],
            ..Queue::default()
        }
    })
    .unwrap();
    assert_eq!(outcome, TurnOutcome::Exit);
    assert_eq!(queue.entries, [Queued::attached("typed")]);
    assert_eq!(
        *port.log.borrow(),
        ["snapshot start", "keys", "turn User [] hi", "snapshot end"]
    );
}

#[test]
fn run_turn_fails_when_the_keys_never_run_the_turn() {
    let port = FakePort::new(TurnOutcome::Replied);
    let error = run_turn(&port, &call("hi"), |_run| Queue::default()).unwrap_err();
    assert_eq!(error.to_string(), "keyboard did not run the turn");
    assert_eq!(*port.log.borrow(), ["snapshot start", "snapshot end"]);
}

#[test]
fn a_failed_turn_keeps_its_error_and_the_queue_for_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.txt");
    let (outcome, queue) = try_turn(&FakePort::new(None), &call("hi"), |run| {
        run(&CancelToken::default());
        Queue {
            entries: vec![Queued::attached("one\ntwo")],
            typed: "half".to_owned(),
            ..Queue::default()
        }
    });
    assert_eq!(outcome.unwrap_err().to_string(), "store is read-only");
    assert!(save_now(&mut history(dir.path()).unwrap(), &unsent(&queue)));
    let saved = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(saved, "one<\\n>two\nhalf\n");
    let mut unwritable = history(dir.path()).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(!save_now(&mut unwritable, &["lost".to_owned()]));
}

#[test]
fn a_turn_during_a_run_reaches_the_port_with_the_run_id() {
    let port = FakePort::new(TurnOutcome::Exit);
    let run: SendItRunId = serde_json::from_str(r#""ab12@t""#).unwrap();
    let (outcome, _) = try_turn_in(&port, &call("hi"), Some(&run), |turn| {
        turn(&CancelToken::default());
        Queue::default()
    });
    assert!(outcome.is_ok());
    assert!(port
        .log
        .borrow()
        .contains(&r#"run Some("ab12@t")"#.to_string()));
}
