use super::clients::Clients;
use super::connection::permit_open;
use super::held::chat_frame;
use super::hold::HoldJob;
use super::send_it::RunControl;
use super::sink::{logged_inbox_sink, session_events, SocketSink};
use super::{drive, step, Host, ServeLog};
use crate::chat::assemble::{assemble, load_settings, AssembleOptions, Assembled, TurnOutput};
use crate::chat::client_monitor::watch_headless_with_notice;
use crate::chat::session::{load_custom_prompt, PromptOutput};
use crate::chat::statusbar::model_alias;
use crate::chat::thread::open::prepare_open;
use crate::chat::thread::{label_in, thread_dir};
use crate::chat::thread_cmd::append_row;
use ralph_core::cancel::CancelToken;
use ralph_core::chat::ReplyDisplay;
use ralph_core::chat_capabilities::ChatCapabilities;
use ralph_core::chat_local::CommandRecord;
use ralph_core::chat_memory::Trigger;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_send_it::{SendItCommand, SendItRunId};
use ralph_core::chat_status::{EmptySubmit, Route};
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread::{config_root, ThreadId, ThreadLabel};
use ralph_core::chat_thread_cmd::{check_open_model, OpenOpts, ThreadOp};
use ralph_core::program_status::Phase;
use ralph_core::schedule::proposed;
use ralph_core::serve_hold_seat::HoldSeat;
use ralph_core::serve_log::{changes, observe, turn_scope, ClientNo, Sample, Scope, ServeEvent};
use ralph_core::serve_supervisor::{CloseMark, Effect, Input};
use ralph_core::worker::{Grants, PermissionMode};
use ralph_server::chat::ask::Ask;
use ralph_server::chat::claim::ChatClaim;
use ralph_server::chat::fork::open_fork;
use ralph_server::chat::fork::read_meta;
use ralph_server::chat::host::{spawn_session_host, HostGuard};
use ralph_server::chat::memory::Store;
use ralph_server::chat::name;
use ralph_server::chat::port::{SessionPort, TurnCall};
use ralph_server::chat::schedule::approve_proposed as approve;
use ralph_server::chat::send_it::Screen;
use ralph_server::chat::serve_proto::{status_frame, BarLabel, ServerMsg, StageForm};
use ralph_server::chat::session::{At, Emit, Proposal, Reply, Session};
use ralph_server::chat::socket::serve::SocketGuard;
use ralph_server::chat::stage::reply;
use ralph_server::chat::turn::TurnOutcome;
use ralph_server::config::effective_grants;
use ralph_server::subprocess::{AskPush, OutputGate};
use ralph_server::watches::{locked, CloseGuard};
use ralph_server::workers::headless::HeadlessShutdown;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(super) struct Turning<'a>(&'a AtomicBool);

impl<'a> Turning<'a> {
    pub(super) fn start(idle: &'a AtomicBool) -> Self {
        idle.store(false, Ordering::SeqCst);
        Self(idle)
    }
}

impl Drop for Turning<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

pub(super) struct OpenSession {
    clients: Arc<Clients>,
    log: ServeLog,
    key: SessionKey,
    sample: Mutex<Option<Sample>>,
    maintenance: Mutex<Option<HostGuard>>,
    idle: Arc<AtomicBool>,
    pub(super) session: Session,
    pub(super) store: PathBuf,
    pub(super) cwd: PathBuf,
    pub(super) global_config: PathBuf,
    pub(super) empty: EmptySubmit,
    pub(super) auto_hold: bool,
    pub(super) sink: Arc<SocketSink>,
    pub(super) gate: Arc<OutputGate>,
    cancel: Mutex<CancelToken>,
    run: Mutex<Option<RunControl>>,
    pub(super) seat: Mutex<HoldSeat<HoldJob>>,
    emit: Emit,
    watch_timeout: Duration,
    label: BarLabel,
    claim: Mutex<Option<ChatClaim>>,
    _guard: SocketGuard,
    _close: CloseGuard,
    headless: HeadlessShutdown,
}

