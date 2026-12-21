use super::{MCP_STARTUP_STATUS, MODEL_REROUTED, SERVER_REQUEST_RESOLVED, TOKEN_USAGE_UPDATED};
use crate::worker::acp::REPORT_TOOL;
use crate::worker::{
    cancels_turn, stop_problem, turn_outcome, turn_stop, HarnessId, Inbound, InterruptEntry,
    InterruptOutcome, PromptQueue, TurnEnd, TurnOutcome, WorkerEvent, REPORT_REMINDER, SERVER_NAME,
};
use serde_json::Value;

pub const TURN_COMPLETED: &str = "turn/completed";
pub const ITEM_COMPLETED: &str = "item/completed";
pub const TURN_STARTED: &str = "turn/started";
pub const NO_ACTIVE_TURN: i64 = -32600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadSignal {
    Reported,
    TurnEnded(TurnEnd),
}

fn decode_turn_end(turn: &Value) -> Option<TurnEnd> {
    match turn["status"].as_str()? {
        "completed" => Some(TurnEnd::Succeeded),
        "interrupted" => Some(TurnEnd::Interrupted),
        "failed" => Some(TurnEnd::Failed {
            message: turn["error"]["message"]
                .as_str()
                .unwrap_or("the turn failed")
                .to_string(),
            transient: false,
        }),
        _ => None,
    }
}

fn is_delivered_report(item: &Value) -> bool {
    item["type"] == "mcpToolCall"
        && item["server"] == SERVER_NAME
        && item["tool"] == REPORT_TOOL
        && item["status"] == "completed"
}

pub fn decode_signal(method: &str, params: &Value) -> Option<ThreadSignal> {
    match method {
        TURN_COMPLETED => decode_turn_end(&params["turn"]).map(ThreadSignal::TurnEnded),
        ITEM_COMPLETED => is_delivered_report(&params["item"]).then_some(ThreadSignal::Reported),
        _ => None,
    }
}

pub fn is_unmapped(method: &str) -> bool {
    !matches!(
        method,
        TURN_STARTED
            | TURN_COMPLETED
            | ITEM_COMPLETED
            | MCP_STARTUP_STATUS
            | SERVER_REQUEST_RESOLVED
            | TOKEN_USAGE_UPDATED
            | MODEL_REROUTED
    )
}

pub fn event_turn_id<'a>(method: &str, params: &'a Value) -> Option<&'a str> {
    match method {
        TURN_STARTED | TURN_COMPLETED => params["turn"]["id"].as_str(),
        _ => params["turnId"].as_str(),
    }
}

pub fn is_stale(current: Option<&str>, event: Option<&str>) -> bool {
    matches!((current, event), (Some(current), Some(event)) if current != event)
}

pub fn is_current(current: Option<&str>, event: Option<&str>) -> bool {
    matches!((current, event), (Some(current), Some(event)) if current == event)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Start(String),
    Interrupt(String),
    InterruptResult {
        entry: InterruptEntry,
        outcome: InterruptOutcome,
    },
    Emit(WorkerEvent),
    MarkUnreported,
    Snapshot,
    PostFailure(String),
}

#[derive(Debug, Default)]
pub struct Turns {
    queue: PromptQueue,
    running: Option<String>,
    turn_id: Option<String>,
    previous_turn: Option<String>,
    started: u64,
    interrupts: Vec<InterruptEntry>,
    interrupt_sent: bool,
    in_grace: bool,
    close_requested: bool,
    gone: bool,
    reported: bool,
}

impl Turns {
    pub fn accept(&mut self, text: String) -> Vec<Action> {
        self.queue.accept(Inbound::Prompt(text));
        self.advance()
    }

    pub fn interrupt(&mut self, text: String, entry: InterruptEntry) -> Vec<Action> {
        if self.gone {
            return vec![Action::InterruptResult {
                entry,
                outcome: InterruptOutcome::Gone,
            }];
        }
        let steps = self.queue.accept(Inbound::Interrupt(text, entry.clone()));
        if cancels_turn(&steps) {
            if self.in_grace {
                return vec![Action::InterruptResult {
                    entry,
                    outcome: InterruptOutcome::Dropped,
                }];
            }
            self.interrupts.push(entry);
            return self.send_interrupt();
        }
        let mut actions = vec![Action::InterruptResult {
            entry,
            outcome: InterruptOutcome::Sent,
        }];
        actions.extend(self.advance());
        actions
    }

