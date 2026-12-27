use super::liveness::{send_ping, AskKeepalive};
use super::one_key;
use super::*;
use crate::chat::hold_progress::HoldPanel;
use crate::chat::prompt::hold_size;
use crate::chat::queue::Queued;
use crate::chat::send_it::prefill_commands;
use ralph_core::chat_help::Command;
use ralph_core::chat_hold::HoldFilter;
use ralph_core::chat_hold_progress::HoldProgress;
use ralph_core::chat_pair::QuestionKind;
use ralph_core::chat_pane::{Event, HoldWait};
use ralph_core::serve_hold_seat::HoldReport;
use reedline::Reedline;
use std::collections::VecDeque;
use std::error::Error;
use std::time::{Duration, Instant};

const HOLD_END_WAIT: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub(super) struct HoldGone(pub(super) HoldReport);

impl fmt::Display for HoldGone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("that hold is not here")
    }
}

impl Error for HoldGone {}

pub(super) fn converse(
    remote: &RemoteSession,
    line: String,
) -> Result<Option<Departure>, Box<dyn Error>> {
    if one_key::takes(remote, &line) {
        return Ok(None);
    }
    let mut next = Some(Queued::attached(line));
    let mut queued = false;
    while let Some(Queued { target, line }) = next {
        remote.typing.queued.set(queued);
        remote.typing.stopped.set(false);
        remote.typing.target.replace(target);
        if let Some(departure) = deliver(remote, &line)? {
            return Ok(Some(departure));
        }
        next = remote.next_queued();
        queued = next.is_some();
        if !queued {
            next = remote.auto_hold.take().map(Queued::attached);
            if let Some(held) = &next {
                remote
                    .printer
                    .line(&format_args!("auto-hold: {}", held.line));
            }
        }
    }
    Ok(None)
}

pub(super) fn fill_prompt(editor: &mut Reedline, line: Option<&str>) {
    if editor.current_buffer_contents().is_empty() {
        editor.run_edit_commands(&prefill_commands(line));
    }
}

impl RemoteSession {
    fn end_hold(&self, wait: Duration) {
        let deadline = Instant::now() + wait;
        if self.write(&ClientMsg::HoldEnd).is_err() {
            return;
        }
        while let Ok(Some(msg)) = self.read_frame_with(None, || Instant::now() >= deadline) {
            if matches!(
                on_frame(msg),
                Step::Screen(_)
                    | Step::Render(_)
                    | Step::Report(_)
                    | Step::Failed(_)
                    | Step::Finished
            ) {
                return;
            }
        }
    }

    pub(super) fn obey(&self, next: Step) {
        match next {
            Step::Prefill(line) => {
                *self.prefill.borrow_mut() = self.stash.displace(Some(line));
            }
            Step::Hold(line) => *self.auto_hold.borrow_mut() = Some(line),
            Step::Unanswered => self.unanswered.set(true),
            _ => {}
        }
    }

    pub(super) fn answer_question(
        &self,
        prompt: &str,
        asked: (&ClientMsg, &CancelToken),
        sent: &mut bool,
    ) -> Result<(), Box<dyn Error>> {
        let keepalive = AskKeepalive::start(Arc::clone(&self.stream), self.alert.clone());
        let answer = self.asking(asked, sent, || {
            self.ask_with(&mut Keyboard { editor: &[] }, QuestionKind::YesNo, prompt)
        });
        for msg in keepalive.finish() {
            if let Some(push) = read_push(&msg) {
                print_push(&self.alert, push);
            }
        }
        match answer.and_then(|line| question_reply(line, signal::is_terminated())) {
            Some(answer) => self.write(&ClientMsg::Reply { answer }),
            None => Ok(()),
        }
    }

