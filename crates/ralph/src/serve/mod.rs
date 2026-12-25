mod answer;
mod ask;
mod blocked;
mod clients;
mod close;
mod command;
mod connection;
pub(crate) mod diff;
pub(crate) mod files;
mod follow;
mod gate;
mod held;
mod hold;
mod inbox;
#[cfg(test)]
pub(crate) mod liveness;
#[cfg(not(test))]
mod liveness;
mod log;
mod open;
pub(crate) use log::ServeLog;
mod recording;
pub(crate) mod remote_ops;
mod reopen;
mod send_it;
mod sink;
mod steer;
mod tour;
mod turn_end;

use ralph_core::serve_log::{Failure, Scope, ServeEvent};

use crate::chat::thread::open::model_args;
use crate::chat::thread::{claim_closed, config_root, label_in, thread_dir};
use crate::chat::STORE_ENV;
use crate::cli::ServeArgs;
use crate::program_resume::Resumer;
use crate::signal;
use blocked::poll_blocked;
use clients::Clients;
use gate::{Accepted, Listen, TcpGate};
use liveness::BootIdentity;
use open::{open_session, Sessions};
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_socket::{check_socket_path, serve_socket_path, serve_token_path, StoreKey};
use ralph_core::chat_thread::ThreadId;
use ralph_core::chat_thread_model::ThreadHarness;
use ralph_core::program_resume::{Departure, ResumeSetting, ResumeTarget};
use ralph_core::serve::{resolve_serve_store, serve_refusal, ServeMode};
use ralph_core::serve_drain::{DrainActivity, DrainClock, DrainConfig, DrainExit, ForceReason};
use ralph_core::serve_event_log::{LivenessConfig, ServeId};
use ralph_core::serve_supervisor::{Effect, Input, Supervisor};
use ralph_server::chat::claim::ChatClaim;
use ralph_server::chat::memory::Store;
use ralph_server::chat::serve_proto::WorkerBlockedMap;
use ralph_server::chat::serve_socket::ServeSocket;
use ralph_server::config::AppConfig;
use ralph_server::wire::store::default_runtime_root;
use ralph_server::workers::canonical_store;
use reopen::{reopen_threads, SessionDoor};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const ACCEPT_RETRY: Duration = Duration::from_millis(50);
const BLOCKED_POLL: Duration = Duration::from_secs(1);
const POISONED: &str = "ralph serve: internal state unavailable";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrainStep {
    Continue,
    Exited,
    TimedOut(ForceReason),
}

struct Host {
    supervisor: Mutex<Supervisor>,
    sessions: Sessions,
    clients: Arc<Clients>,
    store_dir: PathBuf,
    claim: Mutex<Option<ChatClaim>>,
    identity: BootIdentity,
    liveness: LivenessConfig,
    stop: AtomicBool,
    exited: AtomicBool,
    tours: tour::Tours,
    blocked: Mutex<WorkerBlockedMap>,
    harness: ThreadHarness,
    log: ServeLog,
}

impl Host {
    fn draining(&self) -> bool {
        signal::is_terminated() || self.stop.load(Ordering::SeqCst)
    }

    fn harness(&self) -> ThreadHarness {
        self.sessions
            .get(&SessionKey::Main)
            .map(|open| ThreadHarness::from_caps(&open.session.core.caps))
            .unwrap_or(self.harness)
    }

    fn serve_id(&self) -> ServeId {
        self.identity.serve_id()
    }

    #[cfg(test)]
    fn over(store_dir: PathBuf, supervisor: Supervisor) -> Self {
        Self::with_identity(
            store_dir,
            supervisor,
            BootIdentity::fallback(),
            ServeLog::new(crate::cli::LogDetail::Events),
        )
    }

