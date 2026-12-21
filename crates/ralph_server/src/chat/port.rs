use crate::chat::turn::TurnOutcome;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_memory::Trigger;
use ralph_core::chat_send_it::SendItRunId;
use ralph_core::chat_status::Status;
use ralph_core::program_status::Phase;
use ralph_core::worker::Report;
use std::error::Error;

pub struct TurnCall<'a> {
    pub trigger: Trigger,
    pub logged: &'a [String],
    pub sent: &'a str,
}

pub trait SessionPort {
    fn around(&self, run: &mut dyn FnMut());
    fn turn(&self, call: &TurnCall, cancel: &CancelToken) -> Result<TurnOutcome, Box<dyn Error>>;
    fn turn_in_run(
        &self,
        call: &TurnCall,
        _run: Option<&SendItRunId>,
        cancel: &CancelToken,
    ) -> Result<TurnOutcome, Box<dyn Error>> {
        self.turn(call, cancel)
    }
    fn set_phase(&self, phase: Phase);
    fn refresh(&self);
    fn status(&self) -> Status;
    fn unread(&self) -> Vec<Report>;
    fn take_cost(&self) -> Option<f64>;
    fn turns(&self) -> u64;
    fn end_session(&self);
}
