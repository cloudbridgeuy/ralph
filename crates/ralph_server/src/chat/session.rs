use crate::chat::ask::Ask;
use crate::chat::check::CheckState;
use crate::chat::keepalive::Stamp;
use crate::chat::memory::{self, Store};
use crate::chat::monitor::{Monitor, ProcessMemo, RefreshGate, RefreshScope};
use crate::chat::port::{SessionPort, TurnCall};
use crate::chat::schedule::restore_schedule;
use crate::chat::schedule_worker::stored_workers;
use crate::chat::send_it::{Screen, SendIt};
use crate::chat::skills::{
    env_skills, link_skills, read_claude_config, usable_skills, write_mcp_config,
    write_skill_plugin, RuntimeFiles,
};
use crate::chat::snapshots::TurnSnapshots;
use crate::chat::socket::serve::{ChatSocket, Shared, SocketGuard, SocketHandle};
use crate::chat::turn::{Turn, TurnCompletion, TurnOrigin, TurnOutcome};
use crate::config::{AppConfig, ChatSection};
use crate::opencode_worker::sweep_stale_server_records;
use crate::schedule_store::ScheduleStore;
use crate::watches::{locked, Watches};
use crate::wire::store::default_runtime_root;
use crate::worker_mcp::Inbox;
use crate::workers::{running_workers, Workers};
use ralph_core::cancel::CancelToken;
use ralph_core::chat::{
    resolve_recent_history_tokens, resolve_watch_timeout, resolve_worker_check_secs,
    select_servers, ResetLimits,
};
use ralph_core::chat_backend::Caps;
use ralph_core::chat_keepalive::resolve_keepalive_hours;
use ralph_core::chat_memory::Trigger;
use ralph_core::chat_process::UsageTail;
use ralph_core::chat_send_it::{
    propose_prompt, usage, Limits, Seen, SendItCommand, SendItRunId, Ticked,
};
use ralph_core::chat_skills::{build_plugin_args, resolve_skills, ChatSkill, SkillSources};
use ralph_core::chat_socket::system_prompt_path;
use ralph_core::chat_status::{latest_states, parsed_workers, RunningWorker, Status};
use ralph_core::program_status::Phase;
use ralph_core::schedule_request::SCHEDULE_DIR;
use ralph_core::worker::{Report, ReportKind, WorkerId, INBOX_DIR};
use ralph_core::worker_check::logged_states;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Notice(String),
    Blocked(String),
}

pub type Emit = Arc<dyn Fn(Event) + Send + Sync>;

pub struct Tuning {
    pub recent_history_tokens: usize,
    pub worker_check_secs: Option<u64>,
    pub keepalive_hours: Option<u64>,
    pub worker_quiet_secs: u64,
    pub quiet_warning: Option<String>,
    pub reset_limits: ResetLimits,
    pub reset_warnings: Vec<String>,
    pub watch_timeout: Duration,
}

pub fn tuning(chat: &ChatSection, recent_history_flag: Option<usize>) -> Result<Tuning, String> {
    let (worker_quiet_secs, quiet_warning) = chat.worker_quiet_setting();
    let (reset_limits, reset_warnings) = chat.reset_limits_setting();
    Ok(Tuning {
        recent_history_tokens: resolve_recent_history_tokens(
            recent_history_flag,
            chat.recent_history_tokens,
        ),
        worker_check_secs: resolve_worker_check_secs(chat.worker_check_secs),
        keepalive_hours: resolve_keepalive_hours(chat.keepalive_hours),
        worker_quiet_secs,
        quiet_warning,
        reset_limits,
        reset_warnings,
        watch_timeout: resolve_watch_timeout(chat.watch_timeout_secs)?,
    })
}

pub struct WiringConfig<'a> {
    pub store_dir: &'a Path,
    pub exe: &'a Path,
    pub config: &'a AppConfig,
    pub cli_skills: &'a [PathBuf],
    pub home: Option<&'a Path>,
}

pub struct Wiring {
    pub missing_mcp_servers: Vec<String>,
    pub socket: ChatSocket,
    pub guard: SocketGuard,
    pub mcp_args: Vec<String>,
    pub runtime_files: RuntimeFiles,
    pub system_prompt_file: PathBuf,
    pub skill_dirs: Vec<PathBuf>,
    pub skills: Vec<ChatSkill>,
    pub plugin_args: Vec<String>,
}

