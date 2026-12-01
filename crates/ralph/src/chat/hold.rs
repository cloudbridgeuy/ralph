use crate::chat::hold_progress::HoldPanel;
use crate::chat::prompt::{screen_columns, terminal_columns};
use crate::chat::statusbar::StatusBar;
use crate::chat::terminal::{poll_input, read_input, Input, PartialMode, POLL_MS};
use crate::signal;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_hold::{hold_check, hold_key, HoldCheck, HoldFilter};
use ralph_core::chat_status::Status;
use ralph_core::inbox::InboxId;
use ralph_core::worker::{gone_path, ExitMark, Notice, WorkerId};
use ralph_server::chat::monitor::Monitor;
use ralph_server::warn::warn;
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Held {
    Item(InboxId),
    Ended,
    Left,
    Quit,
}

fn posted_exits(monitor: &Monitor, status: &Status) -> BTreeSet<WorkerId> {
    let unmarked = monitor.posted_unmarked_exits();
    status
        .workers
        .iter()
        .filter(|worker| worker.is_gone())
        .filter_map(|worker| WorkerId::parse(&worker.id).ok())
        .filter(|id| unmarked.contains(id) || posted_mark(&monitor.store_dir, id))
        .collect()
}

fn posted_mark(store: &Path, id: &WorkerId) -> bool {
    fs::read_to_string(gone_path(store, id.as_str())).is_ok_and(|text| {
        let mark = ExitMark::parse(&text);
        mark.scope.ends_worker() && mark.notice == Notice::Posted
    })
}

pub(crate) fn check_inbox(
    monitor: &Monitor,
    filter: &HoldFilter,
    status: &Status,
) -> io::Result<HoldCheck> {
    let posted = posted_exits(monitor, status);
    let ledger = monitor.inbox.ledger()?;
    Ok(hold_check(filter, ledger.entries(), status, &posted))
}

struct LineEnd;

impl Drop for LineEnd {
    fn drop(&mut self) {
        let mut out = io::stdout();
        let _ = writeln!(out);
        let _ = out.flush();
    }
}

pub(super) fn run(filter: &HoldFilter, monitor: &Monitor, bar: &StatusBar) -> Held {
    let _terminal = io::stdin().is_terminal().then(PartialMode::enter).flatten();
    monitor.set_hold(Some(filter.clone()));
    let outcome = {
        let _line = LineEnd;
        let mut panel = HoldPanel::new(
            monitor.hold_progress,
            filter,
            bar.colored(),
            &monitor.store_dir,
        );
        let outcome = wait(filter, monitor, bar, &mut panel);
        panel.clear(terminal_columns(), &mut io::stdout());
        outcome
    };
    monitor.set_hold(None);
    match outcome {
        Ok(held) => held,
        Err(error) => {
            warn(format!("/hold cannot read the inbox ledger: {error}"));
            Held::Left
        }
    }
}

fn wait(
    filter: &HoldFilter,
    monitor: &Monitor,
    bar: &StatusBar,
    panel: &mut HoldPanel,
) -> io::Result<Held> {
    let cancel = CancelToken::default();
    let _armed = signal::arm(&cancel);
    let mut shown: Option<Status> = None;
    loop {
        let mut status = monitor.status();
        status.hold = Some(filter.clone());
        panel.tick();
        let width = screen_columns();
        if shown.as_ref() != Some(&status) || width != panel.painted || panel.stale(width) {
            panel.paint(
                &bar.line(&status, width),
                width,
                terminal_columns(),
                &mut io::stdout(),
            );
            shown = Some(status.clone());
        }
        if signal::is_terminated() {
            return Ok(Held::Quit);
        }
        if cancel.is_cancelled() {
            return Ok(Held::Left);
        }
        match check_inbox(monitor, filter, &status)? {
            HoldCheck::Item(id) => return Ok(Held::Item(id)),
            HoldCheck::Ended => return Ok(Held::Ended),
            HoldCheck::Wait => {}
        }
        match poll_input(POLL_MS) {
            Input::Closed => return Ok(Held::Quit),
            Input::Idle => {}
            Input::Ready => {
                let bytes = read_input();
                if bytes.is_empty() {
                    thread::sleep(Duration::from_millis(POLL_MS as u64));
                } else if hold_key(&bytes).is_some() {
                    return Ok(Held::Left);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
