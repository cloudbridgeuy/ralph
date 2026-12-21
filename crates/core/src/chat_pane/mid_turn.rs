use crate::chat_runs::{runs, Runs};
use crate::chat_stage::StageCommand;
use crate::chat_status::Route;
use crate::chat_switch::SwitchRequest;
use crate::chat_thread::ThreadRef;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MidTurn {
    Steer(Option<ThreadRef>),
    Serve,
    Show,
    Queue,
}

pub fn mid_turn(
    route: &Route,
    viewing: Option<&ThreadRef>,
    turn_on: Option<&ThreadRef>,
) -> MidTurn {
    match route {
        Route::Switch {
            parsed: Ok(SwitchRequest::Main),
            ..
        } => MidTurn::Steer(None),
        Route::Switch {
            parsed: Ok(SwitchRequest::Thread(name)),
            ..
        } => MidTurn::Steer(Some(name.clone())),
        Route::Stage(StageCommand::Show | StageCommand::Raw) => MidTurn::Show,
        _ if runs(route) != Runs::Command => MidTurn::Queue,
        _ if route.runs_mid_turn() || viewing != turn_on => MidTurn::Serve,
        _ => MidTurn::Queue,
    }
}
