use super::liveness::{send_ping, AskKeepalive};
use super::one_key;
use super::*;
use crate::chat::hold_progress::HoldPanel;
use crate::chat::prompt::hold_size;
use crate::chat::send_it::prefill_commands;
use ralph_core::chat_hold_progress::HoldProgress;
use reedline::Reedline;
use std::error::Error;
use std::time::Instant;

pub(super) fn converse(
    remote: &RemoteSession,
    line: String,
) -> Result<Option<Departure>, Box<dyn Error>> {
    if one_key::takes(remote, &line) {
        return Ok(None);
    }
    let mut next = Some(line);
    let mut queued = false;
    while let Some(line) = next {
        let thread = remote.attached.borrow().clone();
        remote.typing.queued.set(queued);
        remote.typing.stopped.set(false);
        if let Some(departure) = deliver(remote, &line)? {
            return Ok(Some(departure));
        }
        next = remote.next_queued(*remote.attached.borrow() != thread);
        queued = next.is_some();
        if !queued {
            next = remote.auto_hold.take();
            if let Some(line) = &next {
                println!("auto-hold: {line}");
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
        let keepalive = AskKeepalive::start(Arc::clone(&self.stream));
        let answer = self.asking(asked, sent, || Keyboard { editor: &[] }.answer(prompt));
        for msg in keepalive.finish() {
            if let Some(push) = read_push(&msg) {
                show(&self.alert, push);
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
        let mut progress = Progress::new(
            resumes || matches!(request, ClientMsg::Hold { progress: true, .. }),
            self.stdout_is_tty,
        );
        let mut holding = resumes || matches!(request, ClientMsg::Hold { .. });
        let mut last_ping = Instant::now();
        let mut sent = false;
        loop {
            let Some(msg) = self.read_frame_with_tick(
                Some((cancel, &mut sent)),
                signal::is_terminated,
                || {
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
                },
            )?
            else {
                return Ok(None);
            };
            if let ServerMsg::HoldProgress { workers } = msg {
                progress.update(workers);
                continue;
            }
            if resumes && matches!(msg, ServerMsg::Holding { .. }) {
                println!("reconnected");
                continue;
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
                    let ask = || self.answer_chat_ask(&content);
                    self.asking((request, cancel), &mut sent, ask);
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
                    let keepalive = AskKeepalive::start(Arc::clone(&self.stream));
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
                            show(&self.alert, push);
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

struct Progress {
    panel: Option<HoldPanel>,
}

impl Progress {
    fn new(enabled: bool, tty: bool) -> Self {
        Self {
            panel: enabled.then(|| HoldPanel::remote(local::colored(tty))),
        }
    }

    fn update(&mut self, workers: Vec<HoldProgress>) {
        if workers.is_empty() {
            self.clear();
        }
        if let Some(panel) = &mut self.panel {
            panel.set_facts(workers);
        }
        self.paint();
    }

    fn paint(&mut self) {
        if let Some(panel) = &mut self.panel {
            let size = hold_size();
            if panel.has_facts() && panel.stale(size) {
                panel.paint("", size, &mut io::stdout());
            }
        }
    }

    fn clear(&mut self) {
        if let Some(panel) = &mut self.panel {
            panel.clear(hold_size(), &mut io::stdout());
        }
    }

    fn finish(&mut self) {
        self.clear();
        self.panel = None;
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.clear();
    }
}