pub(super) fn typed_call(line: &String) -> TurnCall<'_> {
    TurnCall {
        trigger: Trigger::User,
        logged: std::slice::from_ref(line),
        sent: line,
    }
}

impl OpenSession {
    fn sample(&self, now: Duration) {
        let status = self.session.status();
        let mut sample = self
            .sample
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Ok(next) = observe(sample.as_ref(), now, &status) else {
            return;
        };
        let previous = sample.replace(next.clone());
        drop(sample);
        if let Some(previous) = previous {
            let events = changes(&previous, &next, now);
            for event in events {
                self.log.emit(Scope::Session(self.key.clone()), event);
            }
        }
    }

    pub(super) fn warn(&self, message: &str) {
        self.log.emit(
            Scope::Session(self.key.clone()),
            ServeEvent::Warned(message),
        );
    }

    pub(super) fn turn(
        &self,
        text: &str,
        trace: (Option<u64>, super::log::PromptKind),
    ) -> Result<TurnOutcome, Box<dyn Error>> {
        let line = text.to_owned();
        self.turn_call(&typed_call(&line), None, &renew(&self.cancel), trace)
    }

    pub(super) fn turn_call(
        &self,
        call: &TurnCall,
        run: Option<&SendItRunId>,
        cancel: &CancelToken,
        trace: (Option<u64>, super::log::PromptKind),
    ) -> Result<TurnOutcome, Box<dyn Error>> {
        let maintenance = self
            .maintenance
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if maintenance.is_none() {
            return Err("session is closed".into());
        }
        let _turning = Turning::start(&self.idle);
        let mut ran = None;
        self.session.around(&mut || {
            let (client, kind) = trace;
            let guard = client.map(|client| {
                let scope = turn_scope(&self.key, ClientNo(client), self.clients.prompts().len());
                self.log.turn(scope, self.key.clone(), call.sent, kind)
            });
            let result = self.session.turn_completion(call, run, cancel);
            if let (Some(guard), Ok(completion)) = (guard, &result) {
                guard.finish(*completion);
            }
            ran = Some(result.map(TurnOutcome::from));
        });
        ran.ok_or("snapshots did not run the turn")?
    }

    pub(super) fn begin_run(&self) -> RunControl {
        let control = RunControl::default();
        *self.current_cancel() = control.cancel.clone();
        *self.running() = Some(control.clone());
        control
    }

    pub(super) fn end_run(&self) {
        *self.running() = None;
    }

    pub(super) fn set_idle(&self, idle: bool) {
        self.idle.store(idle, Ordering::SeqCst);
    }

    fn running(&self) -> std::sync::MutexGuard<'_, Option<RunControl>> {
        self.run
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn holding(self, claim: ChatClaim) -> Self {
        *self
            .claim
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(claim);
        self
    }

    fn current_cancel(&self) -> std::sync::MutexGuard<'_, CancelToken> {
        self.cancel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn begin_ask(&self) -> CancelToken {
        renew(&self.cancel)
    }

    pub(super) fn has_proposed(&self) -> bool {
        !proposed(self.session.core.schedule.load_all()).is_empty()
    }

    pub(super) fn approve_proposed(&self, ask: &mut dyn Ask) -> bool {
        approve(
            &self.session.core.schedule,
            self.watch_timeout,
            ask,
            &self.emit,
        )
    }

    pub(super) fn cancel(&self) {
        self.current_cancel().cancel();
    }