    pub(super) fn exchange_frames(
        &self,
        id: u64,
        request: &ClientMsg,
        cancel: &CancelToken,
    ) -> Result<Option<Option<WireScreen>>, Box<dyn Error>> {
        lock(&self.stream).send(&encode_frame(id, request))?;
        let resumes = matches!(request, ClientMsg::HoldResume { .. });
        let mut progress = Progress::new(self, id, request, cancel);
        let mut holding = resumes || matches!(request, ClientMsg::Hold { .. });
        let mut last_ping = Instant::now();
        let mut sent = false;
        let mut kept = VecDeque::new();
        loop {
            let replayed = kept.pop_front();
            if let Some(msg @ ServerMsg::Push { .. }) = &replayed {
                if let Some(push) = read_push(msg) {
                    print_push(&self.alert, push);
                }
                continue;
            }
            let read = || {
                self.read_frame_with_tick(Some((cancel, &mut sent)), signal::is_terminated, || {
                    if holding {
                        let mut wire = lock(&self.stream);
                        if wire.liveness.ping_due(last_ping.elapsed()) {
                            last_ping = Instant::now();
                            let _ = send_ping(&mut wire);
                        }
                    }
                    if cancel.is_cancelled() {
                        progress.finish();
                    } else {
                        progress.paint();
                    }
                })
            };
            let Some(msg) = replayed.map_or_else(read, |msg| Ok(Some(msg)))? else {
                progress.finish_pane();
                if holding {
                    self.end_hold(HOLD_END_WAIT);
                }
                return Ok(None);
            };
            if cancel.is_cancelled() || matches!(msg, ServerMsg::Report { .. }) {
                progress.finish_pane();
            }
            if let ServerMsg::HoldProgress { workers } = msg {
                progress.update(workers);
                continue;
            }
            if resumes && matches!(msg, ServerMsg::Holding { .. }) {
                self.printer.line(&"reconnected");
                continue;
            }
            if let ServerMsg::HoldGone { report } = msg {
                return Err(HoldGone(report).into());
            }
            match on_frame(msg) {
                Step::Render(event) => {
                    holding = false;
                    progress.finish();
                    self.sink.emit(remote_event(event, self.stdout_is_tty));
                }
                Step::Finished => {
                    self.turns.set(self.turns.get() + 1);
                    return Ok(Some(None));
                }
                Step::Screen(screen) => return Ok(Some(Some(screen))),
                step @ (Step::Prefill(_) | Step::Hold(_) | Step::Unanswered) => self.obey(step),
                Step::Failed(message) => return Err(Refused(message).into()),
                Step::Push(push) => {
                    progress.clear();
                    show(&self.alert, push);
                    progress.paint();
                }
                Step::Report(report) => {
                    holding = false;
                    progress.finish();
                    inbox::show(self, &report);
                }
                Step::ChatAsk(content) => {
                    progress.finish();
                    let keepalive =
                        AskKeepalive::start(Arc::clone(&self.stream), self.alert.clone());
                    let ask = || self.answer_chat_ask(&content);
                    self.asking((request, cancel), &mut sent, ask);
                    kept.extend(keepalive.finish());
                }
                Step::Question(prompt) => {
                    progress.finish();
                    self.answer_question(&prompt, (request, cancel), &mut sent)?;
                }
                Step::Edit { name, content } => {
                    progress.finish();
                    let suffix = Path::new(&name)
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .map_or_else(|| ".toml".to_string(), |ext| format!(".{ext}"));
                    let keepalive =
                        AskKeepalive::start(Arc::clone(&self.stream), self.alert.clone());
                    let ask = || match edit_temp_file(&self.editor, &suffix, &content) {
                        Ok(edited) if edited == content => EditOutcome::Unchanged,
                        Ok(edited) => EditOutcome::Saved { content: edited },
                        Err(error) => EditOutcome::Failed {
                            reason: error.to_string(),
                        },
                    };
                    let edited = self.asking((request, cancel), &mut sent, ask);
                    for msg in keepalive.finish() {
                        if let Some(push) = read_push(&msg) {
                            print_push(&self.alert, push);
                        }
                    }
                    if let Some(edited) = edited.filter(|_| !signal::is_terminated()) {
                        self.write(&ClientMsg::Reply {
                            answer: AskReply::Edited(edited),
                        })?;
                    }
                }
                Step::Ignored => {}
            }
        }
    }
}

enum Target<'a> {
    Inline(HoldPanel),
    Pane(Option<&'a Sender<Inbound>>, &'a Mutex<Wire>),
}

struct Progress<'a>(Option<Target<'a>>);