    pub fn interrupted_turn(&self) -> Option<u64> {
        let interrupted = self.running.is_some() && !self.interrupts.is_empty();
        interrupted.then_some(self.started)
    }

    pub fn escalate(&mut self) -> (Vec<InterruptEntry>, Vec<String>) {
        self.running = None;
        self.gone = true;
        (std::mem::take(&mut self.interrupts), self.queue.drain())
    }

    pub fn is_idle(&self) -> bool {
        self.running.is_none() && !self.gone
    }

    pub fn interrupt_sent(&self) -> bool {
        self.interrupt_sent
    }

    pub fn interrupt_dropped(&mut self) -> Vec<Action> {
        self.interrupt_sent = false;
        self.resolve_interrupts(InterruptOutcome::Dropped)
    }

    pub fn enter_grace(&mut self) {
        if self.running.is_some() {
            self.in_grace = true;
        }
    }

    pub fn process_gone(&mut self) -> Vec<Action> {
        self.gone = true;
        self.resolve_interrupts(InterruptOutcome::Gone)
    }

    pub fn close(&mut self) -> Vec<Action> {
        if self.running.is_none() {
            return Vec::new();
        }
        self.close_requested = true;
        self.send_interrupt()
    }

    pub fn bind_turn(&mut self, turn_id: Option<String>) -> Vec<Action> {
        if self.running.is_none() {
            return Vec::new();
        }
        self.turn_id = turn_id;
        self.send_interrupt()
    }

    pub fn interrupt_failed(&mut self, code: i64) -> Vec<Action> {
        if code != NO_ACTIVE_TURN {
            return Vec::new();
        }
        self.resolve_interrupts(InterruptOutcome::Sent)
    }

    pub fn is_stale_request(&self, method: &str, params: &Value) -> bool {
        is_stale(self.turn_id.as_deref(), event_turn_id(method, params))
    }

    pub fn owns_event(&self, method: &str, params: &Value) -> bool {
        let event = event_turn_id(method, params);
        let current = self.turn_id.as_deref();
        if method == MODEL_REROUTED {
            return current.is_some() && (event.is_none() || is_current(current, event));
        }
        is_current(current, event) || is_current(self.previous_turn.as_deref(), event)
    }

    pub fn notification(&mut self, method: &str, params: &Value, closing: bool) -> Vec<Action> {
        let event = event_turn_id(method, params);
        if is_stale(self.turn_id.as_deref(), event) {
            return Vec::new();
        }
        if method == TURN_STARTED && self.turn_id.is_none() {
            return self.bind_turn(event.map(str::to_string));
        }
        decode_signal(method, params)
            .map(|signal| self.signal(signal, closing))
            .unwrap_or_default()
    }

    fn send_interrupt(&mut self) -> Vec<Action> {
        match &self.turn_id {
            Some(turn_id)
                if (!self.interrupts.is_empty() || self.close_requested)
                    && !self.interrupt_sent =>
            {
                self.interrupt_sent = true;
                vec![Action::Interrupt(turn_id.clone())]
            }
            _ => Vec::new(),
        }
    }

    fn resolve_interrupts(&mut self, outcome: InterruptOutcome) -> Vec<Action> {
        std::mem::take(&mut self.interrupts)
            .into_iter()
            .map(|entry| Action::InterruptResult { entry, outcome })
            .collect()
    }

    fn advance(&mut self) -> Vec<Action> {
        if self.running.is_some() {
            return Vec::new();
        }
        let Some(text) = self.queue.start() else {
            return Vec::new();
        };
        self.reported = false;
        self.running = Some(text.clone());
        self.started += 1;
        self.previous_turn = self.turn_id.take();
        self.interrupt_sent = false;
        self.in_grace = false;
        vec![Action::Emit(WorkerEvent::TurnStarted), Action::Start(text)]
    }

