use super::close::{close_consent, unanswered};
use super::idle::lock;
use super::watch::watch;
use super::{
    local, print_or_exit, send_it_request, stage, thread_request, Flow, Reattach, RemoteSession,
    NOT_SENT,
};
use crate::chat::prompt::screen_columns;
use crate::chat::queue::Queue;
use crate::chat::schedule::Keyboard;
use crate::chat::term_loop::run_turn;
use crate::chat::tour;
use crate::signal;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_help::Command;
use ralph_core::chat_memory::Trigger;
use ralph_core::chat_pair::{QuestionKind, INFO_ONLY_IN_PANE};
use ralph_core::chat_pane::BusyText;
use ralph_core::chat_runs::{lands, malformed, not_served, runs, Runs};
use ralph_core::chat_status::{route_input, EmptySubmit, Route, WebCommand};
use ralph_core::chat_thread::{resolve, Accepts, AutoMode, ThreadRef};
use ralph_core::chat_thread_auto::settle_ask;
use ralph_core::chat_thread_cmd::{drop_question, ThreadOp};
use ralph_core::serve_close::Consent;
use ralph_core::tour::command::TourCommand;
use ralph_server::chat::ask::Ask;
use ralph_server::chat::port::TurnCall;
use ralph_server::chat::serve_proto::{ClientMsg, ServerMsg, ThreadCmd};
use ralph_server::chat::turn::{draft_after, TurnOutcome};
use std::collections::BTreeSet;
use std::error::Error;

