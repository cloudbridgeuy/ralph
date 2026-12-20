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
mod open;
mod recording;
pub(crate) mod remote_ops;
mod reopen;
mod send_it;
mod sink;
mod steer;
mod turn_end;

use std::io::Write;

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
use ralph_core::serve::{serve_refusal, serve_store_gate};
use ralph_core::serve_event_log::{LivenessConfig, ServeId};
use ralph_core::serve_supervisor::{Effect, Input, Supervisor};
use ralph_server::chat::claim::ChatClaim;
use ralph_server::chat::memory::Store;
use ralph_server::chat::serve_proto::WorkerBlockedMap;
use ralph_server::chat::serve_socket::ServeSocket;
use ralph_server::config::AppConfig;
use ralph_server::warn::warn;
use ralph_server::wire::store::default_runtime_root;
use ralph_server::workers::canonical_store;
use reopen::{reopen_threads, SessionDoor};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const DRAIN_BOUND: Duration = Duration::from_secs(5);
const ACCEPT_RETRY: Duration = Duration::from_millis(50);
const BLOCKED_POLL: Duration = Duration::from_secs(1);
const POISONED: &str = "ralph serve: internal state unavailable";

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
    blocked: Mutex<WorkerBlockedMap>,
    harness: ThreadHarness,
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
        Self::with_identity(store_dir, supervisor, BootIdentity::fallback())
    }

    fn with_identity(store_dir: PathBuf, supervisor: Supervisor, identity: BootIdentity) -> Self {
        Self {
            supervisor: Mutex::new(supervisor),
            sessions: Sessions::default(),
            clients: Arc::default(),
            store_dir,
            claim: Mutex::new(None),
            identity,
            liveness: LivenessConfig::default(),
            stop: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            blocked: Mutex::default(),
            harness: ThreadHarness::Claude,
        }
    }
}

