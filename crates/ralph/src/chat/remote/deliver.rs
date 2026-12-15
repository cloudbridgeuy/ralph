use super::catch_up::Missed;
use super::liveness::reconnect;
use super::{
    after_reconnect, handle, settle, watch, AfterReconnect, Dialed, Loss, Reattach, RemoteSession,
    NOT_SENT,
};
use ralph_core::cancel::CancelToken;
use ralph_core::program_resume::Departure;
use ralph_core::serve_hold_seat::{HoldId, ResumeNumber};
use ralph_server::chat::serve_proto::TurnCursor;
use std::error::Error;

pub(super) struct Lost {
    pub(super) request: u64,
    pub(super) from: TurnCursor,
    pub(super) hold: Option<HoldId>,
    pub(super) resumes: ResumeNumber,
    pub(super) cancel: CancelToken,
    pub(super) gives_back: bool,
}

pub(super) type Reconnected = (Reattach, Vec<Missed>);

pub(super) fn deliver(
    remote: &RemoteSession,
    line: &str,
) -> Result<Option<Departure>, Box<dyn Error>> {
    let mut resent = false;
    remote.prepared.take();
    remote.lost.take();
    loop {
        let error = match settle(remote.typing.noted(handle(remote, line), line)) {
            Ok(flow) => return Ok(flow.departure()),
            Err(error) => error,
        };
        let Some(&seen) = error.downcast_ref::<Loss>() else {
            return Err(error);
        };
        let (reattach, missed) = match reconnect(remote)? {
            Dialed::Up(up) => up,
            Dialed::UserQuit => return Ok(Some(Departure::UserQuit)),
            Dialed::Terminated => return Ok(Some(Departure::Restart)),
        };
        let loss = if resent { Loss::Unanswered } else { seen };
        let after = match remote.typing.queued.get() {
            true => AfterReconnect::NotResent,
            false => after_reconnect(loss, reattach),
        };
        let lost = remote.lost.take().filter(|_| loss == Loss::Unanswered);
        if let (Some(lost), Reattach::Restored) = (lost, reattach) {
            remote.report(&missed);
            let gives_back = lost.gives_back;
            let flow = watch::watch(remote, Some(lost))?;
            if remote.unanswered.take() {
                remote.shown.term.unanswered();
                if gives_back {
                    remote.prefill.replace(Some(line.to_string()));
                }
            }
            return Ok(flow.departure());
        }
        println!(
            "{}",
            match (after, loss) {
                (AfterReconnect::Resend, _) => "reconnected",
                (AfterReconnect::NotResent, Loss::Unsent) => NOT_SENT,
                (AfterReconnect::NotResent, Loss::Unanswered) => watch::REPLY_LOST,
            }
        );
        remote.report(&missed);
        if after == AfterReconnect::NotResent {
            if loss == Loss::Unsent {
                remote.typing.give_back(line);
            }
            return Ok(None);
        }
        resent = true;
    }
}