    fn with_identity(
        store_dir: PathBuf,
        supervisor: Supervisor,
        identity: BootIdentity,
        log: ServeLog,
    ) -> Self {
        Self {
            log,
            supervisor: Mutex::new(supervisor),
            sessions: Sessions::default(),
            clients: Arc::default(),
            store_dir,
            claim: Mutex::new(None),
            identity,
            liveness: LivenessConfig::default(),
            stop: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            tours: tour::Tours::default(),
            blocked: Mutex::default(),
            harness: ThreadHarness::Claude,
        }
    }
}

fn canonical_or_raw(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn requested_store(args: &ServeArgs) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let mode = if args.print_socket || args.print_url || args.rotate_token {
        ServeMode::Utility
    } else {
        ServeMode::Start
    };
    resolve_requested_store(args.store.as_deref(), mode)
}

pub(crate) fn resolve_requested_store(
    flag: Option<&Path>,
    mode: ServeMode,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let cwd = canonical_or_raw(&std::env::current_dir()?);
    let home = dirs::home_dir().map(|home| canonical_or_raw(&home));
    let env = std::env::var(STORE_ENV).ok();
    Ok(resolve_serve_store(
        flag,
        env.as_deref(),
        &cwd,
        home.as_deref(),
        mode,
    )?)
}

pub(crate) fn run(args: ServeArgs, log: ServeLog) -> Result<(), Box<dyn std::error::Error>> {
    let requested = requested_store(&args)?;
    if args.print_socket {
        let root = default_runtime_root()?;
        let path = socket_path_for(&root, &requested)?;
        println!("{}", path.display());
        return Ok(());
    }
    let listen = gate::requested(&args)?;
    if args.print_url || args.rotate_token {
        return tokens(&args, &requested, listen.as_ref());
    }
    signal::init_serve()?;
    let hangup = Arc::new(AtomicBool::new(false));
    let armed = signal::arm_terminate(&hangup);
    std::fs::create_dir_all(&requested)?;
    let store_dir = canonical_store(requested);
    ralph_server::config::set_store_layer(&store_dir);
    let (supervisor, effects) = Supervisor::start();
    let identity = BootIdentity::fresh().map_err(|e| format!("boot nonce failed: {e}"))?;
    let config = AppConfig::load()?;
    let mut host = Host::with_identity(store_dir.clone(), supervisor, identity, log);
    host.liveness = config.serve.liveness();
    host.harness = ThreadHarness::from_name(config.chat.harness.as_str());
    let host = Arc::new(host);
    drive(&host, effects)?;
    reopen_threads(&host, signal::is_terminated, &SessionDoor)
        .iter()
        .for_each(|message| host.log.emit(Scope::Serve, ServeEvent::Warned(message)));
    let root = default_runtime_root()?;
    let path = serve_socket_path(&root, &StoreKey::of(&store_dir));
    let socket = ServeSocket::bind(&root, &path)?;
    host.log.startup();
    host.log.emit(
        Scope::Serve,
        ServeEvent::Store(&store_dir.to_string_lossy()),
    );
    let token_file = serve_token_path(&root, &StoreKey::of(&store_dir));
    let gate = listen
        .map(|listen| open_gate(&listen, &token_file, host.log))
        .transpose()?;
    let chat = config.chat;
    let resumer = Resumer::from_env(ResumeSetting::from_bool(chat.program_resume));
    resumer.publish(&ResumeTarget::Serve { store: store_dir });
    host.log
        .emit(Scope::Serve, ServeEvent::Listening(&path.to_string_lossy()));
    let mut draining_since = None;
    let mut drain_tick: Option<Instant> = None;
    let mut drain_clock = DrainClock::new(DrainConfig::default());
    let started = Instant::now();
    let mut polled = started;
    let mut heartbeat_at = Instant::now();
    loop {
        if polled.elapsed() >= BLOCKED_POLL {
            polled = Instant::now();
            let mut seen = host.blocked.lock().unwrap_or_else(PoisonError::into_inner);
            let pushes = poll_blocked(&mut seen, draining_since, &host.sessions.stores(), &|id| {
                label_in(&thread_dir(&config_root(&host.store_dir), id), id)
            });
            let observed = blocked::facts(&pushes);
            pushes.into_iter().for_each(|push| {
                host.clients.push_event(push);
            });
            drop(seen);
            blocked::emit(host.log, observed);
            host.sessions.sample(started.elapsed());
            connection::push_bars(&host);
        }
        if host.liveness.heartbeat_due(heartbeat_at.elapsed()) {
            heartbeat_at = Instant::now();
            host.clients.heartbeat();
        }
        if host.draining() {
            if draining_since.is_none() {
                host.log.emit(
                    Scope::Serve,
                    ServeEvent::Draining(host.sessions.stores().len()),
                );
                draining_since = Some(Instant::now());
            }
            let now = Instant::now();
            let dt = drain_tick
                .replace(now)
                .map_or(Duration::ZERO, |prev| now.saturating_duration_since(prev));
            match drain_step(&host, &mut drain_clock, dt)? {
                DrainStep::Continue => {}
                DrainStep::Exited => break,
                DrainStep::TimedOut(ForceReason::CancelTimedOut) => {
                    host.log.emit(
                        Scope::Serve,
                        ServeEvent::Warned("a busy turn did not stop in time; exiting"),
                    );
                    break;
                }
                DrainStep::TimedOut(ForceReason::TeardownTimedOut) => {
                    host.log.emit(
                        Scope::Serve,
                        ServeEvent::Warned(
                            "headless worker teardown did not finish in time; exiting",
                        ),
                    );
                    break;
                }
            }
        }
        match socket.accept() {
            Ok(Some((stream, peer))) => {
                spawn_connection(Accepted::Local(stream.into(), peer), &host)
            }
            Ok(None) => std::thread::sleep(ACCEPT_RETRY),
            Err(error) => {
                host.log.emit(
                    Scope::Serve,
                    ServeEvent::Failed(Failure::AcceptUnix(error.kind())),
                );
                std::thread::sleep(ACCEPT_RETRY);
            }
        }
        while let Some(accepted) = gate.as_ref().and_then(|gate| {
            gate.accept()
                .map_err(|error| {
                    host.log.emit(
                        Scope::Serve,
                        ServeEvent::Failed(Failure::AcceptTcp(error.kind())),
                    )
                })
                .ok()
                .flatten()
        }) {
            spawn_connection(accepted, &host);
        }
    }
    host.log.emit(Scope::Serve, ServeEvent::Stopped);
    resumer.leave(if armed.is_some() && !hangup.load(Ordering::SeqCst) {
        Departure::UserQuit
    } else {
        Departure::Restart
    });
    Ok(())
}

