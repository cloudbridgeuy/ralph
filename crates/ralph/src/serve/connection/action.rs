use crate::serve::answer::Answer;
use ralph_core::chat_answer::AnswerTarget;
use ralph_core::chat_pair::{PairId, PairSeat};
use ralph_core::chat_send_it::SendItCommand;
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread::{AutoMode, ThreadRef};
use ralph_core::chat_thread_cmd::ThreadOp;
use ralph_core::chat_view::ViewPath;
use ralph_core::diff_command::DiffTarget;
use ralph_core::serve_close::{CloseId, Consent};
use ralph_core::serve_hold_seat::{HoldId, ResumeNumber};
use ralph_core::serve_remote::RemotePath;
use ralph_core::worker::WorkerId;
use ralph_server::chat::serve_proto::{
    AttachmentMsg, ClientMsg, EventSeq, FollowMark, HistoryOp, MuteOp, PingToken, SendTarget,
    ServeId, Shows, StageForm, SteerTo, ThreadRequest, WatchMode, WireScreen,
};
use std::num::NonZeroUsize;

#[derive(Debug, PartialEq, Eq)]
pub(in crate::serve) enum InboxMode {
    Read,
    Hold,
    Progress,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::serve) enum Action {
    Hello(u32),
    Send {
        target: SendTarget,
        text: String,
    },
    Inbox {
        thread: Option<ThreadRef>,
        line: String,
        mode: InboxMode,
    },
    HoldResume {
        thread: Option<ThreadRef>,
        hold_id: HoldId,
        number: ResumeNumber,
    },
    Cancel(Option<ThreadRef>),
    Status(Option<ThreadRef>),
    Bar(Option<ThreadRef>),
    Pair(PairSeat),
    Claim(PairSeat, u64),
    Pairs,
    Follow,
    Rejoin(FollowMark),
    Show(PairId, WireScreen, Shows),
    Store(Option<ThreadRef>),
    Standing,
    ThreadLive,
    Stage {
        thread: Option<ThreadRef>,
        form: StageForm,
    },
    SendIt {
        thread: Option<ThreadRef>,
        command: SendItCommand,
        width: usize,
    },
    Command {
        thread: Option<ThreadRef>,
        line: String,
        width: u16,
        links: ralph_core::program_status::MarkdownLinks,
    },
    Thread(ThreadOp, Consent),
    Close {
        name: ThreadRef,
        auto: Option<AutoMode>,
    },
    Settle {
        name: ThreadRef,
        id: CloseId,
        consent: Consent,
    },
    Answer(Answer),
    Attach(SwitchRequest),
    Steer(PairId, SteerTo),
    Watch {
        thread: Option<ThreadRef>,
        mode: WatchMode,
    },
    Mute(MuteOp),
    Recap(Option<ThreadRef>),
    Reprint {
        thread: Option<ThreadRef>,
        nth: NonZeroUsize,
    },
    History {
        thread: Option<ThreadRef>,
        op: HistoryOp,
    },
    Threads,
    Diff {
        thread: Option<ThreadRef>,
        target: DiffTarget,
    },
    Tour {
        thread: Option<ThreadRef>,
        worker: WorkerId,
    },
    View {
        thread: Option<ThreadRef>,
        path: ViewPath,
    },
    ReadImage {
        thread: Option<ThreadRef>,
        path: RemotePath,
    },
    Attachment(AttachmentMsg),
    Ping(PingToken),
    Replay {
        serve_id: ServeId,
        after: EventSeq,
    },
    Shutdown,
    Ignore,
    Refuse(String),
}

pub(super) fn closes_on_error(action: &Action) -> bool {
    !matches!(
        action,
        Action::Send { .. }
            | Action::Inbox { .. }
            | Action::HoldResume { .. }
            | Action::Cancel(_)
            | Action::Status(_)
            | Action::Bar(_)
            | Action::Pair(_)
            | Action::Claim(..)
            | Action::Pairs
            | Action::Follow
            | Action::Rejoin(_)
            | Action::Show(..)
            | Action::Store(_)
            | Action::Standing
            | Action::ThreadLive
            | Action::Stage { .. }
            | Action::SendIt { .. }
            | Action::Command { .. }
            | Action::Thread(..)
            | Action::Close { .. }
            | Action::Settle { .. }
            | Action::Answer(_)
            | Action::Attach(_)
            | Action::Steer(..)
            | Action::Watch { .. }
            | Action::Mute(_)
            | Action::Recap(_)
            | Action::Reprint { .. }
            | Action::History { .. }
            | Action::Threads
            | Action::Diff { .. }
            | Action::Tour { .. }
            | Action::View { .. }
            | Action::ReadImage { .. }
            | Action::Attachment(_)
            | Action::Ping(_)
            | Action::Replay { .. }
    )
}

