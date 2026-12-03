use ralph_core::worker::{AgentPid, AgentProcess, ChildSession, ProcessStart};
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::thread;

mod gate;
mod groups;
mod invocation;
mod session;
mod spinner;
mod timed;
mod timeout;
mod types;

pub use gate::{write_to, AskPush, Outcome, OutputGate, Stream};
pub use invocation::Invocation;
pub use session::{RunningCosts, Session};
pub use spinner::{
    invoke_subprocess_silent, invoke_subprocess_with_spinner_config, Display, Pump,
    SpinnerSubprocessConfig,
};
pub(crate) use types::EXIT_CODE_INTERRUPTED;
pub use types::{recorded, StreamingSubprocessResult, SubprocessError};

pub(crate) use groups::Registered;
pub(crate) use groups::{kill_registered_groups, register_group, unregister_group};
pub(crate) use timed::{timed_output, TimedOutput};

pub fn kill_process_group(child: &mut Child) {
    signal_group(child);
    let _ = child.wait();
}

pub fn signal_group(child: &Child) {
    let pid = child.id() as libc::pid_t;
    unsafe { libc::killpg(pid, libc::SIGKILL) };
}

pub fn exited_unreaped(child: &Child) -> bool {
    unreaped_exit(child.id()).unwrap_or(true)
}

fn unreaped_exit(pid: u32) -> Option<bool> {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let found = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    (found == 0).then_some(info.si_signo != 0)
}

#[cfg(target_os = "macos")]
pub(crate) fn native_parent(pid: u32) -> Option<u32> {
    let raw = libc::c_int::try_from(pid).ok()?;
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let written = unsafe {
        libc::proc_pidinfo(
            raw,
            libc::PROC_PIDTBSDINFO,
            0,
            std::ptr::addr_of_mut!(info).cast(),
            size,
        )
    };
    (written == size).then_some(info.pbi_ppid)
}

#[cfg(target_os = "linux")]
pub(crate) fn native_parent(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, after_name) = stat.rsplit_once(')')?;
    after_name.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn native_parent(_pid: u32) -> Option<u32> {
    None
}

#[cfg(target_os = "macos")]
pub(crate) fn native_start(pid: u32) -> Option<ProcessStart> {
    let raw = libc::c_int::try_from(pid).ok()?;
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let written = unsafe {
        libc::proc_pidinfo(
            raw,
            libc::PROC_PIDTBSDINFO,
            0,
            std::ptr::addr_of_mut!(info).cast(),
            size,
        )
    };
    (written == size)
        .then(|| ProcessStart::from_timeval(info.pbi_start_tvsec, info.pbi_start_tvusec))
}

#[cfg(target_os = "linux")]
pub(crate) fn native_start(pid: u32) -> Option<ProcessStart> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    ProcessStart::from_proc_stat(&String::from_utf8_lossy(&stat))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn native_start(_pid: u32) -> Option<ProcessStart> {
    None
}

pub(crate) fn probe_agent(pid: AgentPid, started: Option<ProcessStart>) -> AgentProcess {
    probe_pid(pid.get()).unless_reused(started, native_start(pid.get()))
}

fn probe_pid(pid: u32) -> AgentProcess {
    let Some(raw) = libc::pid_t::try_from(pid).ok().filter(|raw| *raw > 0) else {
        return AgentProcess::Unknown;
    };
    if unreaped_exit(pid) == Some(true) {
        return AgentProcess::Dead;
    }
    if unsafe { libc::kill(raw, 0) } == 0 {
        return AgentProcess::Running;
    }
    match io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => AgentProcess::Dead,
        _ => AgentProcess::Unknown,
    }
}

pub fn spawn_detached(command: &mut Command) -> io::Result<()> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    thread::spawn(move || child.wait().ok());
    Ok(())
}

pub fn default_sigttou_in(command: &mut Command) {
    unsafe {
        command.pre_exec(|| {
            if libc::signal(libc::SIGTTOU, libc::SIG_DFL) == libc::SIG_ERR {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

pub fn set_session(command: &mut Command, session: ChildSession) {
    match session {
        ChildSession::Group => {
            command.process_group(0);
        }
        ChildSession::Detached => detach_from_terminal(command),
    }
}

pub fn detach_from_terminal(command: &mut Command) {
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own_pid() -> AgentPid {
        AgentPid::new(std::process::id()).unwrap()
    }

    #[test]
    fn the_own_start_time_reads_and_stays() {
        let start = native_start(own_pid().get());
        assert!(start.is_some());
        assert_eq!(native_start(own_pid().get()), start);
    }

    #[test]
    fn a_pid_with_another_start_time_probes_as_dead() {
        let real = native_start(own_pid().get());
        for started in [None, real] {
            assert_eq!(probe_agent(own_pid(), started), AgentProcess::Running);
        }
        let other = Some(ProcessStart::from_timeval(0, 1));
        assert_eq!(probe_agent(own_pid(), other), AgentProcess::Dead);
    }
}