    pub(super) fn status(&self) -> ServerMsg {
        let phase = if self.idle.load(Ordering::SeqCst) {
            Phase::Prompt
        } else {
            Phase::Turn
        };
        let mut status = self.session.status();
        let now = chrono::Utc::now();
        status.watches = ralph_core::chat_status::watch_states(
            &ralph_server::watch_store::WatchStore::new(
                self.store.join(ralph_core::watch_store::WATCHES_DIR),
            )
            .load_all(),
            now,
        );
        status.schedule = ralph_core::chat_status::schedule_states(
            &ralph_server::schedule_store::scheduled_tasks(&self.store),
            now,
            *chrono::Local::now().offset(),
        );
        let mut frame = status_frame(&status, self.session.turns(), phase);
        if let ServerMsg::Status { bar: Some(bar), .. } = &mut frame {
            bar.label = BarLabel {
                resolved: locked(&self.session.turn.identity)
                    .model
                    .as_ref()
                    .map(|m| m.as_str().to_string()),
                ..self.label.clone()
            };
            let mute_file = ralph_core::chat_mute::mute_path(&self.store);
            bar.mute = crate::chat::mute::read_mute(&mute_file, chrono::Utc::now());
        }
        frame
    }

    pub(super) fn stage(&self, thread: Option<&ThreadId>, form: StageForm) -> ServerMsg {
        let store = Store::new(self.store.clone());
        let label = thread.map(|id| {
            read_meta(&self.store).map_or_else(|_| ThreadLabel::of(id), |meta| meta.label(id))
        });
        match reply(&store, &self.session.status(), label.as_ref(), form) {
            Ok(reply) => ServerMsg::Stage { reply },
            Err(message) => ServerMsg::Error { message },
        }
    }

    pub(super) fn send_it(&self, command: SendItCommand, at: &At) -> Result<Reply, String> {
        let reply = self.send_it_reply(&command, at)?;
        record_note(&Store::new(self.store.clone()), &command, &reply);
        Ok(reply)
    }

    fn send_it_reply(&self, command: &SendItCommand, at: &At) -> Result<Reply, String> {
        if *command == SendItCommand::Off {
            if let Some(control) = self.running().clone() {
                control.stop();
                self.cancel();
                return Ok(Reply::noted("send-it off: the run is ending."));
            }
        }
        send_it_gate(command, self.idle.load(Ordering::SeqCst))?;
        Ok(self.reply(command.clone(), at, &mut NoQuestions))
    }

    pub(super) fn go(&self, at: &At) -> Reply {
        self.reply(SendItCommand::Go, at, &mut NoQuestions)
    }

    pub(super) fn reply(&self, command: SendItCommand, at: &At, ask: &mut dyn Ask) -> Reply {
        self.session.send_it(command, at, ask)
    }

    pub(super) fn proposed(&self, proposal: Proposal, width: usize) -> Screen {
        self.session.proposed(proposal, width)
    }

    pub(super) fn end(&self) {
        self.cancel();
        let mut maintenance = self
            .maintenance
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.idle.store(false, Ordering::SeqCst);
        drop(maintenance.take());
        self.session.end_session();
        self.headless.shutdown();
        drop(
            self.claim
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take(),
        );
    }
}

struct NoQuestions;

impl Ask for NoQuestions {
    fn answer(&mut self, _prompt: &str) -> Option<String> {
        None
    }

    fn edit(&mut self, _path: &Path) -> std::io::Result<()> {
        Err(std::io::Error::other("no editor over --connect"))
    }
}

fn send_it_gate(command: &SendItCommand, idle: bool) -> Result<(), String> {
    match command {
        SendItCommand::Status
        | SendItCommand::Templates
        | SendItCommand::Usage
        | SendItCommand::Save { .. } => Ok(()),
        SendItCommand::Off if idle => Ok(()),
        SendItCommand::Off => {
            Err("/send-it off is not served over --connect while the session is busy".into())
        }
        SendItCommand::Propose(_) | SendItCommand::Edit | SendItCommand::Go => {
            Err("this /send-it command is not served over --connect".into())
        }
    }
}

fn send_it_line(command: &SendItCommand) -> Option<String> {
    match command {
        SendItCommand::Off => Some("/send-it off".to_string()),
        SendItCommand::Save { name, ticket } => Some(
            ["/send-it", "save", name]
                .into_iter()
                .chain(ticket.as_deref())
                .collect::<Vec<_>>()
                .join(" "),
        ),
        _ => None,
    }
}