pub(super) fn classify(greeted: bool, frame: Result<ClientMsg, String>) -> Action {
    match frame {
        Err(message) => Action::Refuse(message),
        Ok(ClientMsg::Hello { proto }) => Action::Hello(proto),
        Ok(_) if !greeted => Action::Refuse("unexpected message before hello".to_string()),
        Ok(ClientMsg::Send { target, text }) => Action::Send { target, text },
        Ok(ClientMsg::Cancel { thread }) => Action::Cancel(thread),
        Ok(ClientMsg::Status { thread }) => Action::Status(thread),
        Ok(ClientMsg::Bar { thread }) => Action::Bar(thread),
        Ok(ClientMsg::Pair(seat)) => Action::Pair(seat),
        Ok(ClientMsg::Claim { seat, pane }) => Action::Claim(seat, pane),
        Ok(ClientMsg::Pairs) => Action::Pairs,
        Ok(ClientMsg::Follow) => Action::Follow,
        Ok(ClientMsg::Rejoin(mark)) => Action::Rejoin(mark),
        Ok(ClientMsg::Show {
            pair,
            screen,
            shows,
        }) => Action::Show(pair, screen, shows),
        Ok(ClientMsg::Store { thread }) => Action::Store(thread),
        Ok(ClientMsg::Standing) => Action::Standing,
        Ok(ClientMsg::ThreadLive) => Action::ThreadLive,
        Ok(ClientMsg::Stage { thread, form }) => Action::Stage { thread, form },
        Ok(ClientMsg::Steer { pair, to }) => Action::Steer(pair, to),
        Ok(ClientMsg::SendIt {
            thread,
            command,
            width,
        }) => Action::SendIt {
            thread,
            command,
            width,
        },
        Ok(ClientMsg::Command {
            thread,
            line,
            width,
            links,
        }) => Action::Command {
            thread,
            line,
            width,
            links,
        },
        Ok(ClientMsg::Thread(cmd)) => match cmd.into_request() {
            ThreadRequest::Op(op, consent) => Action::Thread(op, consent),
            ThreadRequest::Attach(req) => Action::Attach(req),
            ThreadRequest::Close(name, auto) => Action::Close { name, auto },
            ThreadRequest::Settle(name, id, consent) => Action::Settle { name, id, consent },
        },
        Ok(ClientMsg::Answer {
            thread,
            worker,
            request,
            option,
        }) => match AnswerTarget::parse(&worker) {
            Ok(target) => Action::Answer(Answer {
                thread,
                target,
                request,
                option,
            }),
            Err(e) => Action::Refuse(e.to_string()),
        },
        Ok(ClientMsg::Inbox { thread, line }) => Action::Inbox {
            thread,
            line,
            mode: InboxMode::Read,
        },
        Ok(ClientMsg::Hold {
            thread,
            line,
            progress,
        }) => Action::Inbox {
            thread,
            line,
            mode: if progress {
                InboxMode::Progress
            } else {
                InboxMode::Hold
            },
        },
        Ok(ClientMsg::HoldResume {
            thread,
            hold_id,
            number,
        }) => Action::HoldResume {
            thread,
            hold_id,
            number,
        },
        Ok(ClientMsg::Watch { thread, mode }) => Action::Watch { thread, mode },
        Ok(ClientMsg::Mute { op }) => Action::Mute(op),
        Ok(ClientMsg::Recap { thread }) => Action::Recap(thread),
        Ok(ClientMsg::Reprint { thread, nth }) => Action::Reprint { thread, nth },
        Ok(ClientMsg::History { thread, op }) => Action::History { thread, op },
        Ok(ClientMsg::Threads) => Action::Threads,
        Ok(ClientMsg::Diff { thread, target }) => Action::Diff { thread, target },
        Ok(ClientMsg::Tour { thread, worker }) => Action::Tour { thread, worker },
        Ok(ClientMsg::View { thread, path }) => Action::View { thread, path },
        Ok(ClientMsg::ReadImage { thread, path }) => Action::ReadImage { thread, path },
        Ok(ClientMsg::Attachment(msg)) => Action::Attachment(msg),
        Ok(ClientMsg::Ping { token }) => Action::Ping(token),
        Ok(ClientMsg::Replay { serve_id, after }) => Action::Replay { serve_id, after },
        Ok(ClientMsg::Shutdown) => Action::Shutdown,
        Ok(ClientMsg::Reply { .. } | ClientMsg::HoldEnd) => Action::Ignore,
    }
}
