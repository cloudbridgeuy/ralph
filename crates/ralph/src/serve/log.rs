use crate::chat::assemble::inked;
use crate::cli::LogDetail;
use crate::highlight::ThemeConfig;
use crate::ui_theme::UiColors;
use chrono::Local;
use ralph_core::chat_process::SessionKey;
use ralph_core::code_frame::Columns;
use ralph_core::pane_style::Line;
use ralph_core::serve_log::{
    log_line, severity, startup, ClientNo, PromptDetail, Scope, ServeEvent, Severity, TurnEnd,
};
use std::io::{self, IsTerminal, Write};
use std::time::Instant;

#[derive(Clone, Copy)]
pub(crate) struct ServeLog {
    detail: LogDetail,
}
#[derive(Clone, Copy)]
pub(super) enum PromptKind {
    Typed,
    Other,
}
impl ServeLog {
    pub(crate) fn new(detail: LogDetail) -> Self {
        Self { detail }
    }
    fn visible(self, severity: Severity) -> bool {
        match self.detail {
            LogDetail::Quiet => matches!(severity, Severity::Warning | Severity::Failed),
            LogDetail::Events => !matches!(severity, Severity::Frame),
            LogDetail::Frames => true,
        }
    }
    pub(super) fn turn(
        self,
        client: u64,
        session: SessionKey,
        input: &str,
        kind: PromptKind,
    ) -> TurnLog {
        if self.visible(Severity::Info) {
            let detail = if matches!(kind, PromptKind::Typed) && io::stderr().is_terminal() {
                PromptDetail::Preview(input)
            } else {
                PromptDetail::Characters(input.chars().count())
            };
            self.emit(
                Scope::Client(ClientNo(client)),
                ServeEvent::TurnStarted(&session, detail),
            );
        }
        TurnLog {
            log: self,
            client,
            session,
            start: Instant::now(),
            completion: None,
        }
    }
    pub(super) fn startup(self) {
        if !self.visible(Severity::Info) {
            return;
        }
        let (width, colors) = surface();
        let _ = write_row(
            &mut io::stderr().lock(),
            &startup(
                ralph_server::chat::serve_proto::VERSION,
                std::process::id(),
                Columns(width.0.min(80)),
            ),
            colors.as_ref(),
        );
    }
    pub(super) fn emit(self, scope: Scope, event: ServeEvent<'_>) {
        if !self.visible(severity(&event)) {
            return;
        }
        let surface = surface();
        self.emit_to(&mut io::stderr().lock(), scope, event, surface);
    }
    fn emit_to(
        self,
        out: &mut impl Write,
        scope: Scope,
        event: ServeEvent<'_>,
        (width, colors): (Columns, Option<UiColors>),
    ) {
        if !self.visible(severity(&event)) {
            return;
        }
        let row = log_line(Local::now().time(), &scope, &event, width);
        let _ = write_row(out, &row, colors.as_ref());
    }
}
fn surface() -> (Columns, Option<UiColors>) {
    let terminal = io::stderr().is_terminal();
    let width = if terminal {
        termimad::crossterm::terminal::size().map_or(80, |(w, _)| w)
    } else {
        u16::MAX
    };
    let colors = (terminal && std::env::var_os("NO_COLOR").is_none())
        .then(|| *ThemeConfig::from_config_and_env().ui());
    (Columns(width), colors)
}
fn write_row(out: &mut impl Write, row: &Line, colors: Option<&UiColors>) -> io::Result<()> {
    out.write_all(format!("{}\n", inked(row, colors)).as_bytes())
}

pub(super) struct TurnLog {
    log: ServeLog,
    client: u64,
    session: SessionKey,
    start: Instant,
    completion: Option<ralph_server::chat::turn::TurnCompletion>,
}

impl TurnLog {
    pub(super) fn finish(mut self, completion: ralph_server::chat::turn::TurnCompletion) {
        self.completion = Some(completion);
    }
}
impl Drop for TurnLog {
    fn drop(&mut self) {
        use ralph_server::chat::turn::TurnCompletion;
        let outcome = match self.completion.take() {
            Some(TurnCompletion::Replied) => TurnEnd::Replied,
            Some(TurnCompletion::Denied) => TurnEnd::Denied,
            Some(TurnCompletion::NoReply) => TurnEnd::NoReply,
            Some(TurnCompletion::Cancelled) => TurnEnd::Cancelled,
            Some(TurnCompletion::Exit) => TurnEnd::Exit,
            Some(TurnCompletion::Failed) | None => TurnEnd::Failed,
        };
        self.log.emit(
            Scope::Client(ClientNo(self.client)),
            ServeEvent::TurnEnded(&self.session, outcome, self.start.elapsed()),
        );
    }
}

