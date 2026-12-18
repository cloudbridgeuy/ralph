use super::super::{dial_step, ConnectTarget, DialStep, DIAL_FIRST_DELAY};
use std::io;
use std::path::Path;

pub(in super::super) fn at(socket: &Path) -> ConnectTarget {
    ConnectTarget::Socket(socket.to_path_buf())
}

pub(in super::super) fn sock_path(target: &ConnectTarget) -> &Path {
    match target {
        ConnectTarget::Socket(path) => path,
        ConnectTarget::Remote { .. } => Path::new(""),
    }
}

#[test]
fn dial_step_retries_host_unreachable() {
    for kind in [
        io::ErrorKind::TimedOut,
        io::ErrorKind::HostUnreachable,
        io::ErrorKind::NetworkUnreachable,
    ] {
        let step = dial_step(kind, 0);
        assert_eq!(step, DialStep::Retry(DIAL_FIRST_DELAY), "{kind:?}");
    }
}