impl Wiring {
    pub fn open(wiring: &WiringConfig) -> io::Result<Self> {
        sweep_stale_server_records();
        let chat = &wiring.config.chat;
        let socket = ChatSocket::bind(wiring.store_dir, &default_runtime_root()?)?;
        let guard = SocketGuard(socket.files().clone());
        let imported = select_servers(
            &read_claude_config(wiring.config.claude.config_dir.as_deref()),
            &chat.mcp_servers,
        );
        let mcp = write_mcp_config(
            wiring.store_dir,
            socket.files_dir(),
            socket.path(),
            wiring.exe,
            &imported,
        )?;
        let system_prompt_file = system_prompt_path(socket.files_dir());
        let skill_dirs = resolve_skills(
            &SkillSources {
                cli: wiring.cli_skills,
                env: &env_skills(),
                config: &chat.skills,
            },
            wiring.home,
        );
        let skills = link_skills(usable_skills(skill_dirs.clone()));
        let plugin = write_skill_plugin(socket.files_dir(), &skills)?;
        let plugin_args = plugin.as_deref().map(build_plugin_args).unwrap_or_default();
        Ok(Self {
            socket,
            guard,
            mcp_args: mcp.args,
            missing_mcp_servers: mcp.missing_servers,
            runtime_files: mcp.files,
            system_prompt_file,
            skill_dirs,
            skills,
            plugin_args,
        })
    }
}

pub struct CoreParts<'a> {
    pub store_dir: &'a Path,
    pub store_root: PathBuf,
    pub chat: &'a ChatSection,
    pub tuning: &'a Tuning,
    pub workers: Workers,
    pub live: Arc<AtomicBool>,
    pub last_ping: Stamp,
    pub run: String,
    pub caps: Caps,
}

pub fn open_core(parts: CoreParts) -> Monitor {
    let inbox = Arc::new(Inbox::new(parts.store_dir.join(INBOX_DIR)));
    let known = inbox.peek().unwrap_or_default();
    let usage_stamp = memory::usage_stamp(&memory::usage_path()).unwrap_or_default();
    let store = Store::new(parts.store_dir.to_path_buf());
    Monitor {
        watches: Watches::new(
            Arc::clone(&inbox),
            parts.store_dir,
            parts.tuning.watch_timeout,
        ),
        schedule: ScheduleStore::new(parts.store_dir.join(SCHEDULE_DIR)),
        inbox,
        check: Mutex::new(CheckState::seeded(&store)),
        store,
        store_dir: parts.store_root,
        status: Mutex::new(Status::default()),
        refresh_gate: RefreshGate::default(),
        seen: Mutex::new(HashMap::new()),
        active: Mutex::new(None),
        recent_history_tokens: parts.tuning.recent_history_tokens,
        worker_check_secs: parts.tuning.worker_check_secs,
        worker_quiet_secs: parts.tuning.worker_quiet_secs,
        hold_progress: parts.chat.hold_progress,
        workers: parts.workers,
        known: Mutex::new(known),
        fresh: Mutex::new((Vec::new(), 0)),
        starting: Arc::default(),
        resuming: Mutex::new(Vec::new()),
        scheduled_reports: Default::default(),
        warned: Mutex::new(HashSet::new()),
        live: parts.live,
        last_ping: parts.last_ping,
        run: parts.run,
        reset_limits: parts.tuning.reset_limits,
        caps: parts.caps,
        process: Mutex::new(ProcessMemo::default()),
        usage_tail: Mutex::new(UsageTail::starting_at(&usage_stamp)),
        phase: Mutex::new(Phase::Prompt),
        hold: Mutex::new(None),
    }
}

pub fn serve(
    core: &Monitor,
    socket: ChatSocket,
    send_it: &SendIt,
    roster: impl Fn() -> String + Send + Sync + 'static,
) -> SocketHandle {
    let handle = socket.serve(
        Shared {
            store: Store::new(core.store.dir().to_path_buf()),
            workers: core.workers.clone(),
            send_it: send_it.clone(),
            watches: core.watches.clone(),
            inbox: Arc::clone(&core.inbox),
            scheduled_reports: Arc::clone(&core.scheduled_reports),
        },
        roster,
    );
    *locked(&core.resuming) = restore_schedule(
        &core.schedule,
        &core.store_dir,
        &stored_workers(&core.store_dir),
    );
    handle
}

pub fn trigger_for(sending: bool) -> Trigger {
    if sending {
        Trigger::SendIt
    } else {
        Trigger::User
    }
}

pub fn phase_after(outcome: TurnOutcome) -> Phase {
    if outcome == TurnOutcome::Replied {
        Phase::Replied
    } else {
        Phase::Prompt
    }
}

pub struct Session {
    pub turn: Turn,
    pub core: Arc<Monitor>,
    pub send_it: SendIt,
    pub limits: Limits,
    pub snapshots: TurnSnapshots,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerUid(pub u32);

pub struct At<'a> {
    pub shown_plan: Option<&'a str>,
    pub typed_at_prompt: bool,
    pub width: usize,
    pub peer_uid: PeerUid,
}

pub struct Proposal {
    pub sent: String,
    before: Option<String>,
}

pub struct Reply {
    pub screen: Screen,
    pub note: bool,
    pub shown: Option<Option<String>>,
    pub started: Option<Ticked>,
    pub proposal: Option<Proposal>,
}

