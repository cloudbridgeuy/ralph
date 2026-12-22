use crate::chat::mute::Alerts;
use crate::chat::term_status::TermStatus;
use crate::chat::thread::{label_in, thread_dir};
use crate::inbox_alert;
use crate::signal;
use ralph_core::chat_input::{input_lost_at_prompt, InputWatch};
use ralph_core::chat_keepalive::lock_wait_continues;
use ralph_core::chat_send_it::{blocked_alert, blocked_report};
use ralph_core::chat_thread::config_root;
use ralph_core::inbox_alert::inbox_alert;
use ralph_core::worker::{Report, HANDOFF_POLL};
use ralph_server::chat::backend::ChatSession;
use ralph_server::chat::host::HostEvent;
use ralph_server::chat::keepalive::PING_TIMEOUT;
use ralph_server::chat::monitor::{Monitor as Core, POLL};
use ralph_server::chat::session::{Emit, Event};
use ralph_server::warn::warn_if_err;
use ralph_server::workers::headless::{ExitCleanup, HeadlessShutdown};
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

const LOCK_POLL: Duration = Duration::from_millis(100);
const INPUT_LOST_EXIT: i32 = 129;

pub(super) fn client_sink(
    monitor: Arc<Core>,
    alerts: Alerts,
    term: Arc<TermStatus>,
    repaint: impl Fn() + Send + 'static,
) -> impl Fn(HostEvent) + Send + 'static {
    move |event| match event {
        HostEvent::Repaint => repaint(),
        HostEvent::Status(report) => {
            term.send(&report);
            if alerts.sync() {
                repaint();
            }
        }
        HostEvent::Fresh { fresh, unread } => {
            let alert = alerts.current();
            if !alert.enabled() {
                return;
            }
            let terminal = monitor.terminal_report(unread).state;
            let fresh: Vec<&Report> = fresh.iter().collect();
            if let Some(alert) = inbox_alert(&fresh, terminal, &alert, &|id| {
                let main = config_root(&monitor.store_dir);
                label_in(&thread_dir(&main, id), id)
            }) {
                inbox_alert::deliver(&alert);
            }
        }
    }
}

fn print_line(line: &str) {
    let mut out = io::stdout().lock();
    warn_if_err(
        writeln!(out, "{line}").and_then(|()| out.flush()),
        "Failed to print the send-it line",
    );
}

pub(super) fn client_events(alerts: Alerts, term: Arc<TermStatus>) -> Emit {
    Arc::new(move |event| match event {
        Event::Notice(line) => print_line(&line),
        Event::Blocked(notice) => {
            if let Some(alert) = blocked_alert(&notice, &alerts.current()) {
                inbox_alert::deliver(&alert);
            }
            term.send(&blocked_report(&notice));
        }
    })
}

pub(crate) fn watch_headless(store_dir: PathBuf) -> HeadlessShutdown {
    start_headless(HeadlessShutdown::new(store_dir))
}

pub(crate) fn watch_headless_with_notice(
    store_dir: PathBuf,
    notice: ralph_server::workers::headless::ResumeNotice,
) -> HeadlessShutdown {
    start_headless(HeadlessShutdown::with_notice(store_dir, notice))
}

fn start_headless(headless: HeadlessShutdown) -> HeadlessShutdown {
    for host in headless.hosts() {
        let resumed = Arc::clone(host);
        std::thread::spawn(move || resumed.resume());
        let polled = Arc::clone(host);
        // Keep each host independent: HTTP and ACP handoffs can block, and neither
        // should delay the other host or the status/check loop.
        std::thread::spawn(move || loop {
            std::thread::sleep(HANDOFF_POLL);
            if !polled.poll() {
                break;
            }
        });
    }
    headless
}

pub(super) fn stdin_hung_up() -> bool {
    let mut stdin = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: ralph's direct dependencies have no safe poll wrapper, and this is
    // the backup check for terminals that close without sending SIGHUP.
    // `stdin` is a valid, initialized pollfd on the stack and nfds is 1, so poll
    // only touches that one struct. fd 0 is not owned or closed here. A zero
    // timeout means poll never blocks. revents is read only when poll returns > 0.
    unsafe { libc::poll(&mut stdin, 1, 0) > 0 && stdin.revents & libc::POLLHUP != 0 }
}

fn drop_session(session: &Mutex<Option<Box<dyn ChatSession>>>) {
    let started = Instant::now();
    loop {
        match session.try_lock() {
            Ok(mut live) => {
                live.take();
                return;
            }
            Err(TryLockError::Poisoned(poisoned)) => {
                poisoned.into_inner().take();
                return;
            }
            Err(TryLockError::WouldBlock) => {
                if !lock_wait_continues(started.elapsed(), PING_TIMEOUT) {
                    return;
                }
                std::thread::sleep(LOCK_POLL);
            }
        }
    }
}

pub(super) fn watch_input(
    at_prompt: Arc<AtomicBool>,
    session: Arc<Mutex<Option<Box<dyn ChatSession>>>>,
    exit: ExitCleanup,
    term: Arc<TermStatus>,
    save_draft: impl FnOnce() + Send + 'static,
) {
    let started_on_terminal = io::stdin().is_terminal();
    std::thread::spawn(move || loop {
        std::thread::sleep(POLL);
        if input_lost_at_prompt(&InputWatch {
            hangup_signal: signal::is_terminated(),
            started_on_terminal,
            stdin_hung_up: stdin_hung_up(),
            at_prompt: at_prompt.load(Ordering::SeqCst),
        }) {
            save_draft();
            drop_session(&session);
            term.clear();
            exit.run();
            std::process::exit(INPUT_LOST_EXIT);
        }
    });
}
