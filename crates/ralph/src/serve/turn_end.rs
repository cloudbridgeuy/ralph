use super::ask::{ask_proposed, asks_after, Wire};
use super::clients::write_frame;
use super::connection::turn_reply;
use super::open::OpenSession;
use ralph_core::chat_suggestion::{turn_end, Next, Prefill, TurnEnd};
use ralph_server::chat::port::SessionPort;
use ralph_server::chat::serve_proto::ServerMsg;
use ralph_server::chat::turn::TurnOutcome;
use ralph_server::warn::warn_if_err;
use std::error::Error;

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
    if outcome == TurnOutcome::Unanswered {
        return Some(ServerMsg::Unanswered);
    }
    open.session.refresh();
    match turn_end(TurnEnd {
        auto_hold: open.auto_hold,
        replied: outcome == TurnOutcome::Replied && !asked,
        draft: None,
        suggestion,
        status: &open.session.status(),
    }) {
        Next::Hold(filter) => Some(ServerMsg::Hold {
            line: filter.render(),
        }),
        Next::Prefill(Prefill::Suggestion(line)) => Some(ServerMsg::Prefill { line }),
        Next::Prefill(Prefill::Draft(_)) | Next::Nothing => None,
    }
}
