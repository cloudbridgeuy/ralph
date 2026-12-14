use super::ask::{ask_proposed, asks_after, Wire};
use super::clients::write_frame;
use super::connection::turn_reply;
use super::open::OpenSession;
use ralph_core::chat_suggestion::{turn_end, Next, Prefill, Suggestion, TurnEnd};
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::serve_proto::ServerMsg;
use ralph_server::chat::turn::TurnOutcome;
use ralph_server::warn::warn_if_err;
use std::error::Error;

enum AskAfter {
    Asked,
    NotAsked,
}

enum HoldPolicy {
    Auto,
    Manual,
}

pub(super) fn finish(
    open: &OpenSession,
    outcome: Result<TurnOutcome, Box<dyn Error>>,
    wire: &mut Wire,
) -> Result<ServerMsg, String> {
    let asked = asks_after(&outcome) && ask_proposed(open, wire);
    let next = outcome
        .as_ref()
        .ok()
        .and_then(|outcome| next_frame(open, *outcome, asked));
    if let Some(next) = next {
        warn_if_err(
            write_frame(wire.writer, wire.id, &next),
            "Failed to send the next step",
        );
    }
    turn_reply(outcome, || ServerMsg::TurnDone)
}

fn next_frame(open: &OpenSession, outcome: TurnOutcome, asked: bool) -> Option<ServerMsg> {
    let suggestion = open.session.turn.suggestions.take();
    let policy = if open.auto_hold {
        HoldPolicy::Auto
    } else {
        HoldPolicy::Manual
    };
    let ask = if asked {
        AskAfter::Asked
    } else {
        AskAfter::NotAsked
    };
    resolve_next(&open.session, outcome, suggestion, policy, ask)
}

fn resolve_next(
    port: &dyn SessionPort,
    outcome: TurnOutcome,
    suggestion: Option<Suggestion>,
    policy: HoldPolicy,
    ask: AskAfter,
) -> Option<ServerMsg> {
    port.refresh();
    if outcome == TurnOutcome::Unanswered {
        return Some(ServerMsg::Unanswered);
    }
    match turn_end(TurnEnd {
        auto_hold: matches!(policy, HoldPolicy::Auto),
        replied: outcome == TurnOutcome::Replied && matches!(ask, AskAfter::NotAsked),
        draft: None,
        suggestion,
        status: &port.status(),
    }) {
        Next::Hold(filter) => Some(ServerMsg::Hold {
            line: filter.render(),
        }),
        Next::Prefill(Prefill::Suggestion(line)) => Some(ServerMsg::Prefill { line }),
        Next::Prefill(Prefill::Draft(_)) | Next::Nothing => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::cancel::CancelToken;
    use ralph_core::chat_status::Status;
    use ralph_core::program_status::Phase;
    use ralph_core::worker::Report;
    use ralph_server::chat::port::TurnCall;
    use std::cell::Cell;

    #[derive(Default)]
    struct CountingPort {
        refreshes: Cell<usize>,
    }

    impl SessionPort for CountingPort {
        fn around(&self, run: &mut dyn FnMut()) {
            run();
        }

        fn turn(
            &self,
            _call: &TurnCall,
            _cancel: &CancelToken,
        ) -> Result<TurnOutcome, Box<dyn Error>> {
            Ok(TurnOutcome::Unanswered)
        }

        fn set_phase(&self, _phase: Phase) {}

        fn refresh(&self) {
            self.refreshes.set(self.refreshes.get() + 1);
        }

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

    #[test]
    fn resolve_next_refreshes_session_on_unanswered_turn() {
        let port = CountingPort::default();
        let frame = resolve_next(
            &port,
            TurnOutcome::Unanswered,
            None,
            HoldPolicy::Manual,
            AskAfter::NotAsked,
        );
        assert!(matches!(frame, Some(ServerMsg::Unanswered)));
        assert_eq!(port.refreshes.get(), 1);
    }
}
