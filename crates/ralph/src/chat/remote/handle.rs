use super::{print_or_exit, send_it_request, stage, thread_request, Flow, RemoteSession};
use crate::chat::prompt::screen_columns;
use crate::chat::queue::Queue;
use crate::chat::schedule::Keyboard;
use crate::chat::term_loop::run_turn;
use crate::signal;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_memory::Trigger;
use ralph_core::chat_status::{route_input, EmptySubmit, Route};
use ralph_server::chat::ask::Ask;
use ralph_server::chat::port::TurnCall;
use ralph_server::chat::turn::TurnOutcome;
use std::collections::BTreeSet;
use std::error::Error;

fn send(remote: &RemoteSession, text: &str) -> Result<Flow, Box<dyn Error>> {
    let call = TurnCall {
        trigger: Trigger::User,
        logged: &[],
        sent: text,
    };
    let (outcome, _) = run_turn(remote, &call, |run| {
        let cancel = CancelToken::default();
        let _armed = signal::arm(&cancel);
        run(&cancel);
        Queue::default()
    })?;
    Ok(if outcome == TurnOutcome::Exit {
        Flow::Exit
    } else {
        Flow::Continue
    })
}

pub(super) fn handle(remote: &RemoteSession, line: &str) -> Result<Flow, Box<dyn Error>> {
    handle_line(remote, line, &mut Keyboard { editor: &[] })
}

fn handle_line(
    remote: &RemoteSession,
    line: &str,
    _ask: &mut dyn Ask,
) -> Result<Flow, Box<dyn Error>> {
    remote.settle_redial()?;
    let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new());
    if let Route::Send(text) = &route {
        return send(remote, text);
    }
    if let Route::Answer(parsed) = route {
        return match parsed {
            Ok(args) => Ok(print_or_exit(remote.answer(args)?)),
            Err(usage) => {
                println!("{usage}");
                Ok(Flow::Continue)
            }
        };
    }
    if let Some(request) =
        send_it_request(&route, remote.attached.borrow().clone(), screen_columns())
    {
        return Ok(print_or_exit(remote.send_it_screen(request)?));
    }
    if let Route::Stage(command) = &route {
        return Ok(print_or_exit(stage::run(remote, command, line)?));
    }
    if let Route::CloseThread { parsed, .. } = route {
        return Ok(print_or_exit(remote.close(parsed)?));
    }
    match thread_request(&route) {
        Some(Ok(cmd)) => Ok(print_or_exit(remote.thread(cmd)?)),
        Some(Err(message)) => {
            println!("{message}");
            Ok(Flow::Continue)
        }
        None if matches!(route, Route::Ignore) || line.trim().is_empty() => Ok(Flow::Continue),
        None => {
            println!("{} is not served over --connect", line.trim());
            Ok(Flow::Continue)
        }
    }
}

#[cfg(test)]
mod tests;
