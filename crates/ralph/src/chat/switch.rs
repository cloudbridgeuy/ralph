use crate::chat::thread::open::{check_create, create_for_switch};
use crate::chat::thread::{claim_closed, config_root, read_meta, thread_dir};
use ralph_core::chat_close::{exit_kind, ExitKind, LoopExit};
use ralph_core::chat_switch::{
    switch_blockers, switch_decision, SwitchArgv, SwitchRequest, SwitchTarget,
};
use ralph_core::chat_thread::{unreadable_thread_line, Accepts, ThreadId, THREAD_FILE};
use ralph_core::chat_thread_cmd::OpenOpts;
use ralph_core::chat_thread_model::ThreadHarness;
use ralph_server::chat::memory::Store;
use ralph_server::chat::monitor::Monitor;
use ralph_server::chat::thread::find;
use ralph_server::workers::running_workers;
use std::path::Path;

pub(crate) enum ChatExit {
    Quit,
    Closed,
    ClosedToMain(SwitchArgv),
    Switch(SwitchTarget, SwitchArgv),
}

pub(super) fn chat_exit(exit: LoopExit) -> ChatExit {
    match exit_kind(exit) {
        ExitKind::Quit => ChatExit::Quit,
        ExitKind::Closed => ChatExit::Closed,
    }
}

pub(super) struct Leave<'a> {
    pub store_dir: &'a Path,
    pub current: Option<&'a ThreadId>,
    pub monitor: &'a Monitor,
}

pub(super) enum Plan {
    Existing(SwitchTarget),
    Create(OpenOpts, ThreadHarness),
}

pub(super) fn finish(store: &Path, plan: Plan) -> Result<SwitchTarget, String> {
    match plan {
        Plan::Existing(target) => Ok(target),
        Plan::Create(opts, harness) => {
            create_for_switch(store, &opts, harness).map(SwitchTarget::Thread)
        }
    }
}

pub(super) fn check(leave: &Leave, request: &SwitchRequest) -> Result<Plan, String> {
    let main = config_root(leave.store_dir);
    let target = match request {
        SwitchRequest::Create(opts) => {
            let harness = ThreadHarness::from_caps(&leave.monitor.caps);
            check_create(leave.store_dir, opts, harness)?;
            check_running(leave.monitor)?;
            return Ok(Plan::Create(opts.clone(), harness));
        }
        SwitchRequest::Main => SwitchTarget::Main,
        SwitchRequest::Thread(typed) => {
            let id = find(&main, typed, Accepts::OPEN).map_err(|e| e.to_string())?;
            SwitchTarget::Thread(id)
        }
    };
    let known = match &target {
        SwitchTarget::Thread(name) => {
            let dir = thread_dir(&main, name);
            if dir.join(THREAD_FILE).is_file() {
                let meta = read_meta(&dir).map_err(|e| unreadable_thread_line(name, &e))?;
                Some((dir, meta))
            } else {
                None
            }
        }
        SwitchTarget::Main => None,
    };
    switch_decision(leave.current, &target, known.as_ref().map(|(_, meta)| meta))?;
    check_running(leave.monitor)?;
    match (&target, known) {
        (SwitchTarget::Thread(name), Some((dir, _))) => claim_closed(&dir, name).map(drop)?,
        (SwitchTarget::Main, _) => main_free(&main)?,
        (SwitchTarget::Thread(_), None) => {}
    }
    Ok(Plan::Existing(target))
}

fn check_running(monitor: &Monitor) -> Result<(), String> {
    let workers = running_workers(&monitor.store_dir);
    let watches: Vec<String> = monitor
        .status()
        .watches
        .into_iter()
        .map(|watch| watch.id)
        .collect();
    switch_blockers(&workers, &watches)
}

fn main_free(main: &Path) -> Result<(), String> {
    Store::new(main.to_path_buf())
        .claim_chat()
        .map_err(|e| format!("could not claim main: {e}"))?
        .map(drop)
        .map_err(|holder| {
            let by = holder
                .map(|pid| format!(" by pid {pid}"))
                .unwrap_or_default();
            format!("main is in use{by}; close its chat first.")
        })
}