fn resolve_store_without_creating(requested: &Path) -> std::io::Result<PathBuf> {
    let abs = std::path::absolute(requested)?;
    let mut cur = abs.as_path();
    let mut tail = Vec::new();
    loop {
        match std::fs::canonicalize(cur) {
            Ok(mut canon) => {
                for component in tail.into_iter().rev() {
                    canon.push(component);
                }
                return Ok(canon);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let (Some(name), Some(parent)) = (cur.file_name(), cur.parent()) else {
                    return Ok(abs);
                };
                tail.push(name.to_os_string());
                cur = parent;
            }
            Err(error) => return Err(error),
        }
    }
}

pub(crate) fn socket_path_for(
    root: &Path,
    requested: &Path,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let store_dir = resolve_store_without_creating(requested)?;
    let path = serve_socket_path(root, &StoreKey::of(&store_dir));
    check_socket_path(root, &path)?;
    Ok(path)
}

fn drain_step(
    host: &Arc<Host>,
    clock: &mut DrainClock,
    dt: Duration,
) -> Result<DrainStep, Box<dyn std::error::Error>> {
    let effects = step(&host.supervisor, &config_root(&host.store_dir), Input::Stop)?;
    for effect in effects {
        if let Effect::Close(key) = effect {
            let close_host = Arc::clone(host);
            let spawned = std::thread::Builder::new()
                .name("serve-close".into())
                .spawn({
                    let key = key.clone();
                    move || {
                        if drive(&close_host, vec![Effect::Close(key)]).is_err() {
                            close_host
                                .log
                                .emit(Scope::Serve, ServeEvent::Failed(Failure::Close));
                        }
                    }
                });
            if spawned.is_err() {
                host.log.emit(
                    Scope::Serve,
                    ServeEvent::Warned("cannot start close thread; closing inline"),
                );
                drive(host, vec![Effect::Close(key)])?;
            }
        } else {
            drive(host, vec![effect])?;
        }
    }
    let activity = match (host.exited.load(Ordering::SeqCst), host.tours.running()) {
        (true, false) => return Ok(DrainStep::Exited),
        (true, true) => DrainActivity::WaitingCancel,
        (false, _) => host
            .supervisor
            .lock()
            .map(|supervisor| supervisor.drain_activity())
            .map_err(|_| POISONED.to_string())?,
    };
    Ok(match clock.advance(dt, activity) {
        DrainExit::Continue => DrainStep::Continue,
        DrainExit::Force(reason) => DrainStep::TimedOut(reason),
    })
}