pub(super) fn observe_frame(
    identity: Option<(ServeLog, u64)>,
    frame: &Result<
        ralph_server::chat::serve_proto::Envelope<ralph_server::chat::serve_proto::ClientMsg>,
        ralph_core::serve_remote::FrameError,
    >,
) {
    use ralph_core::serve_log::FrameFailure;
    use ralph_core::serve_remote::FrameError;
    let Some((log, number)) = identity else {
        return;
    };
    let event = match frame {
        Ok(envelope) => ServeEvent::Request(request_name(&envelope.body)),
        Err(error) => ServeEvent::FrameError(match error {
            FrameError::TooLarge { .. } => FrameFailure::TooLarge,
            FrameError::Malformed(_) => FrameFailure::Malformed,
            FrameError::VersionMismatch { .. } => FrameFailure::VersionMismatch,
            FrameError::BadBody(_) => FrameFailure::BadBody,
        }),
    };
    log.emit(Scope::Client(ClientNo(number)), event);
}

pub(super) fn request_name(message: &ralph_server::chat::serve_proto::ClientMsg) -> &'static str {
    match message {
        ralph_server::chat::serve_proto::ClientMsg::Hello { .. } => "hello",
        ralph_server::chat::serve_proto::ClientMsg::Pair(..) => "pair",
        ralph_server::chat::serve_proto::ClientMsg::Claim { .. } => "claim",
        ralph_server::chat::serve_proto::ClientMsg::Pairs => "pairs",
        ralph_server::chat::serve_proto::ClientMsg::Follow => "follow",
        ralph_server::chat::serve_proto::ClientMsg::Rejoin(..) => "rejoin",
        ralph_server::chat::serve_proto::ClientMsg::Show { .. } => "show",
        ralph_server::chat::serve_proto::ClientMsg::Send { .. } => "send",
        ralph_server::chat::serve_proto::ClientMsg::Cancel { .. } => "cancel",
        ralph_server::chat::serve_proto::ClientMsg::Status { .. } => "status",
        ralph_server::chat::serve_proto::ClientMsg::Bar { .. } => "bar",
        ralph_server::chat::serve_proto::ClientMsg::Thread(..) => "thread",
        ralph_server::chat::serve_proto::ClientMsg::Answer { .. } => "answer",
        ralph_server::chat::serve_proto::ClientMsg::Shutdown => "shutdown",
        ralph_server::chat::serve_proto::ClientMsg::Reply { .. } => "reply",
        ralph_server::chat::serve_proto::ClientMsg::SendIt { .. } => "send_it",
        ralph_server::chat::serve_proto::ClientMsg::Stage { .. } => "stage",
        ralph_server::chat::serve_proto::ClientMsg::Steer { .. } => "steer",
        ralph_server::chat::serve_proto::ClientMsg::Command { .. } => "command",
        ralph_server::chat::serve_proto::ClientMsg::Inbox { .. } => "inbox",
        ralph_server::chat::serve_proto::ClientMsg::Hold { .. } => "hold",
        ralph_server::chat::serve_proto::ClientMsg::HoldResume { .. } => "hold_resume",
        ralph_server::chat::serve_proto::ClientMsg::HoldEnd => "hold_end",
        ralph_server::chat::serve_proto::ClientMsg::Store { .. } => "store",
        ralph_server::chat::serve_proto::ClientMsg::Standing => "standing",
        ralph_server::chat::serve_proto::ClientMsg::ThreadLive => "thread_live",
        ralph_server::chat::serve_proto::ClientMsg::Watch { .. } => "watch",
        ralph_server::chat::serve_proto::ClientMsg::Mute { .. } => "mute",
        ralph_server::chat::serve_proto::ClientMsg::Recap { .. } => "recap",
        ralph_server::chat::serve_proto::ClientMsg::Reprint { .. } => "reprint",
        ralph_server::chat::serve_proto::ClientMsg::History { .. } => "history",
        ralph_server::chat::serve_proto::ClientMsg::Threads => "threads",
        ralph_server::chat::serve_proto::ClientMsg::Diff { .. } => "diff",
        ralph_server::chat::serve_proto::ClientMsg::View { .. } => "view",
        ralph_server::chat::serve_proto::ClientMsg::ReadImage { .. } => "read_image",
        ralph_server::chat::serve_proto::ClientMsg::Attachment(..) => "attachment",
        ralph_server::chat::serve_proto::ClientMsg::Ping { .. } => "ping",
        ralph_server::chat::serve_proto::ClientMsg::Replay { .. } => "replay",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn serve_log_modes_and_color_parity() {
        for (mode, expected) in [
            (LogDetail::Quiet, [false, true, true, false]),
            (LogDetail::Events, [true, true, true, false]),
            (LogDetail::Frames, [true, true, true, true]),
        ] {
            let log = ServeLog::new(mode);
            assert_eq!(
                [
                    Severity::Info,
                    Severity::Warning,
                    Severity::Failed,
                    Severity::Frame
                ]
                .map(|severity| log.visible(severity)),
                expected
            );
        }
        let row = log_line(
            Local::now().time(),
            &Scope::Serve,
            &ServeEvent::Listening("/tmp/socket"),
            Columns(40),
        );
        let mut plain = Vec::new();
        let mut color = Vec::new();
        write_row(&mut plain, &row, None).unwrap();
        write_row(&mut color, &row, Some(&UiColors::default())).unwrap();
        assert_eq!(
            crate::frame::strip_ansi(&String::from_utf8(color).unwrap()).as_bytes(),
            plain
        );
    }
}