fn record_note(store: &Store, command: &SendItCommand, reply: &Reply) {
    let Some(line) = send_it_line(command).filter(|_| reply.note) else {
        return;
    };
    let record = CommandRecord::for_route(&Route::SendIt(command.clone()), &line);
    if let Some(row) = record.row(&reply.screen.text) {
        append_row(store, &row);
    }
}

fn renew(slot: &Mutex<CancelToken>) -> CancelToken {
    let fresh = CancelToken::default();
    *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = fresh.clone();
    fresh
}

fn start_hosts<H, M>(
    key: &SessionKey,
    headless: impl FnOnce() -> H,
    maintenance: impl FnOnce(bool) -> M,
) -> (H, M) {
    (headless(), maintenance(*key == SessionKey::Main))
}

pub(super) struct SessionOutputs {
    pub(super) clients: Arc<Clients>,
    pub(super) log: ServeLog,
}

pub(super) fn open_session(
    key: &SessionKey,
    store_dir: &Path,
    model_args: Vec<String>,
    clients: Arc<Clients>,
    log: ServeLog,
) -> Result<OpenSession, Box<dyn Error>> {
    open_session_with_headless(
        key,
        store_dir,
        model_args,
        SessionOutputs { clients, log },
        || {
            let key = key.clone();
            watch_headless_with_notice(
                store_dir.to_path_buf(),
                Arc::new(move |message| {
                    log.emit(Scope::Session(key.clone()), ServeEvent::Notice(message));
                }),
            )
        },
    )
}

pub(super) fn open_session_with_headless(
    key: &SessionKey,
    store_dir: &Path,
    model_args: Vec<String>,
    outputs: SessionOutputs,
    make_headless: impl FnOnce() -> HeadlessShutdown,
) -> Result<OpenSession, Box<dyn Error>> {
    let SessionOutputs { clients, log } = outputs;
    let settings = load_settings(store_dir, None, None)?;
    let files = settings
        .loaded
        .config
        .chat
        .prompt_files(dirs::home_dir().as_deref());
    let (custom_prompt, warnings) = load_custom_prompt(&files, PromptOutput::Serve);
    let (empty, warning) = settings.loaded.config.chat.empty_submit_setting();
    warnings
        .iter()
        .chain(&warning)
        .for_each(|message| log.emit(Scope::Session(key.clone()), ServeEvent::Config(message)));
    let sink = Arc::new(SocketSink::default());
    let emit = session_events(
        key.clone(),
        store_dir,
        Arc::clone(&sink),
        Arc::clone(&clients),
    );
    let mut output = serve_output(
        Arc::clone(&sink),
        effective_grants(&settings.loaded.config.chat, store_dir),
        settings.loaded.config.chat.permissions_setting().0,
        chat_ask(key, store_dir),
    );
    output.reply_display =
        ReplyDisplay::for_serve(&settings.loaded.config.chat.capabilities.into());
    let gate = Arc::clone(&output.gate);
    let Assembled {
        session,
        guard,
        close,
        model_args,
        skill_dirs: _,
        start_warnings,
    } = assemble(AssembleOptions {
        store_dir,
        store_root: store_dir.to_path_buf(),
        settings: &settings,
        fork: open_fork(store_dir)?,
        model_args,
        skills: &[],
        worktree_dir: None,
        custom_prompt,
        output,
        events: Arc::clone(&emit),
    })?;
    settings
        .tuning
        .quiet_warning
        .iter()
        .chain(&settings.tuning.reset_warnings)
        .chain(&start_warnings)
        .for_each(|message| log.emit(Scope::Session(key.clone()), ServeEvent::Config(message)));
    let idle = Arc::new(AtomicBool::new(true));
    let inbox_clients = Arc::clone(&clients);
    let (headless, maintenance) = start_hosts(key, make_headless, |daily_drift| {
        session.refresh();
        spawn_session_host(
            &session,
            settings.tuning.keepalive_hours,
            Arc::clone(&idle),
            daily_drift,
            logged_inbox_sink(key.clone(), log, move |event| {
                inbox_clients.push_event(event);
            }),
        )
    });
    let label = BarLabel {
        name: name::session_name(
            None,
            settings.loaded.config.chat.name.as_deref(),
            &settings.cwd,
            name::resolved_home().as_deref(),
        ),
        thread: chat_ask(key, store_dir)
            .label
            .map(|label| label.to_string()),
        alias: model_alias(&model_args),
        resolved: None,
    };
    Ok(OpenSession {
        clients,
        log,
        key: key.clone(),
        sample: Mutex::new(None),
        label,
        maintenance: Mutex::new(Some(maintenance)),
        idle,
        session,
        store: store_dir.to_path_buf(),
        cwd: settings.cwd,
        global_config: settings.global_config,
        empty,
        auto_hold: settings.loaded.config.chat.auto_hold,
        sink,
        gate,
        cancel: Mutex::new(CancelToken::default()),
        run: Mutex::new(None),
        seat: Mutex::default(),
        emit,
        watch_timeout: settings.tuning.watch_timeout,
        claim: Mutex::new(None),
        _guard: guard,
        _close: close,
        headless,
    })
}