fn step(supervisor: &Mutex<Supervisor>, main: &Path, input: Input) -> Result<Vec<Effect>, String> {
    supervisor
        .lock()
        .map(|mut supervisor| supervisor.step(input))
        .map(|effects| {
            effects
                .into_iter()
                .map(|effect| worded(main, effect))
                .collect()
        })
        .map_err(|_| POISONED.to_string())
}

fn worded(main: &Path, effect: Effect) -> Effect {
    match effect {
        Effect::RefuseSession(SessionKey::Thread(id), refusal) => {
            let label = label_in(&thread_dir(main, &id), &id);
            Effect::Refuse(refusal.line(&format!("thread {label}")))
        }
        Effect::RefuseSession(key, refusal) => Effect::Refuse(refusal.line(&key)),
        effect => effect,
    }
}

fn drive(host: &Host, effects: Vec<Effect>) -> Result<(), Box<dyn std::error::Error>> {
    let mut queue = VecDeque::from(effects);
    while let Some(effect) = queue.pop_front() {
        match effect {
            Effect::Open(SessionKey::Main) => {
                let result = open_main(host);
                host.log.emit(
                    Scope::Session(SessionKey::Main),
                    if result.is_ok() {
                        ServeEvent::Opened
                    } else {
                        ServeEvent::NotOpened
                    },
                );
                result?;
            }
            Effect::Open(SessionKey::Thread(name)) => {
                if let Err(error) = open_thread_session(host, &name) {
                    host.log.emit(
                        Scope::Session(SessionKey::Thread(name)),
                        ServeEvent::NotOpened,
                    );
                    return Err(error);
                }
            }
            Effect::Close(key) => {
                host.clients.clear_session(&key);
                if let Some(open) = host.sessions.remove(&key) {
                    open.end();
                    host.log
                        .emit(Scope::Session(key.clone()), ServeEvent::Closed);
                }
                if key == SessionKey::Main {
                    host.claim
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .take();
                }
                queue.extend(step(
                    &host.supervisor,
                    &config_root(&host.store_dir),
                    Input::Closed(key),
                )?);
            }
            Effect::Cancel(key) => {
                if let Some(open) = host.sessions.get(&key) {
                    open.cancel();
                }
            }
            Effect::Exit => host.exited.store(true, Ordering::SeqCst),
            _ => {}
        }
    }
    Ok(())
}

fn open_main(host: &Host) -> Result<(), Box<dyn std::error::Error>> {
    let store = Store::new(host.store_dir.clone());
    let held = store
        .claim_chat()?
        .map_err(|holder| serve_refusal(store.dir(), holder))?;
    host.identity.set_generation(held.generation());
    *host
        .claim
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(held);
    let key = SessionKey::Main;
    let session = open_session(
        &key,
        store.dir(),
        Vec::new(),
        Arc::clone(&host.clients),
        host.log,
    )?;
    host.sessions.insert(key, session);
    Ok(())
}

