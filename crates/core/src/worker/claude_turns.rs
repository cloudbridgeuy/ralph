use super::{interrupted_end, Action, ThreadSignal, TurnEnd, Turns, WorkerEvent};

pub struct WorkerNow {
    pub closing: bool,
    pub last_report_working: bool,
}

pub fn claude_turn_signal(turns: &mut Turns, signal: ThreadSignal, now: &WorkerNow) -> Vec<Action> {
    match signal {
        ThreadSignal::TurnEnded(end) if turns.is_idle() => self_started_end(end, now),
        ThreadSignal::TurnEnded(end) => {
            let end = interrupted_end(end, turns.interrupt_sent());
            turns.signal(ThreadSignal::TurnEnded(end), now.closing)
        }
        other => turns.signal(other, now.closing),
    }
}

fn self_started_end(end: TurnEnd, now: &WorkerNow) -> Vec<Action> {
    let failure = match &end {
        TurnEnd::Failed { message, .. } if now.last_report_working && !now.closing => {
            Some(Action::PostFailure(message.clone()))
        }
        _ => None,
    };
    let mut actions = Vec::from_iter((!now.closing).then_some(Action::Snapshot));
    actions.push(Action::Emit(WorkerEvent::TurnEnded(end)));
    actions.extend(failure);
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONGEST_ORDER: u32 = 6;

    #[derive(Debug, Clone, Copy)]
    enum Event {
        Prompt,
        Report,
        Success,
        Failure,
        Gone,
    }

    const EVENTS: [Event; 5] = [
        Event::Prompt,
        Event::Report,
        Event::Success,
        Event::Failure,
        Event::Gone,
    ];

    #[derive(Default)]
    struct Model {
        turns: Turns,
        prompt_in_flight: bool,
        gone: bool,
    }

    impl Model {
        fn step(&mut self, event: Event, now: &WorkerNow, order: &[Event]) {
            match event {
                Event::Prompt => {
                    self.turns.accept("task".into());
                    self.prompt_in_flight = true;
                }
                Event::Report => {
                    claude_turn_signal(&mut self.turns, ThreadSignal::Reported, now);
                }
                Event::Gone => {
                    self.turns.process_gone();
                    self.gone = true;
                }
                Event::Success => self.end(TurnEnd::Succeeded, now, order),
                Event::Failure => self.end(failed(), now, order),
            }
        }

        fn end(&mut self, end: TurnEnd, now: &WorkerNow, order: &[Event]) {
            let signal = ThreadSignal::TurnEnded(end.clone());
            let actions = claude_turn_signal(&mut self.turns, signal, now);
            if self.prompt_in_flight {
                let ends = actions
                    .iter()
                    .filter(|action| matches!(action, Action::Emit(WorkerEvent::TurnEnded(_))));
                assert_eq!(ends.count(), 1, "{order:?}");
                self.prompt_in_flight = actions
                    .iter()
                    .any(|action| matches!(action, Action::Start(_)));
            } else if self.gone {
                assert_eq!(actions, [], "{order:?}");
            } else {
                let posts = end == failed() && now.last_report_working && !now.closing;
                let mut expected = Vec::from_iter((!now.closing).then_some(Action::Snapshot));
                expected.push(Action::Emit(WorkerEvent::TurnEnded(end)));
                expected.extend(posts.then(|| Action::PostFailure("boom".into())));
                assert_eq!(actions, expected, "{order:?}");
            }
        }
    }

    fn failed() -> TurnEnd {
        TurnEnd::Failed {
            message: "boom".into(),
            transient: false,
        }
    }

    fn orders() -> impl Iterator<Item = Vec<Event>> {
        (0..EVENTS.len().pow(LONGEST_ORDER)).map(|code| {
            (0..LONGEST_ORDER)
                .map(|place| EVENTS[code / EVENTS.len().pow(place) % EVENTS.len()])
                .collect()
        })
    }

    fn every_order_holds(now: &WorkerNow) {
        for order in orders() {
            let mut model = Model::default();
            for event in &order {
                model.step(*event, now, &order);
            }
        }
    }

    #[test]
    fn a_self_started_turn_snapshots_before_it_ends_unless_closing() {
        for closing in [false, true] {
            let now = WorkerNow {
                closing,
                last_report_working: false,
            };
            let signal = ThreadSignal::TurnEnded(TurnEnd::Succeeded);
            let actions = claude_turn_signal(&mut Turns::default(), signal, &now);
            let mut expected = vec![Action::Emit(WorkerEvent::TurnEnded(TurnEnd::Succeeded))];
            if !closing {
                expected.insert(0, Action::Snapshot);
            }
            assert_eq!(actions, expected, "closing {closing}");
        }
    }

    #[test]
    fn a_result_with_no_prompt_in_flight_only_ends_the_turn() {
        for closing in [false, true] {
            every_order_holds(&WorkerNow {
                closing,
                last_report_working: false,
            });
        }
    }

    #[test]
    fn a_failed_result_after_working_also_posts_one_failure_unless_closing() {
        for closing in [false, true] {
            every_order_holds(&WorkerNow {
                closing,
                last_report_working: true,
            });
        }
    }
}