impl Reply {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            screen: Screen::text(text),
            note: false,
            shown: None,
            started: None,
            proposal: None,
        }
    }

    pub fn noted(text: impl Into<String>) -> Self {
        Self {
            note: true,
            ..Self::plain(text)
        }
    }

    pub fn screen(screen: Screen) -> Self {
        Self {
            shown: Some(screen.shown.clone()),
            note: true,
            screen,
            started: None,
            proposal: None,
        }
    }
}

impl Session {
    pub fn worker_states(&self) -> (HashMap<WorkerId, ReportKind>, Vec<RunningWorker>) {
        let mut last = Store::new(self.core.store_dir.clone())
            .load()
            .map(|(entries, _)| logged_states(&entries))
            .unwrap_or_default();
        last.extend(locked(&self.core.seen).clone());
        last.extend(latest_states(&self.core.inbox.peek().unwrap_or_default()));
        (last, parsed_workers(running_workers(&self.core.store_dir)))
    }
}

pub(crate) fn send_it_disabled_refusal(
    enabled: bool,
    command: &SendItCommand,
) -> Option<&'static str> {
    if enabled {
        return None;
    }
    matches!(
        command,
        SendItCommand::Propose(_) | SendItCommand::Go | SendItCommand::Edit
    )
    .then_some("/send-it is disabled in config ([chat.capabilities] send_it = false).")
}

impl Session {
    pub fn send_it(&self, command: SendItCommand, at: &At, ask: &mut dyn Ask) -> Reply {
        if let Some(refusal) = send_it_disabled_refusal(self.turn.capabilities.send_it, &command) {
            return Reply::noted(refusal);
        }
        match command {
            SendItCommand::Propose(text) => {
                if let Some((ticket, name)) = self.send_it.template_use(&text) {
                    return Reply::screen(self.send_it.use_template(&ticket, &name, at.width));
                }
                if let Some(refusal) = self.send_it.refusal() {
                    return Reply::noted(refusal);
                }
                Reply {
                    proposal: Some(Proposal {
                        sent: propose_prompt(&text),
                        before: self.send_it.current_hash(),
                    }),
                    ..Reply::plain("")
                }
            }
            SendItCommand::Save { name, ticket } => {
                Reply::noted(self.send_it.save_template(&name, ticket.as_deref()))
            }
            SendItCommand::Templates => Reply::plain(self.send_it.templates()),
            SendItCommand::Usage => Reply::plain(usage(&self.limits)),
            SendItCommand::Go => {
                let (last, running) = self.worker_states();
                let seen = Seen {
                    last: &last,
                    running: &running,
                };
                let (text, started) = self.send_it.go(at, &seen);
                Reply {
                    shown: started.as_ref().map(|_| None),
                    started,
                    ..Reply::noted(text)
                }
            }
            SendItCommand::Off => Reply {
                shown: Some(None),
                ..Reply::noted(self.send_it.off())
            },
            SendItCommand::Edit => Reply::screen(self.send_it.edit(ask, at.width)),
            SendItCommand::Status => Reply::screen(self.send_it.status(at.width)),
        }
    }

    pub fn proposed(&self, proposal: Proposal, width: usize) -> Screen {
        self.send_it.proposed(proposal.before, width)
    }
}

impl Session {
    pub fn turn_completion(
        &self,
        call: &TurnCall,
        run: Option<&SendItRunId>,
        cancel: &CancelToken,
    ) -> Result<TurnCompletion, Box<dyn Error>> {
        let origin = TurnOrigin {
            trigger: call.trigger,
            send_it_run: run,
        };
        self.turn.completion(origin, call.logged, call.sent, cancel)
    }
}

impl SessionPort for Session {
    fn around(&self, run: &mut dyn FnMut()) {
        self.snapshots.around(run);
    }

    fn turn(&self, call: &TurnCall, cancel: &CancelToken) -> Result<TurnOutcome, Box<dyn Error>> {
        self.turn_in_run(call, None, cancel)
    }

    fn turn_in_run(
        &self,
        call: &TurnCall,
        run: Option<&SendItRunId>,
        cancel: &CancelToken,
    ) -> Result<TurnOutcome, Box<dyn Error>> {
        self.turn_completion(call, run, cancel)
            .map(TurnOutcome::from)
    }

    fn set_phase(&self, phase: Phase) {
        self.core.set_phase(phase);
    }

    fn refresh(&self) {
        self.core.refresh(RefreshScope::Full);
    }

    fn status(&self) -> Status {
        self.core.status()
    }

    fn unread(&self) -> Vec<Report> {
        self.core.inbox.peek().unwrap_or_default()
    }

    fn take_cost(&self) -> Option<f64> {
        self.turn.take_cost()
    }

    fn turns(&self) -> u64 {
        self.turn.process_turns.load(Ordering::SeqCst)
    }

    fn end_session(&self) {
        *locked(&self.turn.session) = None;
    }
}

#[cfg(test)]
mod tests;