pub fn run(args: ServeArgs) -> Result<(), Box<dyn std::error::Error>> {
    if args.print_socket {
        let requested = std::env::current_dir()?.join(&args.store);
        let root = default_runtime_root()?;
        let path = socket_path_for(&root, &requested)?;
        println!("{}", path.display());
        return Ok(());
    }
    let listen = gate::requested(&args)?;
    if args.print_url || args.rotate_token {
        return tokens(&args, listen.as_ref());
    }
    serve_store_gate(std::env::var(STORE_ENV).ok().as_deref())?;
    signal::init_serve()?;
    let hangup = Arc::new(AtomicBool::new(false));
    let armed = signal::arm_terminate(&hangup);
    let requested = std::env::current_dir()?.join(&args.store);
    std::fs::create_dir_all(&requested)?;
    let store_dir = canonical_store(requested);
    ralph_server::config::set_store_layer(&store_dir);
    let (supervisor, effects) = Supervisor::start();
    let identity = BootIdentity::fresh().map_err(|e| format!("boot nonce failed: {e}"))?;
    let config = AppConfig::load()?;
    let mut host = Host::with_identity(store_dir.clone(), supervisor, identity);
    host.liveness = config.serve.liveness();
    host.harness = ThreadHarness::from_name(config.chat.harness.as_str());
    let host = Arc::new(host);
    drive(&host, effects)?;
    reopen_threads(&host, signal::is_terminated, &SessionDoor)
        .iter()
        .for_each(warn);
    let root = default_runtime_root()?;
    let path = serve_socket_path(&root, &StoreKey::of(&store_dir));
    let socket = ServeSocket::bind(&root, &path)?;
    let token_file = serve_token_path(&root, &StoreKey::of(&store_dir));
    let gate = listen
        .map(|listen| open_gate(&listen, &token_file))
        .transpose()?;
    let chat = config.chat;
    let resumer = Resumer::from_env(ResumeSetting::from_bool(chat.program_resume));
    resumer.publish(&ResumeTarget::Serve { store: store_dir });
    std::io::stderr()
        .write_all(format!("ralph serve: listening on {}\n", path.display()).as_bytes())?;
    let mut draining_since = None;
    let mut polled = Instant::now();
    let mut heartbeat_at = Instant::now();
    loop {
        if polled.elapsed() >= BLOCKED_POLL {
            polled = Instant::now();
            let mut seen = host.blocked.lock().unwrap_or_else(PoisonError::into_inner);
            poll_blocked(&mut seen, draining_since, &host.sessions.stores(), &|id| {
                label_in(&thread_dir(&config_root(&host.store_dir), id), id)
            })
            .into_iter()
            .for_each(|push| {
                host.clients.push_event(push);
            });
            drop(seen);
            connection::push_bars(&host);
        }
        if host.liveness.heartbeat_due(heartbeat_at.elapsed()) {
            heartbeat_at = Instant::now();
            host.clients.heartbeat();
        }
        if host.draining() {
            let since = draining_since.get_or_insert_with(Instant::now);
            let effects = step(&host.supervisor, &config_root(&host.store_dir), Input::Stop)?;
            for effect in effects {
                if matches!(effect, Effect::Close(_)) {
                    let host = Arc::clone(&host);
                    std::thread::Builder::new()
                        .name("serve-close".into())
                        .spawn(move || {
                            if let Err(error) = drive(&host, vec![effect]) {
                                warn(format!("ralph serve: close failed: {error}"));
                            }
                        })?;
                } else {
                    drive(&host, vec![effect])?;
                }
            }
            if host.exited.load(Ordering::SeqCst) {
                break;
            }
            let settling = host
                .supervisor
                .lock()
                .map(|supervisor| supervisor.settling())
                .map_err(|_| POISONED.to_string())?;
            if drain_expired(since.elapsed(), settling) {
                warn("ralph serve: a session did not close in time; exiting".to_string());
                break;
            }
        }
        match socket.accept() {
            Ok(Some((stream, peer))) => {
                spawn_connection(Accepted::Local(stream.into(), peer), &host)
            }
            Ok(None) => std::thread::sleep(ACCEPT_RETRY),
            Err(e) => {
                warn(format!("ralph serve: accept failed: {e}"));
                std::thread::sleep(ACCEPT_RETRY);
            }
        }
        while let Some(accepted) = gate.as_ref().and_then(|gate| {
            gate.accept()
                .map_err(|e| warn(format!("ralph serve: tcp accept failed: {e}")))
                .ok()
                .flatten()
        }) {
            spawn_connection(accepted, &host);
        }
    }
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

fn drain_expired(elapsed: Duration, settling: bool) -> bool {
    !settling && elapsed > DRAIN_BOUND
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
                let session =
                    open_session(&key, store.dir(), Vec::new(), Arc::clone(&host.clients))?;
                host.sessions.insert(key, session);
            }
            Effect::Open(SessionKey::Thread(name)) => open_thread_session(host, &name)?,
            Effect::Close(key) => {
                host.clients.clear_session(&key);
                if let Some(open) = host.sessions.remove(&key) {
                    open.end();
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
    let session = open_session(&key, &dir, model_args, Arc::clone(&host.clients))?.holding(claim);
    host.sessions.insert(key, session);
    Ok(())
}

fn open_gate(listen: &Listen, token_file: &Path) -> Result<TcpGate, Box<dyn std::error::Error>> {
    let (gate, token) = TcpGate::bind(listen, token_file)?;
    for target in gate::targets(listen, gate.local_addr()?, &token) {
        eprintln!("ralph serve: also on {target}");
    }
    eprintln!("ralph serve: run again with --print-url for the URL with its token");
    Ok(gate)
}

fn tokens(args: &ServeArgs, listen: Option<&Listen>) -> Result<(), Box<dyn std::error::Error>> {
    let root = default_runtime_root()?;
    let requested = std::env::current_dir()?.join(&args.store);
    let store_dir = resolve_store_without_creating(&requested)?;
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
    let spawned = std::thread::Builder::new()
        .name("serve-connection".to_string())
        .spawn(move || {
            let ended = match gate::admit(accepted) {
                Ok(Ok(admitted)) => connection::handle(admitted, &host),
                Ok(Err(_)) => Ok(()),
                Err(e) => Err(e),
            };
            if let Err(e) = ended {
                warn(format!("ralph serve: connection ended: {e}"));
            }
        });
    if let Err(e) = spawned {
        warn(format!(
            "ralph serve: cannot start a connection thread: {e}"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drain_bound_does_not_run_out_while_settling() {
        let late = DRAIN_BOUND * 200;
        assert!(!drain_expired(late, true));
        assert!(drain_expired(late, false));
        assert!(!drain_expired(DRAIN_BOUND, false));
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