fn open_thread_session(host: &Host, name: &ThreadId) -> Result<(), Box<dyn std::error::Error>> {
    let dir = thread_dir(&config_root(&host.store_dir), name);
    let model_args = model_args(&host.store_dir, Some(name), None)?;
    let claim = claim_closed(&dir, name)?;
    open_claimed(host, name, model_args, claim)
}

fn open_claimed(
    host: &Host,
    name: &ThreadId,
    model_args: Vec<String>,
    claim: ChatClaim,
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = thread_dir(&config_root(&host.store_dir), name);
    let key = SessionKey::Thread(name.clone());
    let session =
        open_session(&key, &dir, model_args, Arc::clone(&host.clients), host.log)?.holding(claim);
    host.sessions.insert(key.clone(), session);
    host.log.emit(Scope::Session(key), ServeEvent::Opened);
    Ok(())
}

fn open_gate(
    listen: &Listen,
    token_file: &Path,
    log: ServeLog,
) -> Result<TcpGate, Box<dyn std::error::Error>> {
    let (gate, token) = TcpGate::bind(listen, token_file)?;
    for target in gate::targets(listen, gate.local_addr()?, &token) {
        log.emit(Scope::Serve, ServeEvent::AlsoListening(&target.to_string()));
    }

    log.emit(Scope::Serve, ServeEvent::UrlHint);
    Ok(gate)
}

fn tokens(
    args: &ServeArgs,
    requested: &Path,
    listen: Option<&Listen>,
) -> Result<(), Box<dyn std::error::Error>> {
    let root = default_runtime_root()?;
    let store_dir = resolve_store_without_creating(requested)?;
    let token_file = serve_token_path(&root, &StoreKey::of(&store_dir));
    let token = if args.rotate_token {
        gate::rotate(&token_file)?
    } else {
        gate::load_or_create(&token_file)?
    };
    if args.print_url {
        let listen = listen.ok_or("ralph serve: --print-url needs --tailscale or --listen")?;
        for target in gate::targets(listen, listen.addr.socket_addr(), &token) {
            println!("{}", target.url());
        }
    }
    Ok(())
}

