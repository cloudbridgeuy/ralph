use crate::chat_help::Command;
use crate::chat_send_it::SendItCommand;
use crate::chat_stage::StageCommand;
use crate::chat_status::Route;
use crate::chat_thread_cmd::ThreadOp;
use crate::schedule_command::ScheduleCommand;
use crate::watch_command::WatchCommand;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runs {
    Command,
    OwnFrame,
    Turn,
    Client,
    Refused,
}

pub fn not_served(line: &str) -> String {
    format!("{} is not served over --connect", line.trim())
}

const WORKERS_USAGE: &str =
    "Usage: /workers [<id>] or /workers costs [harness|model|role|ticket] [today|7d|all]";

pub fn malformed(route: &Route) -> Option<&'static str> {
    match route {
        Route::Send(text) if Command::Workers.args(text.trim()).is_some() => Some(WORKERS_USAGE),
        _ => None,
    }
}

pub fn runs(route: &Route) -> Runs {
    match route {
        Route::ListInbox(_)
        | Route::PeekInbox(_)
        | Route::DropInbox(_)
        | Route::InboxUsage
        | Route::Watch(_)
        | Route::Schedule(_)
        | Route::History(_)
        | Route::HistoryRefused { .. }
        | Route::Workers(_)
        | Route::WorkerCosts(_)
        | Route::Direct(_)
        | Route::Config => Runs::Command,
        Route::Stage(command) => match command {
            StageCommand::Add(_) | StageCommand::Done(_) | StageCommand::Edit { .. } => {
                Runs::Command
            }
            StageCommand::Show | StageCommand::Raw => Runs::OwnFrame,
            StageCommand::Usage => Runs::Client,
        },
        Route::ThreadOp { op, .. } => match op {
            Ok(ThreadOp::Ls { .. }) => Runs::Command,
            Ok(
                ThreadOp::Open(_)
                | ThreadOp::Pull(_)
                | ThreadOp::Park(_)
                | ThreadOp::Revive(_)
                | ThreadOp::Drop(_)
                | ThreadOp::Merge { .. },
            ) => Runs::OwnFrame,
            Err(_) => Runs::Client,
        },
        Route::DropAllInbox
        | Route::Switch { parsed: Ok(_), .. }
        | Route::Surf { .. }
        | Route::CloseThread { parsed: Ok(_), .. }
        | Route::Answer(Ok(_)) => Runs::OwnFrame,
        Route::SendIt(command) => match command {
            SendItCommand::Usage
            | SendItCommand::Status
            | SendItCommand::Off
            | SendItCommand::Save { .. }
            | SendItCommand::Templates => Runs::OwnFrame,
            SendItCommand::Propose(_) | SendItCommand::Edit | SendItCommand::Go => Runs::Turn,
        },
        Route::Send(_) | Route::ReadInbox(_) | Route::Hold(_) => Runs::Turn,
        Route::Switch { parsed: Err(_), .. }
        | Route::CloseThread { parsed: Err(_), .. }
        | Route::Answer(Err(_))
        | Route::Shell(_)
        | Route::Diff(_)
        | Route::View(_)
        | Route::Rerender(_)
        | Route::Help(_)
        | Route::Mistyped(_)
        | Route::Ignore
        | Route::Mute(_)
        | Route::Info
        | Route::Web(_)
        | Route::Tour(_)
        | Route::Open(_) => Runs::Client,
        Route::Nudge(_) => Runs::Refused,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lands {
    Output,
    Prompt,
}

pub fn lands(route: &Route) -> Lands {
    match route {
        Route::ListInbox(_)
        | Route::PeekInbox(_)
        | Route::InboxUsage
        | Route::History(_)
        | Route::HistoryRefused { .. }
        | Route::Workers(_)
        | Route::WorkerCosts(_)
        | Route::Config
        | Route::Diff(_)
        | Route::Tour(_)
        | Route::View(_)
        | Route::Rerender(_)
        | Route::Help(_)
        | Route::Watch(WatchCommand::List | WatchCommand::Usage)
        | Route::Schedule(ScheduleCommand::List | ScheduleCommand::Usage)
        | Route::Stage(StageCommand::Show | StageCommand::Raw | StageCommand::Usage)
        | Route::SendIt(SendItCommand::Status | SendItCommand::Templates | SendItCommand::Usage)
        | Route::ThreadOp {
            op: Ok(ThreadOp::Ls { .. }),
            ..
        } => Lands::Output,
        _ => Lands::Prompt,
    }
}

#[cfg(test)]
mod tests;
