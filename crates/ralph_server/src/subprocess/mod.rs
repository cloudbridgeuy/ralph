use ralph_core::worker::{AgentProcess, ChildSession};
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::thread;

mod gate;
mod groups;
mod session;
mod spinner;
mod timed;
mod timeout;
mod types;

pub use gate::{write_to, Outcome, OutputGate, Stream};
pub use session::{RunningCosts, Session};
pub use spinner::{
    invoke_subprocess_silent, invoke_subprocess_with_spinner_config, SpinnerSubprocessConfig,
};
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

pub(crate) fn probe_agent(pid: u32) -> AgentProcess {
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

    #[test]
    fn the_own_process_probes_as_running() {
        assert_eq!(probe_agent(std::process::id()), AgentProcess::Running);
    }
}