#[derive(Default)]
pub(super) struct Sessions(Mutex<Vec<(SessionKey, Arc<OpenSession>)>>);

impl Sessions {
    pub(super) fn sample(&self, now: Duration) {
        let sessions: Vec<_> = self
            .lock()
            .iter()
            .map(|(_, session)| Arc::clone(session))
            .collect();
        for session in sessions {
            session.sample(now);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(SessionKey, Arc<OpenSession>)>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn insert(&self, key: SessionKey, session: OpenSession) {
        self.lock().push((key, Arc::new(session)));
    }

    pub(super) fn get(&self, key: &SessionKey) -> Option<Arc<OpenSession>> {
        self.lock()
            .iter()
            .find(|(open, _)| open == key)
            .map(|(_, session)| Arc::clone(session))
    }

    pub(super) fn stores(&self) -> Vec<(SessionKey, PathBuf)> {
        self.lock()
            .iter()
            .map(|(key, session)| (key.clone(), session.store.clone()))
            .collect()
    }

    pub(super) fn open_threads(&self) -> std::collections::BTreeSet<ThreadId> {
        self.lock()
            .iter()
            .filter_map(|(key, _)| match key {
                SessionKey::Thread(id) => Some(id.clone()),
                SessionKey::Main => None,
            })
            .collect()
    }

    pub(super) fn remove(&self, key: &SessionKey) -> Option<Arc<OpenSession>> {
        let mut sessions = self.lock();
        let at = sessions.iter().position(|(open, _)| open == key)?;
        Some(sessions.remove(at).1)
    }
}

pub(super) struct ChatAsk {
    pub(super) thread: Option<ThreadId>,
    pub(super) label: Option<ThreadLabel>,
}

pub(super) fn chat_ask(key: &SessionKey, dir: &Path) -> ChatAsk {
    match key {
        SessionKey::Main => ChatAsk {
            thread: None,
            label: None,
        },
        SessionKey::Thread(id) => ChatAsk {
            thread: Some(id.clone()),
            label: Some(label_in(dir, id)),
        },
    }
}

pub(super) fn serve_output(
    sink: Arc<SocketSink>,
    grants: Grants,
    mode: PermissionMode,
    ask: ChatAsk,
) -> TurnOutput {
    let wire = Arc::clone(&sink);
    let push: AskPush = Arc::new(move |content| wire.ask(&chat_frame(&ask, content.clone())));
    TurnOutput {
        gate: Arc::new(OutputGate::pushing(grants, push).with_mode(mode)),
        sink,
        reply_display: ReplyDisplay::for_serve(&ChatCapabilities::default()),
        show_tools: true,
    }
}

pub(super) fn open_thread(host: &Host, opts: &OpenOpts) -> Result<String, String> {
    if let Some(model) = opts.model.as_deref() {
        check_open_model(host.harness(), model)?;
    }
    let (_, id) = prepare_open(&host.store_dir, opts)?;
    let main = config_root(&host.store_dir);
    let key = SessionKey::Thread(id.clone());
    let label = label_in(&thread_dir(&main, &id), &id);
    let resolved_opts = OpenOpts {
        name: id,
        new: opts.new,
        auto: opts.auto,
        model: opts.model.clone(),
    };
    permit_open(&step(
        &host.supervisor,
        &main,
        Input::Thread(ThreadOp::Open(resolved_opts)),
    )?)?;
    let effects = step(&host.supervisor, &main, Input::Open(key.clone()))?;
    start(host, key, effects).map(|()| format!("thread {label} is open"))
}

pub(super) fn attach(host: &Host, key: &SessionKey, req: &SwitchRequest) -> Result<(), String> {
    let main = config_root(&host.store_dir);
    let mark = close_mark(&main, key, req)?;
    let effects = step(&host.supervisor, &main, Input::Attach(key.clone(), mark))?;
    start(host, key.clone(), effects)
}

fn close_mark(main: &Path, key: &SessionKey, req: &SwitchRequest) -> Result<CloseMark, String> {
    match (key, req) {
        (SessionKey::Thread(id), SwitchRequest::Thread(typed)) => {
            let meta = read_meta(&thread_dir(main, id)).map_err(|e| e.to_string())?;
            Ok(match meta.closed {
                true => CloseMark::Set(typed.clone()),
                false => CloseMark::Clear,
            })
        }
        _ => Ok(CloseMark::Clear),
    }
}

fn start(host: &Host, key: SessionKey, effects: Vec<Effect>) -> Result<(), String> {
    permit_open(&effects)?;
    settle(host, key, drive(host, effects))
}

pub(super) fn settle(
    host: &Host,
    key: SessionKey,
    opened: Result<(), Box<dyn std::error::Error>>,
) -> Result<(), String> {
    opened.map_err(|e| e.to_string()).or_else(|message| {
        let main = config_root(&host.store_dir);
        step(&host.supervisor, &main, Input::Closed(key))?;
        Err(message)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::thread::open::model_args;
    use crate::chat::thread::{claim_closed, ensure, write_meta};
    use ralph_core::chat::turn_system_prompt;
    use ralph_core::chat_capabilities::ChatCapabilities;
    use ralph_core::chat_thread::{ThreadId, ThreadMeta, ThreadRef};
    use ralph_core::serve_supervisor::Supervisor;
    use ralph_server::config::PromptFiles;
    use std::cell::RefCell;

    #[test]
    fn serve_loaded_prompt_contains_status_rule_without_a_terminal() {
        let (custom, warnings) = load_custom_prompt(
            &PromptFiles {
                emphasis: true,
                ..PromptFiles::default()
            },
            PromptOutput::Serve,
        );
        assert!(warnings.is_empty());
        let prompt = turn_system_prompt(
            &custom,
            ReplyDisplay::for_serve(&ChatCapabilities {
                images: false,
                ..ChatCapabilities::default()
            }),
            &ChatCapabilities::default(),
            &[],
        );
        assert!(prompt.contains("Status pills:"));
        assert!(prompt.contains("Use only for brief status flags in plain prose."));
    }

    fn side() -> ThreadId {
        ThreadId::parse("side").unwrap()
    }

    fn closed_side() -> (tempfile::TempDir, Host) {
        let root = tempfile::tempdir().unwrap();
        let main = config_root(root.path());
        let meta = ThreadMeta {
            closed: true,
            ..ensure(&main, &side()).unwrap()
        };
        write_meta(&thread_dir(&main, &side()), &meta).unwrap();
        let host = Host::over(root.path().to_path_buf(), Supervisor::start().0);
        (root, host)
    }

    fn switch_while_the_claim_is_held(host: &Host) -> Result<(), String> {
        let dir = thread_dir(&config_root(&host.store_dir), &side());
        let _claim = claim_closed(&dir, &side()).unwrap();
        let req = SwitchRequest::Thread(ThreadRef::parse("side").unwrap());
        attach(host, &SessionKey::Thread(side()), &req)
    }

    #[test]
    fn a_switch_to_a_closed_thread_names_thread_open() {
        let (_root, host) = closed_side();
        assert_eq!(
            switch_while_the_claim_is_held(&host),
            Err("thread side is closed, /thread open side reopens it".to_string())
        );
    }

    #[test]
    fn a_switch_to_a_closed_thread_keeps_the_mark_on_disk() {
        let (_root, host) = closed_side();
        switch_while_the_claim_is_held(&host).unwrap_err();
        let dir = thread_dir(&config_root(&host.store_dir), &side());
        assert!(read_meta(&dir).unwrap().closed);
    }

    #[test]
    fn the_open_path_still_clears_the_mark_of_a_closed_thread() {
        let (_root, host) = closed_side();
        model_args(&host.store_dir, Some(&side()), None).unwrap();
        let dir = thread_dir(&config_root(&host.store_dir), &side());
        assert!(!read_meta(&dir).unwrap().closed);
    }

    #[test]
    fn save_and_off_notes_reach_the_chat_memory() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let save = SendItCommand::Save {
            name: "n".into(),
            ticket: Some("T-1".into()),
        };
        record_note(&store, &save, &Reply::noted("saved"));
        record_note(&store, &SendItCommand::Off, &Reply::noted("off"));
        record_note(&store, &SendItCommand::Status, &Reply::plain("status"));
        let (log, _) = store.load_log_quiet().unwrap();
        let texts: Vec<&str> = log.iter().map(|entry| entry.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "/send-it save n T-1\nResult: saved",
                "/send-it off\nResult: off"
            ]
        );
    }

    #[test]
    fn a_cancelled_turn_asks_with_a_new_cancel_token() {
        let slot = Mutex::new(CancelToken::default());
        slot.lock().unwrap().cancel();
        let fresh = renew(&slot);
        assert!(!fresh.is_cancelled());
        slot.lock().unwrap().cancel();
        assert!(fresh.is_cancelled());
    }

    #[test]
    fn serve_output_keeps_tool_blocks_for_remote_clients() {
        assert!(
            serve_output(
                Arc::new(SocketSink::default()),
                Grants::default(),
                PermissionMode::Ask,
                chat_ask(&SessionKey::Main, Path::new(""))
            )
            .show_tools
        );
    }

    #[test]
    fn serve_tells_the_model_that_images_draw_and_rex_links_apply() {
        use ralph_core::chat::{MarkdownLinks, ReplyImages};
        let output = serve_output(
            Arc::new(SocketSink::default()),
            Grants::default(),
            PermissionMode::Ask,
            chat_ask(&SessionKey::Main, Path::new("")),
        );
        assert_eq!(output.reply_display.images, ReplyImages::Inline);
        assert_eq!(output.reply_display.links, MarkdownLinks::Rex);
        let off = ReplyDisplay::for_serve(&ChatCapabilities {
            images: false,
            ..ChatCapabilities::default()
        });
        assert_eq!(off.images, ReplyImages::Off);
        assert_eq!(off.links, MarkdownLinks::Rex);
    }

    #[test]
    fn serve_output_pushes_a_chat_blocked_frame_to_the_bound_client() {
        let sink = Arc::new(SocketSink::default());
        let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let writer: super::super::clients::Writer = buffer.clone();
        sink.bind(7, writer);
        let output = serve_output(
            sink,
            Grants::default(),
            PermissionMode::Ask,
            chat_ask(&SessionKey::Main, Path::new("")),
        );
        let line = serde_json::json!({"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"mcp__mcptools__execute","input":{"allowWrites":true}}}).to_string();
        let ralph_core::worker::ClaudeLine::Permission(ask) =
            ralph_core::worker::decode_line(&line)
        else {
            panic!()
        };
        output
            .gate
            .request_permission(ask, ralph_core::worker::Classes::default());
        let bytes = buffer.lock().unwrap().clone();
        let text = String::from_utf8(bytes).unwrap();
        let frame = ralph_server::chat::serve_proto::decode_frame::<ServerMsg>(
            text.lines().next().unwrap_or_default(),
        );
        assert!(matches!(
            frame.map(|frame| frame.body),
            Ok(ServerMsg::ChatAsk { .. })
        ));
    }

    #[test]
    fn main_and_thread_start_maintenance_after_headless_ownership() {
        for (key, daily) in [
            (SessionKey::Main, true),
            (SessionKey::Thread(ThreadId::parse("side").unwrap()), false),
        ] {
            let starts = RefCell::new(Vec::new());
            start_hosts(
                &key,
                || starts.borrow_mut().push("headless"),
                |daily_drift| {
                    assert_eq!(daily_drift, daily);
                    starts.borrow_mut().push("maintenance");
                },
            );
            assert_eq!(starts.into_inner(), ["headless", "maintenance"], "{key}");
        }
    }

    #[test]
    fn status_is_answered_while_the_session_runs_a_turn() {
        for command in [
            SendItCommand::Status,
            SendItCommand::Templates,
            SendItCommand::Usage,
            SendItCommand::Save {
                name: "n".into(),
                ticket: None,
            },
        ] {
            assert_eq!(send_it_gate(&command, false), Ok(()), "{command:?}");
        }
        assert_eq!(send_it_gate(&SendItCommand::Off, true), Ok(()));
        assert!(send_it_gate(&SendItCommand::Off, false).is_err());
        assert!(send_it_gate(&SendItCommand::Go, true).is_err());
    }

    struct CountingHost(std::sync::atomic::AtomicUsize);

    impl ralph_server::workers::headless::HeadlessHost for CountingHost {
        fn resume(&self) {}
        fn poll(&self) -> bool {
            false
        }
        fn shutdown(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn tick_samples_without_prompt_panes_and_reopen_starts_fresh() {
        let first_dir = tempfile::tempdir().unwrap();
        let second_dir = tempfile::tempdir().unwrap();
        let sessions = Sessions::default();
        let make_open = |path: &Path| {
            open_session_with_headless(
                &SessionKey::Main,
                path,
                Vec::new(),
                SessionOutputs {
                    clients: Arc::default(),
                    log: ServeLog::new(crate::cli::LogDetail::Events),
                },
                || HeadlessShutdown::with_hosts(path.to_path_buf(), vec![]),
            )
            .unwrap()
        };
        sessions.insert(SessionKey::Main, make_open(first_dir.path()));
        let first = sessions.get(&SessionKey::Main).unwrap();
        assert!(first.sample.lock().unwrap().is_none());
        sessions.sample(Duration::ZERO);
        assert!(first.sample.lock().unwrap().is_some());
        sessions.remove(&SessionKey::Main).unwrap();
        sessions.insert(SessionKey::Main, make_open(second_dir.path()));
        let reopened = sessions.get(&SessionKey::Main).unwrap();
        assert!(reopened.sample.lock().unwrap().is_none());
        sessions.sample(Duration::from_secs(1));
        assert!(reopened.sample.lock().unwrap().is_some());
    }

    #[test]
    fn end_completes_headless_shutdown_while_arc_clone_is_still_held() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(CountingHost(std::sync::atomic::AtomicUsize::new(0)));
        let open = Arc::new(
            open_session_with_headless(
                &SessionKey::Main,
                dir.path(),
                Vec::new(),
                SessionOutputs {
                    clients: Arc::default(),
                    log: ServeLog::new(crate::cli::LogDetail::Events),
                },
                || HeadlessShutdown::with_hosts(dir.path().to_path_buf(), vec![host.clone()]),
            )
            .unwrap(),
        );
        let held = Arc::clone(&open);
        open.end();
        drop(open);
        assert_eq!(host.0.load(Ordering::SeqCst), 1);
        drop(held);
        assert_eq!(host.0.load(Ordering::SeqCst), 1);
    }
}