impl<'a> Progress<'a> {
    fn new(remote: &'a RemoteSession, id: u64, request: &ClientMsg, cancel: &CancelToken) -> Self {
        if !matches!(
            request,
            ClientMsg::Hold { progress: true, .. } | ClientMsg::HoldResume { .. }
        ) {
            return Self(None);
        }
        match &remote.typing.link {
            Some(link) => {
                let wait = match request {
                    ClientMsg::Hold { line, .. } => {
                        let wait = Command::Hold
                            .args(line.trim())
                            .and_then(HoldFilter::parse)
                            .map(|filter| HoldWait::Report {
                                filter,
                                since: Instant::now(),
                            });
                        link.hold.replace(wait.clone().map(|wait| (id, wait)));
                        wait
                    }
                    ClientMsg::HoldResume { .. } => link
                        .hold
                        .borrow()
                        .as_ref()
                        .filter(|(request_id, _)| *request_id == id)
                        .map(|(_, wait)| wait.clone()),
                    _ => None,
                };
                Self::pane(&link.to, &remote.stream, cancel, wait)
            }
            None => Self(Some(Target::Inline(HoldPanel::remote(local::colored(
                remote.stdout_is_tty,
            ))))),
        }
    }

    fn pane(
        to: &'a Sender<Inbound>,
        wire: &'a Mutex<Wire>,
        cancel: &CancelToken,
        wait: Option<HoldWait>,
    ) -> Self {
        lock(wire).hold_input = HoldInput::PaneExchange;
        let to = wait.and_then(|wait| {
            to.send(Inbound::HoldStarted(cancel.clone(), wait))
                .ok()
                .map(|()| to)
        });
        Self(Some(Target::Pane(to, wire)))
    }

    fn update(&mut self, workers: Vec<HoldProgress>) {
        if let Some(Target::Pane(Some(to), _)) = &self.0 {
            let _ = to.send(Inbound::Event(Event::HeldWorkers(workers)));
            return;
        }
        if workers.is_empty() {
            self.clear();
        }
        if let Some(Target::Inline(panel)) = &mut self.0 {
            panel.set_facts(workers);
        }
        self.paint();
    }

    fn paint(&mut self) {
        if let Some(Target::Inline(panel)) = &mut self.0 {
            let size = hold_size();
            if panel.has_facts() && panel.stale(size) {
                panel.paint("", size, &mut io::stdout());
            }
        }
    }

    fn clear(&mut self) {
        if let Some(Target::Inline(panel)) = &mut self.0 {
            panel.clear(hold_size(), &mut io::stdout());
        }
    }

    fn finish_pane(&mut self) {
        if matches!(self.0, Some(Target::Pane(_, _))) {
            self.finish();
        }
    }

    fn finish(&mut self) {
        self.clear();
        if let Some(Target::Pane(to, wire)) = self.0.take() {
            lock(wire).hold_input = HoldInput::PaneIdle;
            if let Some(to) = to {
                let _ = to.send(Inbound::Event(Event::HoldEnded));
            }
        }
    }
}