    pub fn signal(&mut self, signal: ThreadSignal, closing: bool) -> Vec<Action> {
        match signal {
            ThreadSignal::Reported if self.running.is_some() && !self.reported => {
                self.reported = true;
                vec![Action::Emit(WorkerEvent::Reported)]
            }
            ThreadSignal::TurnEnded(end) => self.end(end, closing),
            ThreadSignal::Reported => Vec::new(),
        }
    }

    fn end(&mut self, end: TurnEnd, closing: bool) -> Vec<Action> {
        let Some(text) = self.running.take() else {
            return Vec::new();
        };
        self.in_grace = false;
        self.queue.finish();
        let cancelled = end == TurnEnd::Interrupted;
        let outcome = turn_outcome(
            turn_stop(&end),
            self.reported,
            text == REPORT_REMINDER,
            closing,
            cancelled && self.interrupt_sent,
        );
        let mut actions = Vec::new();
        if !closing {
            actions.push(Action::Snapshot);
        }
        actions.push(Action::Emit(WorkerEvent::TurnEnded(end)));
        actions.extend(self.resolve_interrupts(cancelled.into()));
        match outcome {
            TurnOutcome::Remind => {
                self.queue.remind();
            }
            TurnOutcome::Unreported => actions.push(Action::MarkUnreported),
            TurnOutcome::Problem(problem) => actions.push(Action::PostFailure(problem)),
            TurnOutcome::Stopped(reason) => actions.push(Action::PostFailure(stop_problem(
                HarnessId::Codex.as_str(),
                &reason,
            ))),
            TurnOutcome::Reported | TurnOutcome::Cancelled | TurnOutcome::Closed => {}
        }
        actions.extend(self.advance());
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::{decode_turn_id, decode_usage_event, TurnUsage};
    use serde_json::json;

    fn item(server: &str, tool: &str, status: &str) -> Value {
        json!({"threadId": "t", "turnId": "u", "item": {"type": "mcpToolCall", "id": "i", "server": server, "tool": tool, "status": status, "arguments": {}}})
    }

    fn done() -> ThreadSignal {
        ThreadSignal::TurnEnded(TurnEnd::Succeeded)
    }

    fn starts(actions: &[Action]) -> Vec<&str> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Start(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn only_a_completed_report_call_counts_as_delivered() {
        let decode = |p: Value| decode_signal(ITEM_COMPLETED, &p);
        assert_eq!(
            decode(item("ralph-worker", "report", "completed")),
            Some(ThreadSignal::Reported)
        );
        for p in [
            item("ralph-worker", "report", "failed"),
            item("ralph-worker", "report", "inProgress"),
            item("ralph-worker", "other", "completed"),
            item("mcptools", "report", "completed"),
            json!({"item": {"type": "commandExecution", "status": "completed"}}),
        ] {
            assert_eq!(decode(p), None);
        }
        assert_eq!(
            decode_signal("item/started", &item("ralph-worker", "report", "completed")),
            None
        );
    }

    #[test]
    fn turn_completed_maps_each_status() {
        let decode =
            |turn: Value| decode_signal(TURN_COMPLETED, &json!({"threadId": "t", "turn": turn}));
        assert_eq!(
            decode(json!({"id": "u", "status": "completed", "items": []})),
            Some(done())
        );
        assert_eq!(
            decode(json!({"id": "u", "status": "interrupted", "items": []})),
            Some(ThreadSignal::TurnEnded(TurnEnd::Interrupted))
        );
        assert_eq!(
            decode(
                json!({"id": "u", "status": "failed", "items": [], "error": {"message": "boom"}})
            ),
            Some(ThreadSignal::TurnEnded(TurnEnd::Failed {
                message: "boom".into(),
                transient: false
            }))
        );
        assert_eq!(
            decode(json!({"id": "u", "status": "inProgress", "items": []})),
            None
        );
    }

    #[test]
    fn escalate_drains_entries_so_process_gone_resolves_none() {
        let mut turns = Turns::default();
        turns.accept("task".into());
        turns.accept("queued".into());
        assert_eq!(turns.interrupted_turn(), None);
        turns.bind_turn(Some("u".into()));
        turns.interrupt("stop".into(), "e1".into());
        assert_eq!(turns.interrupted_turn(), Some(1));
        let (entries, texts) = turns.escalate();
        assert_eq!(entries, vec![InterruptEntry::from("e1")]);
        assert_eq!(texts, ["stop", "queued"]);
        assert_eq!(turns.interrupted_turn(), None);
        assert!(turns.process_gone().is_empty());
    }

    #[test]
    fn closing_interrupts_the_running_turn_once_its_id_is_bound() {
        let mut turns = Turns::default();
        assert!(turns.close().is_empty());
        turns.accept("task".into());
        assert!(turns.close().is_empty());
        assert_eq!(
            turns.bind_turn(Some("u".into())),
            vec![Action::Interrupt("u".into())]
        );
        assert!(turns.close().is_empty());
    }

    #[test]
    fn a_reply_during_a_turn_waits_for_the_turn_to_end() {
        let mut turns = Turns::default();
        assert_eq!(starts(&turns.accept("task".into())), ["task"]);
        assert!(turns.accept("one".into()).is_empty());
        assert!(turns.accept("two".into()).is_empty());
        turns.signal(ThreadSignal::Reported, false);
        assert_eq!(starts(&turns.signal(done(), false)), ["one"]);
        turns.signal(ThreadSignal::Reported, false);
        assert_eq!(starts(&turns.signal(done(), false)), ["two"]);
    }

    #[test]
    fn an_unreported_turn_gets_one_reminder_then_is_marked_unreported() {
        let mut turns = Turns::default();
        turns.accept("task".into());
        let first = turns.signal(done(), false);
        assert_eq!(starts(&first), [REPORT_REMINDER]);
        assert!(!first.contains(&Action::MarkUnreported));
        let second = turns.signal(done(), false);
        assert!(second.contains(&Action::MarkUnreported));
        assert!(starts(&second).is_empty());
    }

    #[test]
    fn a_failed_turn_posts_its_error_and_still_snapshots_first() {
        let mut turns = Turns::default();
        turns.accept("task".into());
        let failed = ThreadSignal::TurnEnded(TurnEnd::Failed {
            message: "boom".into(),
            transient: false,
        });
        let actions = turns.signal(failed, false);
        assert_eq!(actions[0], Action::Snapshot);
        assert!(actions.contains(&Action::PostFailure("boom".into())));
    }

    #[test]
    fn an_interrupted_turn_posts_nothing_and_closing_skips_the_snapshot() {
        let mut turns = Turns::default();
        turns.accept("task".into());
        let actions = turns.signal(ThreadSignal::TurnEnded(TurnEnd::Interrupted), false);
        assert!(!actions.iter().any(|a| matches!(a, Action::PostFailure(_))));
        turns.accept("again".into());
        let closing = turns.signal(done(), true);
        assert!(!closing.contains(&Action::Snapshot));
    }

    #[test]
    fn a_reminder_behind_a_queued_prompt_is_not_queued_twice() {
        let mut turns = Turns::default();
        turns.accept("one".into());
        turns.accept("two".into());
        assert!(starts(&turns.signal(done(), false)).contains(&"two"));
        assert!(starts(&turns.signal(done(), false)).contains(&REPORT_REMINDER));
        let last = turns.signal(done(), false);
        assert!(last.contains(&Action::MarkUnreported));
        assert!(starts(&last).is_empty());
    }

    #[test]
    fn an_unrequested_interrupted_turn_gets_the_reminder() {
        let mut turns = Turns::default();
        turns.accept("task".into());
        let ended = turns.signal(ThreadSignal::TurnEnded(TurnEnd::Interrupted), false);
        assert_eq!(starts(&ended), [REPORT_REMINDER]);
    }

    #[test]
    fn a_snapshot_comes_before_the_next_queued_start() {
        let mut turns = Turns::default();
        turns.accept("task".into());
        turns.accept("next".into());
        turns.signal(ThreadSignal::Reported, false);
        let actions = turns.signal(done(), false);
        let snapshot = actions.iter().position(|a| *a == Action::Snapshot);
        let start = actions.iter().position(|a| matches!(a, Action::Start(_)));
        assert!(snapshot < start);
    }

    #[test]
    fn a_report_emits_once_and_skips_the_reminder() {
        let mut turns = Turns::default();
        turns.accept("task".into());
        assert_eq!(
            turns.signal(ThreadSignal::Reported, false),
            [Action::Emit(WorkerEvent::Reported)]
        );
        assert!(turns.signal(ThreadSignal::Reported, false).is_empty());
        let ended = turns.signal(done(), false);
        assert!(starts(&ended).is_empty() && !ended.contains(&Action::MarkUnreported));
        assert!(turns.signal(ThreadSignal::Reported, false).is_empty());
    }

    fn completed(turn: &str, status: &str) -> Value {
        json!({"threadId": "t", "turn": {"id": turn, "status": status, "items": []}})
    }

    fn results(actions: &[Action]) -> Vec<(&str, InterruptOutcome)> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::InterruptResult { entry, outcome } => Some((entry.as_str(), *outcome)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_gone_process_resolves_the_pending_interrupt_as_gone_and_starts_nothing() {
        let mut turns = running("task", "u1");
        turns.interrupt("now".into(), "e1".into());
        let gone = turns.process_gone();
        assert_eq!(results(&gone), [("e1", InterruptOutcome::Gone)]);
        assert!(starts(&gone).is_empty());
    }

    #[test]
    fn an_interrupt_after_the_process_is_gone_resolves_as_gone_at_once() {
        let mut turns = Turns::default();
        assert!(turns.process_gone().is_empty());
        let actions = turns.interrupt("now".into(), "e2".into());
        assert_eq!(results(&actions), [("e2", InterruptOutcome::Gone)]);
        assert!(starts(&actions).is_empty());
    }

    fn running(text: &str, turn: &str) -> Turns {
        let mut turns = Turns::default();
        turns.accept(text.into());
        turns.bind_turn(Some(turn.into()));
        turns
    }

    #[test]
    fn a_running_interrupt_sends_turn_interrupt_then_cancels_on_the_matching_completion() {
        let mut turns = running("task", "u1");
        turns.accept("queued".into());
        let sent = turns.interrupt("now".into(), "e1".into());
        assert_eq!(sent, [Action::Interrupt("u1".into())]);
        let ended = turns.notification(TURN_COMPLETED, &completed("u1", "interrupted"), false);
        assert_eq!(results(&ended), [("e1", InterruptOutcome::Cancelled)]);
        assert_eq!(starts(&ended), ["now"]);
        assert!(!ended.contains(&Action::MarkUnreported));
        assert!(!ended.iter().any(|a| matches!(a, Action::PostFailure(_))));
        turns.bind_turn(Some("u2".into()));
        turns.signal(ThreadSignal::Reported, false);
        let next = turns.notification(TURN_COMPLETED, &completed("u2", "completed"), false);
        assert_eq!(starts(&next), ["queued"]);
    }

    #[test]
    fn an_idle_interrupt_reports_nothing_cancelled_and_sends_no_turn_interrupt() {
        let mut turns = Turns::default();
        let actions = turns.interrupt("now".into(), "e1".into());
        assert_eq!(results(&actions), [("e1", InterruptOutcome::Sent)]);
        assert_eq!(starts(&actions), ["now"]);
        assert!(!actions.iter().any(|a| matches!(a, Action::Interrupt(_))));
    }

    #[test]
    fn no_active_turn_error_counts_as_idle_and_other_errors_leave_the_outcome_unknown() {
        let mut turns = running("task", "u1");
        turns.interrupt("now".into(), "e1".into());
        assert!(turns.interrupt_failed(-32000).is_empty());
        assert_eq!(
            results(&turns.interrupt_failed(NO_ACTIVE_TURN)),
            [("e1", InterruptOutcome::Sent)]
        );
    }

    #[test]
    fn a_dropped_interrupt_reports_dropped_clears_the_sent_flag_and_keeps_the_text_queued() {
        let mut turns = running("task", "u1");
        turns.interrupt("now".into(), "e1".into());
        assert!(turns.interrupt_sent());
        let dropped = turns.interrupt_dropped();
        assert_eq!(results(&dropped), [("e1", InterruptOutcome::Dropped)]);
        assert!(!turns.interrupt_sent());
        let ended = turns.notification(TURN_COMPLETED, &completed("u1", "completed"), false);
        assert!(results(&ended).is_empty());
        assert_eq!(starts(&ended), ["now"]);
    }

    #[test]
    fn a_dropped_interrupt_with_nothing_pending_reports_nothing() {
        let mut turns = running("task", "u1");
        assert!(turns.interrupt_dropped().is_empty());
    }

    #[test]
    fn a_refused_interrupt_while_running_leaves_the_turn_to_end_normally() {
        let mut turns = running("task", "u1");
        turns.interrupt("now".into(), "e1".into());
        let refused = turns.interrupt_failed(NO_ACTIVE_TURN);
        assert_eq!(results(&refused), [("e1", InterruptOutcome::Sent)]);
        assert!(starts(&refused).is_empty());
        let ended = turns.notification(TURN_COMPLETED, &completed("u1", "completed"), false);
        assert!(results(&ended).is_empty());
        assert_eq!(starts(&ended), ["now"]);
        turns.bind_turn(Some("u2".into()));
        turns.signal(ThreadSignal::Reported, false);
        let next = turns.notification(TURN_COMPLETED, &completed("u2", "completed"), false);
        assert_eq!(starts(&next), [REPORT_REMINDER]);
    }

    #[test]
    fn a_missing_interrupt_reply_holds_the_prompt_until_the_turn_ends() {
        let mut turns = running("task", "u1");
        turns.interrupt("now".into(), "e1".into());
        let late_item = turns.notification(
            ITEM_COMPLETED,
            &item("ralph-worker", "report", "completed"),
            false,
        );
        assert!(late_item.is_empty());
        let ended = turns.notification(TURN_COMPLETED, &completed("u1", "completed"), false);
        assert_eq!(results(&ended), [("e1", InterruptOutcome::Sent)]);
        assert_eq!(starts(&ended), ["now"]);
    }

    #[test]
    fn only_methods_the_worker_consumes_are_mapped() {
        for method in [
            TURN_STARTED,
            TURN_COMPLETED,
            ITEM_COMPLETED,
            MCP_STARTUP_STATUS,
            SERVER_REQUEST_RESOLVED,
            TOKEN_USAGE_UPDATED,
            MODEL_REROUTED,
        ] {
            assert!(!is_unmapped(method));
        }
        assert!(is_unmapped("item/agentMessage/delta"));
    }

    #[test]
    fn events_of_another_turn_are_dropped() {
        let mut turns = running("task", "new");
        let old_report = json!({"threadId": "t", "turnId": "old", "item": {"type": "mcpToolCall", "server": "ralph-worker", "tool": "report", "status": "completed"}});
        assert!(turns
            .notification(ITEM_COMPLETED, &old_report, false)
            .is_empty());
        assert!(turns
            .notification(TURN_COMPLETED, &completed("old", "completed"), false)
            .is_empty());
        let report = json!({"threadId": "t", "turnId": "new", "item": {"type": "mcpToolCall", "server": "ralph-worker", "tool": "report", "status": "completed"}});
        assert_eq!(
            turns.notification(ITEM_COMPLETED, &report, false),
            [Action::Emit(WorkerEvent::Reported)]
        );
        assert!(is_stale(Some("a"), Some("b")));
        assert!(!is_stale(None, Some("b")));
    }

    #[test]
    fn only_an_event_of_the_bound_turn_is_current() {
        assert!(is_current(Some("a"), Some("a")));
        assert!(!is_current(Some("a"), Some("b")));
        assert!(!is_current(None, Some("a")));
        assert!(!is_current(Some("a"), None));
        assert!(!is_current(None, None));
    }

    fn bind(turns: &mut Turns, turn: &str) {
        turns.bind_turn(decode_turn_id(&json!({"turn": {"id": turn}})));
    }

    fn usage(turn: &str, input: u64) -> Value {
        let tokens = json!({"inputTokens": input, "outputTokens": 0});
        json!({"threadId": "t", "turnId": turn, "tokenUsage": {"last": tokens, "total": tokens}})
    }

    fn owns(turns: &Turns, turn: &str) -> bool {
        turns.owns_event(TOKEN_USAGE_UPDATED, &usage(turn, 0))
    }

    #[test]
    fn a_reported_turn_keeps_its_late_usage_after_the_next_turn_starts() {
        let mut turns = Turns::default();
        assert!(!owns(&turns, "u"));
        turns.accept("task".into());
        bind(&mut turns, "u");
        assert!(owns(&turns, "u"));
        assert!(!owns(&turns, "u0"));
        turns.notification(
            ITEM_COMPLETED,
            &item("ralph-worker", "report", "completed"),
            false,
        );
        let ended = turns.notification(TURN_COMPLETED, &completed("u", "completed"), false);
        assert!(starts(&ended).is_empty());
        assert!(owns(&turns, "u"));
        turns.accept("next".into());
        assert!(owns(&turns, "u"));
        bind(&mut turns, "v");
        assert!(owns(&turns, "v"));
        assert!(owns(&turns, "u"));
        assert!(!owns(&turns, "u0"));
    }

    #[test]
    fn late_usage_of_a_turn_that_ends_into_the_reminder_is_counted_once() {
        let mut turns = Turns::default();
        let mut tally = TurnUsage::new(Some("a".into()));
        let mut observe = |turns: &Turns, turn: &str, total: u64| {
            let params = usage(turn, total);
            let event = decode_usage_event(TOKEN_USAGE_UPDATED, &params).unwrap();
            tally.observe(event, turns.owns_event(TOKEN_USAGE_UPDATED, &params));
            tally.take()
        };
        turns.accept("task".into());
        bind(&mut turns, "u");
        assert_eq!(observe(&turns, "u", 10)[0].usage.input_uncached, 10);
        let ended = turns.notification(TURN_COMPLETED, &completed("u", "completed"), false);
        assert_eq!(starts(&ended), [REPORT_REMINDER]);
        assert_eq!(observe(&turns, "u", 15)[0].usage.input_uncached, 5);
        bind(&mut turns, "v");
        assert_eq!(observe(&turns, "u", 22)[0].usage.input_uncached, 7);
        assert_eq!(observe(&turns, "v", 30)[0].usage.input_uncached, 8);
        assert!(observe(&turns, "u0", 40).is_empty());
    }

    #[test]
    fn a_reroute_belongs_to_the_bound_turn_even_without_a_turn_id() {
        let reroute = |turn: Option<&str>| match turn {
            Some(turn) => json!({"threadId": "t", "turnId": turn, "toModel": "b"}),
            None => json!({"threadId": "t", "toModel": "b"}),
        };
        let mut turns = Turns::default();
        assert!(!turns.owns_event(MODEL_REROUTED, &reroute(None)));
        turns.accept("task".into());
        bind(&mut turns, "u");
        assert!(turns.owns_event(MODEL_REROUTED, &reroute(None)));
        assert!(turns.owns_event(MODEL_REROUTED, &reroute(Some("u"))));
        turns.notification(TURN_COMPLETED, &completed("u", "completed"), false);
        bind(&mut turns, "v");
        assert!(!turns.owns_event(MODEL_REROUTED, &reroute(Some("u"))));
        assert!(turns.owns_event(MODEL_REROUTED, &reroute(Some("v"))));
    }

    #[test]
    fn a_completion_buffered_before_the_start_response_still_ends_the_turn() {
        let mut turns = Turns::default();
        turns.accept("task".into());
        turns.bind_turn(decode_turn_id(&json!({"turn": {"id": "u1"}})));
        let ended = turns.notification(TURN_COMPLETED, &completed("u1", "completed"), false);
        assert!(ended.contains(&Action::Emit(WorkerEvent::TurnEnded(TurnEnd::Succeeded))));
        assert_eq!(starts(&ended), [REPORT_REMINDER]);
    }

    #[test]
    fn an_interrupt_before_the_turn_id_is_known_is_sent_once_it_binds() {
        let mut turns = Turns::default();
        turns.accept("task".into());
        assert!(turns.interrupt("now".into(), "e1".into()).is_empty());
        let started = json!({"threadId": "t", "turn": {"id": "u1"}});
        assert_eq!(
            turns.notification(TURN_STARTED, &started, false),
            [Action::Interrupt("u1".into())]
        );
    }

    #[test]
    fn a_second_interrupt_during_result_grace_is_dropped_and_runs_next() {
        let mut turns = running("task", "u1");
        assert_eq!(
            turns.interrupt("first".into(), "e1".into()),
            [Action::Interrupt("u1".into())]
        );
        turns.enter_grace();
        let second = turns.interrupt("second".into(), "e2".into());
        assert_eq!(results(&second), [("e2", InterruptOutcome::Dropped)]);
        assert!(!second.iter().any(|a| matches!(a, Action::Interrupt(_))));
        let ended = turns.notification(TURN_COMPLETED, &completed("u1", "completed"), false);
        assert_eq!(results(&ended), [("e1", InterruptOutcome::Sent)]);
        assert_eq!(starts(&ended), ["second"]);
        turns.bind_turn(Some("u2".into()));
        assert_eq!(
            turns.interrupt("third".into(), "e3".into()),
            [Action::Interrupt("u2".into())]
        );
    }

    #[test]
    fn an_interrupt_during_result_grace_without_prior_interrupt_is_dropped() {
        let mut turns = running("task", "u1");
        turns.enter_grace();
        let actions = turns.interrupt("now".into(), "e1".into());
        assert_eq!(results(&actions), [("e1", InterruptOutcome::Dropped)]);
        assert!(!actions.iter().any(|a| matches!(a, Action::Interrupt(_))));
        assert!(!turns.interrupt_sent());
        let ended = turns.notification(TURN_COMPLETED, &completed("u1", "completed"), false);
        assert!(results(&ended).is_empty());
        assert_eq!(starts(&ended), ["now"]);
    }

    #[test]
    fn enter_grace_while_idle_is_ignored() {
        let mut turns = Turns::default();
        turns.enter_grace();
        let idle = turns.interrupt("now".into(), "e1".into());
        assert_eq!(results(&idle), [("e1", InterruptOutcome::Sent)]);
        assert_eq!(starts(&idle), ["now"]);
        turns.bind_turn(Some("u1".into()));
        assert_eq!(
            turns.interrupt("next".into(), "e2".into()),
            [Action::Interrupt("u1".into())]
        );
    }

    #[test]
    fn interrupt_dropped_does_not_clear_result_grace() {
        let mut turns = running("task", "u1");
        assert_eq!(
            turns.interrupt("first".into(), "e1".into()),
            [Action::Interrupt("u1".into())]
        );
        turns.enter_grace();
        assert_eq!(
            results(&turns.interrupt_dropped()),
            [("e1", InterruptOutcome::Dropped)]
        );
        assert!(!turns.interrupt_sent());
        let second = turns.interrupt("second".into(), "e2".into());
        assert_eq!(results(&second), [("e2", InterruptOutcome::Dropped)]);
        assert!(!second.iter().any(|a| matches!(a, Action::Interrupt(_))));
        let ended = turns.notification(TURN_COMPLETED, &completed("u1", "completed"), false);
        assert!(results(&ended).is_empty());
        assert_eq!(starts(&ended), ["second"]);
    }

    #[test]
    fn a_gone_process_during_result_grace_still_reports_gone() {
        let mut turns = running("task", "u1");
        turns.enter_grace();
        assert!(turns.process_gone().is_empty());
        let actions = turns.interrupt("now".into(), "e1".into());
        assert_eq!(results(&actions), [("e1", InterruptOutcome::Gone)]);
        assert!(starts(&actions).is_empty());
    }
}