fn send(remote: &RemoteSession, typed: &str) -> Result<Flow, Box<dyn Error>> {
    let text = match remote.prepare(typed) {
        Ok(text) => text,
        Err(stopped) => return Ok(stopped),
    };
    let call = TurnCall {
        trigger: Trigger::User,
        logged: &[],
        sent: &text,
    };
    let (outcome, _) = run_turn(remote, &call, |run| {
        let cancel = CancelToken::default();
        let _armed = signal::arm(&cancel);
        run(&cancel);
        Queue::default()
    })?;
    if let Some(draft) = draft_after(outcome, typed.to_string()) {
        remote.prefill.replace(Some(draft));
    }
    if outcome == TurnOutcome::Unanswered {
        remote.shown.term.unanswered();
    }
    Ok(if outcome == TurnOutcome::Exit {
        Flow::Exit
    } else {
        Flow::Continue
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Gate {
    Open,
    Ask {
        question: String,
        merge_label: Option<String>,
    },
}

fn gate(route: &Route, merge_named: impl FnOnce(&ThreadRef) -> String) -> Gate {
    match route {
        Route::ThreadOp { op: Ok(op), .. } => match op {
            ThreadOp::Drop(name) => Gate::Ask {
                question: drop_question(&name.to_label()),
                merge_label: None,
            },
            ThreadOp::Merge { name, view: false } => {
                let name = merge_named(name);
                Gate::Ask {
                    question: settle_ask(&name, AutoMode::Merge),
                    merge_label: Some(name),
                }
            }
            _ => Gate::Open,
        },
        _ => Gate::Open,
    }
}

fn merge_named(remote: &RemoteSession, name: &ThreadRef) -> String {
    let resolved = match RemoteSession::side(&remote.target, &ClientMsg::Threads) {
        Ok(ServerMsg::Threads { rows }) => {
            resolve(name, &rows, Accepts::OPEN).ok().and_then(|id| {
                rows.iter()
                    .find(|row| row.id == id)
                    .map(|row| row.label.with_id(row.id.as_str()))
            })
        }
        _ => None,
    };
    resolved.unwrap_or_else(|| name.to_string())
}

fn consents(remote: &RemoteSession, ask: &mut dyn Ask, question: &str) -> bool {
    let cancel = CancelToken::default();
    let _armed = signal::arm(&cancel);
    let answer = remote.asking_outside_a_turn(&cancel, || {
        remote.ask_with(ask, QuestionKind::YesNo, question)
    });
    let answer = answer.flatten();
    close_consent(answer.as_deref(), signal::is_terminated()) == Some(Consent::Yes)
}

pub(super) fn handle(remote: &RemoteSession, line: &str) -> Result<Flow, Box<dyn Error>> {
    handle_line(remote, line, &mut Keyboard { editor: &[] })
}

fn handle_line(
    remote: &RemoteSession,
    line: &str,
    ask: &mut dyn Ask,
) -> Result<Flow, Box<dyn Error>> {
    handle_in(
        remote,
        line,
        ask,
        &ralph_server::config::config_dir(),
        tour::replay,
    )
}

pub(super) fn handle_in(
    remote: &RemoteSession,
    line: &str,
    ask: &mut dyn Ask,
    config: &std::path::Path,
    play: impl FnOnce(
        &ralph_core::tour::CheckedBundle,
        &[String],
        ralph_core::tour::saved::TourId,
    ) -> Result<(), String>,
) -> Result<Flow, Box<dyn Error>> {
    let meta = lock(&remote.stream).meta.clone();
    let skills = meta.map(|meta| meta.skills).unwrap_or_default();
    let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new()).allowing(&skills);
    if let Route::Tour(command) = &route {
        if !matches!(command, TourCommand::Worker(_)) {
            let output = tour::manage(command, config, screen_columns(), play);
            if !output.is_empty() {
                remote.printer.line(&output);
            }
            return Ok(Flow::Continue);
        }
    }
    if let Route::Open(parsed) = &route {
        match parsed {
            Ok(id) => remote.printer.line(&format_args!(
                "Cannot open a worker from connected chat. Run ralph open {id} --store <DIR> [--thread <name>] on the serve host."
            )),
            Err(error) => remote.printer.line(error),
        }
        return Ok(Flow::Continue);
    }
    if let Route::Mute(command) = route {
        return local::run_mute(remote, command);
    }
    if let Route::Mistyped(typo) = route {
        remote.printer.line(&typo.notice());
        remote.prefill.replace(Some(typo.draft()));
        remote.typing.stopped.set(true);
        return Ok(Flow::Continue);
    }
    if route == Route::Info {
        remote.printer.line(&INFO_ONLY_IN_PANE);
        return Ok(Flow::Continue);
    }
    if let Route::Web(command) = route {
        if !matches!(command, WebCommand::Show(_)) {
            return local::web(remote, command);
        }
    }
    let holds = Command::Hold.args(line.trim()).is_some();
    let reads_inbox = holds
        || matches!(
            route,
            Route::ReadInbox(_) | Route::DropAllInbox | Route::Ignore
        );
    let settled = remote.settle_redial().map_err(|error| match reads_inbox {
        true => unanswered(error),
        false => error,
    })?;
    match settled {
        Some(Reattach::Restored) => {}
        Some(Reattach::FellBackToMain) => {
            remote.printer.line(&NOT_SENT);
            remote.typing.give_back(line);
            return Ok(Flow::Continue);
        }
        None => return Ok(Flow::Exit),
    }
    let route = route.retraced(remote.trail().earlier());
    if reads_inbox {
        let (thread, line) = (remote.attached.borrow().clone(), line.to_string());
        return remote.report_turn(match holds {
            true => ClientMsg::Hold {
                thread,
                line,
                progress: remote.stdout_is_tty,
            },
            false => ClientMsg::Inbox { thread, line },
        });
    }
    if let Some(usage) = malformed(&route) {
        remote.printer.line(&usage);
        return Ok(Flow::Continue);
    }
    let (consent, merge_label) = match gate(&route, |name| merge_named(remote, name)) {
        Gate::Open => (Consent::No, None),
        Gate::Ask {
            question,
            merge_label,
        } if consents(remote, ask, &question) => (Consent::Yes, merge_label),
        Gate::Ask { .. } if signal::is_terminated() => return Ok(Flow::Exit),
        Gate::Ask { .. } => {
            remote.printer.line(&"cancelled, nothing sent");
            return Ok(Flow::Continue);
        }
    };
    match runs(&route) {
        Runs::Command => {
            let reply = remote.command(line, screen_columns())?;
            return Ok(remote.say_or_exit(lands(&route), reply));
        }
        Runs::Refused => {
            remote.printer.line(&not_served(line));
            return Ok(Flow::Continue);
        }
        Runs::OwnFrame | Runs::Turn | Runs::Client => {}
    }
    if let Route::Web(command) = route {
        return local::web(remote, command);
    }
    if let Route::Send(text) = &route {
        return send(remote, text);
    }
    if let Route::Answer(parsed) = route {
        return match parsed {
            Ok(args) => Ok(print_or_exit(remote, remote.answer(args)?)),
            Err(usage) => {
                remote.printer.line(&usage);
                Ok(Flow::Continue)
            }
        };
    }
    if let Some(request) =
        send_it_request(&route, remote.attached.borrow().clone(), screen_columns())
    {
        return Ok(remote.say_or_exit(lands(&route), remote.send_it_screen(request)?));
    }
    if let Route::Stage(command) = &route {
        return Ok(remote.say_or_exit(lands(&route), stage::run(remote, command)?));
    }
    if let Route::CloseThread { parsed, .. } = route {
        return Ok(print_or_exit(remote, remote.close(parsed)?));
    }
    if let Route::Shell(line) = &route {
        return Ok(remote.run_shell(line));
    }
    if let Route::Help(_) | Route::View(_) | Route::Rerender(_) | Route::Diff(_) | Route::Tour(_) =
        &route
    {
        return local::run(remote, route);
    }
    match thread_request(&route, consent) {
        Some(Ok(cmd)) => {
            let switches = matches!(
                cmd,
                ThreadCmd::Switch { .. } | ThreadCmd::SwitchCreate { .. } | ThreadCmd::Main
            );
            let busy = merge_label.map(|name| BusyText::merging(&name));
            let sign = match (busy, remote.typing.link.as_ref()) {
                (Some(text), Some(panel)) => Some(panel.show_busy(text)),
                (Some(text), None) => {
                    remote.printer.line(&text.as_str());
                    None
                }
                (None, _) => None,
            };
            let reply = remote.thread(cmd);
            drop(sign);
            match print_or_exit(remote, reply?) {
                Flow::Continue if switches => watch(remote, None),
                flow => Ok(flow),
            }
        }
        Some(Err(message)) => {
            remote.printer.line(&message);
            Ok(Flow::Continue)
        }
        None => Ok(Flow::Continue),
    }
}

#[cfg(test)]
mod tests;