fn spawn_connection(accepted: Accepted, host: &Arc<Host>) {
    let host = Arc::clone(host);
    let log = host.log;
    let spawned = std::thread::Builder::new()
        .name("serve-connection".to_string())
        .spawn(move || {
            let ended = match gate::admit(accepted, host.log) {
                Ok(Ok(admitted)) => connection::handle(admitted, &host),
                Ok(Err(_)) => Ok(()),
                Err(error) => Err(error),
            };
            if let Err(error) = ended {
                host.log.emit(
                    Scope::Serve,
                    ServeEvent::Failed(Failure::Connection {
                        kind: error.kind(),
                        os_code: error.raw_os_error(),
                    }),
                );
            }
        });
    if let Err(error) = spawned {
        log.emit(
            Scope::Serve,
            ServeEvent::Failed(Failure::StartConnection(error.kind())),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use open::{open_session_with_headless, SessionOutputs};
    use ralph_core::serve_drain::{CANCEL_BOUND, TEARDOWN_BOUND};
    use ralph_server::workers::headless::{HeadlessHost, HeadlessShutdown};
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    struct GatedHost {
        entered: mpsc::SyncSender<()>,
        release: Mutex<Option<mpsc::Receiver<()>>>,
        shutdowns: AtomicUsize,
    }

    impl HeadlessHost for GatedHost {
        fn resume(&self) {}
        fn poll(&self) -> bool {
            false
        }
        fn shutdown(&self) {
            self.shutdowns.fetch_add(1, Ordering::SeqCst);
            let _ = self.entered.send(());
            if let Some(rx) = self.release.lock().unwrap().take() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
        }
    }

    struct GatedServe {
        _dir: tempfile::TempDir,
        host: Arc<Host>,
        fake: Arc<GatedHost>,
        entered_rx: mpsc::Receiver<()>,
        release_tx: mpsc::SyncSender<()>,
    }

    fn gated_host() -> GatedServe {
        let dir = tempfile::tempdir().unwrap();
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        let fake = Arc::new(GatedHost {
            entered: entered_tx,
            release: Mutex::new(Some(release_rx)),
            shutdowns: AtomicUsize::new(0),
        });
        let (supervisor, _) = Supervisor::start();
        let host = Arc::new(Host::over(dir.path().to_path_buf(), supervisor));
        let claim = Store::new(dir.path().to_path_buf())
            .claim_chat()
            .unwrap()
            .unwrap();
        *host.claim.lock().unwrap() = Some(claim);
        let open = open_session_with_headless(
            &SessionKey::Main,
            dir.path(),
            Vec::new(),
            SessionOutputs {
                clients: Arc::clone(&host.clients),
                log: host.log,
            },
            || HeadlessShutdown::with_hosts(dir.path().to_path_buf(), vec![fake.clone()]),
        )
        .unwrap();
        host.sessions.insert(SessionKey::Main, open);
        GatedServe {
            _dir: dir,
            host,
            fake,
            entered_rx,
            release_tx,
        }
    }

    #[test]
    fn slow_headless_teardown_is_not_clipped_by_cancel_bound() {
        let gated = gated_host();
        let mut clock = DrainClock::default();
        assert_eq!(
            drain_step(&gated.host, &mut clock, Duration::ZERO).unwrap(),
            DrainStep::Continue
        );
        gated
            .entered_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        // Exceeding CANCEL_BOUND during active teardown must not force exit or release CHAT.
        assert_eq!(
            drain_step(
                &gated.host,
                &mut clock,
                CANCEL_BOUND + Duration::from_secs(1)
            )
            .unwrap(),
            DrainStep::Continue
        );
        assert!(gated.host.claim.lock().unwrap().is_some());
        assert!(!gated.host.exited.load(Ordering::SeqCst));
        gated.release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let step = loop {
            let step = drain_step(&gated.host, &mut clock, Duration::ZERO).unwrap();
            if step == DrainStep::Exited || Instant::now() >= deadline {
                break step;
            }
            std::thread::yield_now();
        };
        assert_eq!(step, DrainStep::Exited);
        assert!(gated.host.claim.lock().unwrap().is_none());
        assert_eq!(gated.fake.shutdowns.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn teardown_bound_forces_exit_when_host_is_wedged() {
        let gated = gated_host();
        let mut clock = DrainClock::default();
        assert_eq!(
            drain_step(&gated.host, &mut clock, Duration::ZERO).unwrap(),
            DrainStep::Continue
        );
        gated
            .entered_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        assert_eq!(
            drain_step(
                &gated.host,
                &mut clock,
                TEARDOWN_BOUND + Duration::from_millis(1)
            )
            .unwrap(),
            DrainStep::TimedOut(ForceReason::TeardownTimedOut)
        );
        let _ = gated.release_tx.send(());
    }

    #[test]
    fn socket_path_for_matches_canonical_without_creating_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("run");
        let missing = tmp.path().join("nested").join("store");
        let before = socket_path_for(&root, &missing).unwrap();
        assert!(!missing.exists(), "must not create store directory");
        assert!(!root.exists(), "must not create runtime root");
        std::fs::create_dir_all(&missing).unwrap();
        let after = socket_path_for(&root, &missing).unwrap();
        assert_eq!(before, after);
        let canonical = canonical_store(missing);
        assert_eq!(after, serve_socket_path(&root, &StoreKey::of(&canonical)));
        let long_root = PathBuf::from(format!("/{}", "a".repeat(100)));
        assert!(socket_path_for(&long_root, tmp.path()).is_err());
    }
}