impl Drop for Progress<'_> {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::pair_session;
    use super::*;
    use crate::chat::pane::Panel;
    use ralph_core::serve_hold_seat::{HoldId, ResumeNumber};
    use ralph_server::chat::serve_proto::decode_frame;
    use std::io::Read;
    use std::num::NonZeroU64;

    fn report_wait() -> HoldWait {
        HoldWait::Report {
            filter: HoldFilter::Source("W1".into()),
            since: Instant::now(),
        }
    }

    fn started(from: &Receiver<Inbound>) -> (CancelToken, HoldWait) {
        let Ok(Inbound::HoldStarted(cancel, wait @ HoldWait::Report { .. })) = from.try_recv()
        else {
            panic!("expected report hold start");
        };
        (cancel, wait)
    }

    #[test]
    fn pane_progress_sends_empty_replacements_and_ends_once() {
        let (session, _server) = pair_session(Duration::from_millis(10));
        let (to, from) = std::sync::mpsc::channel();
        let cancel = CancelToken::default();
        let wait = report_wait();
        let mut progress = Progress::pane(&to, &session.stream, &cancel, Some(wait.clone()));
        assert!(matches!(
            lock(&session.stream).hold_input,
            HoldInput::PaneExchange
        ));
        progress.update(Vec::new());
        progress.finish();
        assert!(matches!(
            lock(&session.stream).hold_input,
            HoldInput::PaneIdle
        ));
        progress.update(Vec::new());
        drop(progress);
        drop(to);
        let (received, started) = started(&from);
        assert_eq!(started, wait);
        received.cancel();
        assert!(cancel.is_cancelled());
        assert!(
            matches!(from.try_recv(), Ok(Inbound::Event(Event::HeldWorkers(workers))) if workers.is_empty())
        );
        assert!(matches!(
            from.try_recv(),
            Ok(Inbound::Event(Event::HoldEnded))
        ));
        assert!(from.try_recv().is_err());
    }

    #[test]
    fn pane_progress_ends_on_drop_and_tolerates_receiver_loss() {
        let (session, _server) = pair_session(Duration::from_millis(10));
        let (to, from) = std::sync::mpsc::channel();
        let cancel = CancelToken::default();
        let wait = report_wait();
        drop(Progress::pane(
            &to,
            &session.stream,
            &cancel,
            Some(wait.clone()),
        ));
        assert!(matches!(
            lock(&session.stream).hold_input,
            HoldInput::PaneIdle
        ));
        drop(to);
        let (received, started) = started(&from);
        assert_eq!(started, wait);
        received.cancel();
        assert!(cancel.is_cancelled());
        assert!(matches!(
            from.try_recv(),
            Ok(Inbound::Event(Event::HoldEnded))
        ));
        drop(from);
        let (to, from) = std::sync::mpsc::channel();
        drop(from);
        let mut progress = Progress::pane(&to, &session.stream, &cancel, Some(wait));
        progress.update(Vec::new());
        progress.finish();
    }

    #[test]
    fn pane_resume_keeps_target_and_clock_for_the_original_request() {
        let (mut session, _server) = pair_session(Duration::from_millis(10));
        let (to, from) = std::sync::mpsc::channel();
        let (_out, panel_from) = std::sync::mpsc::channel();
        session.typing.link = Some(Panel::for_test(to, panel_from));
        let id = 7;
        let hold = ClientMsg::Hold {
            thread: None,
            line: "/hold W1".into(),
            progress: true,
        };
        let resume = ClientMsg::HoldResume {
            thread: None,
            hold_id: HoldId(NonZeroU64::MIN),
            number: ResumeNumber(1),
        };
        let cancel = CancelToken::default();
        drop(Progress::new(&session, id, &hold, &cancel));
        let (_, wait) = started(&from);
        assert!(
            matches!(&wait, HoldWait::Report { filter: HoldFilter::Source(source), .. } if source == "W1")
        );
        assert!(matches!(
            from.try_recv(),
            Ok(Inbound::Event(Event::HoldEnded))
        ));

        let mut other = Progress::new(&session, id + 1, &resume, &cancel);
        assert!(matches!(
            lock(&session.stream).hold_input,
            HoldInput::PaneExchange
        ));
        other.update(Vec::new());
        drop(other);
        assert!(matches!(
            lock(&session.stream).hold_input,
            HoldInput::PaneIdle
        ));
        assert!(from.try_recv().is_err());

        drop(Progress::new(&session, id, &resume, &cancel));
        let (received, resumed) = started(&from);
        assert_eq!(resumed, wait);
        received.cancel();
        assert!(cancel.is_cancelled());
        assert!(matches!(
            from.try_recv(),
            Ok(Inbound::Event(Event::HoldEnded))
        ));
        assert!(from.try_recv().is_err());
    }

    fn end_after(replies: &[ServerMsg], wait: Duration) -> (Vec<ClientMsg>, Duration) {
        let (session, mut server) = pair_session(Duration::from_millis(10));
        for msg in replies {
            server.write_all(encode_frame(1, msg).as_bytes()).unwrap();
        }
        let began = Instant::now();
        session.end_hold(wait);
        let took = began.elapsed();
        drop(session);
        let mut sent = String::new();
        server.read_to_string(&mut sent).unwrap();
        let sent = sent.lines();
        let sent = sent.map(|line| decode_frame::<ClientMsg>(line).unwrap().body);
        (sent.collect(), took)
    }

    #[test]
    fn a_closing_client_ends_its_hold_and_waits_for_the_answer() {
        let progress = ServerMsg::HoldProgress {
            workers: Vec::new(),
        };
        for answer in [
            ServerMsg::Turn {
                event: TurnEvent::Idle,
            },
            ServerMsg::Error {
                message: "gone".into(),
            },
        ] {
            let (sent, took) = end_after(&[progress.clone(), answer], Duration::from_secs(60));
            assert_eq!(sent, [ClientMsg::HoldEnd]);
            assert!(took < Duration::from_secs(30));
        }
    }

    #[test]
    fn a_closing_client_does_not_wait_for_a_silent_server() {
        let wait = Duration::from_millis(50);
        let (sent, took) = end_after(&[], wait);
        assert_eq!(sent, [ClientMsg::HoldEnd]);
        assert!(took >= wait);
    }
}
