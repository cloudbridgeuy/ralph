use chrono::DateTime;
use ralph_core::chat_answer::CHAT_TARGET;
use ralph_core::chat_send_it::blocked_alert;
use ralph_core::chat_thread::{ThreadId, ThreadLabel};
use ralph_core::inbox_alert::{inbox_alert, Alert, AlertConfig};
use ralph_core::program_status::State;
use ralph_core::sanitize::strip_controls;
use ralph_core::stream::blocks::{truncate_string, OutputBlock};
use ralph_core::turn_event::TurnEvent;
use ralph_core::worker::{blocked_notice, Attention, BlockedContent, Report, ReportKind, Sender};
use ralph_server::chat::serve_proto::{AskKind, ServerMsg, WireReport, WireScreen};

#[derive(Debug, PartialEq)]
pub(super) enum Step {
    Render(TurnEvent),
    Finished,
    Screen(WireScreen),
    Prefill(String),
    Hold(String),
    Unanswered,
    Failed(String),
    Push(Push),
    Report(Report),
    ChatAsk(BlockedContent),
    Question(String),
    Edit { name: String, content: String },
    Ignored,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Origin {
    #[default]
    Other,
    Inbox,
}

#[derive(Debug, PartialEq)]
pub(super) enum Need {
    Report(Report),
    Stopped(String),
}

impl Need {
    pub(super) fn alert(&self, config: &AlertConfig) -> Option<Alert> {
        match self {
            Self::Report(report) => inbox_alert(&[report], State::Idle, config, &ThreadLabel::of),
            Self::Stopped(notice) => blocked_alert(notice, config),
        }
    }
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Push {
    pub(super) line: String,
    pub(super) needs_user: Option<Need>,
    pub(super) origin: Origin,
}

pub(super) fn on_frame(msg: ServerMsg) -> Step {
    match msg {
        ServerMsg::Turn { event } => Step::Render(event),
        ServerMsg::TurnDone => Step::Finished,
        ServerMsg::Error { message } => Step::Failed(message),
        ServerMsg::Ask {
            ask: AskKind::Line { prompt },
        } => Step::Question(prompt),
        ServerMsg::Ask {
            ask: AskKind::Edit { name, content },
        } => Step::Edit { name, content },
        ServerMsg::Screen(screen) => Step::Screen(screen),
        ServerMsg::Prefill { line } => Step::Prefill(line),
        ServerMsg::Hold { line } => Step::Hold(line),
        ServerMsg::Unanswered => Step::Unanswered,
        ServerMsg::ChatAsk { content, .. } => Step::ChatAsk(content),
        ServerMsg::Report { report } => match local_report(&report) {
            Some(report) => Step::Report(report),
            None => Step::Push(Push {
                line: strip_controls(&format!("{}: {}", report.worker, report.text)).to_string(),
                ..Push::default()
            }),
        },
        _ => read_push(&msg).map_or(Step::Ignored, Step::Push),
    }
}

pub(super) fn remote_blocks(blocks: Vec<OutputBlock>, stdout_is_tty: bool) -> Vec<OutputBlock> {
    blocks
        .into_iter()
        .filter(|block| {
            stdout_is_tty
                || !matches!(
                    block,
                    OutputBlock::ToolInvocation(_) | OutputBlock::ToolResult(_)
                )
        })
        .collect()
}

pub(super) fn remote_event(event: TurnEvent, stdout_is_tty: bool) -> TurnEvent {
    match event {
        TurnEvent::Blocks(blocks) => TurnEvent::Blocks(remote_blocks(blocks, stdout_is_tty)),
        other => other,
    }
}

pub(super) fn local_report(wire: &WireReport) -> Option<Report> {
    Some(Report {
        from: Sender::parse(&wire.worker).ok()?,
        at: DateTime::parse_from_rfc3339(&wire.at).ok()?.to_utc(),
        status: ReportKind::parse(&wire.status)?,
        text: strip_controls(&wire.text).to_string(),
    })
}

pub(super) fn needing_user(wire: &WireReport) -> Option<Report> {
    local_report(wire).filter(|report| {
        report.status == ReportKind::Check || report.status.attention() == Attention::NeedsUser
    })
}

pub(super) fn format_blocked(
    thread: &Option<ThreadId>,
    label: &Option<ThreadLabel>,
    worker: &str,
    content: Option<&BlockedContent>,
) -> Push {
    Push {
        line: blocked_notice(
            label
                .as_ref()
                .map(ThreadLabel::as_str)
                .or(thread.as_ref().map(ThreadId::as_str)),
            worker,
            content,
        ),
        ..Push::default()
    }
}

pub(super) fn format_inbox(thread: &Option<ThreadId>, report: &WireReport, unread: usize) -> Push {
    let label = thread.as_ref().map_or("main", ThreadId::as_str);
    let line = format!(
        "{label}/{} {} ({unread} unread): {}",
        report.worker, report.status, report.text
    );
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    Push {
        line: truncate_string(&strip_controls(&line), 240),
        needs_user: needing_user(report).map(Need::Report),
        origin: Origin::Inbox,
    }
}

pub(super) fn read_push(msg: &ServerMsg) -> Option<Push> {
    use ralph_server::chat::serve_proto::PushEvent;
    let alert = |thread: Option<&str>, notice: &str| {
        let line = strip_controls(&match thread {
            Some(thread) => format!("{thread}: {notice}"),
            None => notice.to_string(),
        })
        .to_string();
        Push {
            needs_user: Some(Need::Stopped(line.clone())),
            line,
            ..Push::default()
        }
    };
    match msg {
        ServerMsg::Push { event, .. } => Some(match event {
            PushEvent::Blocked {
                thread,
                label,
                worker,
                content,
            } => format_blocked(thread, label, worker.as_str(), content.as_ref()),
            PushEvent::Alert { thread, notice } => {
                alert(thread.as_ref().map(ThreadLabel::as_str), notice)
            }
            PushEvent::Inbox {
                thread,
                report,
                unread,
            } => format_inbox(thread, report, *unread),
        }),
        ServerMsg::ChatAsk {
            thread,
            label,
            content,
        } => Some(format_blocked(thread, label, CHAT_TARGET, Some(content))),
        ServerMsg::Notice { text } => Some(Push {
            line: strip_controls(text).to_string(),
            ..Push::default()
        }),
        _ => None,
    }
}

pub(super) fn read_caught_up(item: &ralph_server::chat::serve_proto::CaughtUp) -> Push {
    use ralph_server::chat::serve_proto::CaughtUp;
    match item {
        CaughtUp::Blocked {
            thread,
            label,
            worker,
            content,
        } => format_blocked(thread, label, worker.as_str(), content.as_ref()),
        CaughtUp::ChatAsk {
            thread,
            label,
            content,
        } => format_blocked(thread, label, CHAT_TARGET, Some(content)),
    }
}
