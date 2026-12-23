use ralph_core::serve_access::{check_listen, ListenAddr};
use std::net::SocketAddr;
use std::path::PathBuf;

fn parse_listen(arg: &str) -> Result<ListenAddr, String> {
    let addr: SocketAddr = arg.parse().map_err(|e| format!("{arg}: {e}"))?;
    check_listen(addr).map_err(|e| e.to_string())
}

#[derive(clap::ValueEnum, Debug, Clone, Copy, Default)]
pub enum LogDetail {
    Quiet,
    #[default]
    Events,
    Frames,
}

#[derive(clap::Args, Debug)]
pub struct ServeArgs {
    /// Stderr detail: quiet shows warnings and failures, events shows activity, frames adds request names.
    #[arg(long, value_enum, default_value_t = LogDetail::Events)]
    pub log: LogDetail,
    #[arg(
        long,
        value_name = "DIR",
        help = "Chat store directory to serve (default: ./.ralph; unset RALPH_CHAT_STORE first)"
    )]
    pub store: Option<PathBuf>,

    #[arg(
        long,
        help = "Print the Unix socket path for the store (default: ./.ralph) and exit without starting or claiming it"
    )]
    pub print_socket: bool,

    #[arg(
        long,
        conflicts_with = "listen",
        help = "Also listen on this machine's Tailscale address, port 7419, behind a token"
    )]
    pub tailscale: bool,

    #[arg(
        long,
        value_name = "ADDR:PORT",
        value_parser = parse_listen,
        help = "Also listen on this tailnet or loopback address behind a token"
    )]
    pub listen: Option<ListenAddr>,

    #[arg(long, help = "Print the ralph:// URLs with their token and exit")]
    pub print_url: bool,

    #[arg(long, help = "Replace the serve token and exit; open clients stay")]
    pub rotate_token: bool,
}

impl ServeArgs {
    pub(crate) fn run(self) -> Result<(), Box<dyn std::error::Error>> {
        let log = crate::serve::ServeLog::new(self.log);
        crate::serve::run(self, log)
    }
}

#[cfg(test)]
mod log_tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser, Debug)]
    struct Args {
        #[command(flatten)]
        serve: ServeArgs,
    }

    #[test]
    fn explicit_events_mode() {
        assert!(matches!(
            Args::try_parse_from(["test", "--store", ".", "--log", "events"])
                .unwrap()
                .serve
                .log,
            LogDetail::Events
        ));
    }

    #[test]
    fn log_modes_parse() {
        assert!(matches!(
            Args::try_parse_from(["test", "--store", "."])
                .unwrap()
                .serve
                .log,
            LogDetail::Events
        ));
        assert!(matches!(
            Args::try_parse_from(["test", "--store", ".", "--log", "quiet"])
                .unwrap()
                .serve
                .log,
            LogDetail::Quiet
        ));
        assert!(matches!(
            Args::try_parse_from(["test", "--store", ".", "--log", "frames"])
                .unwrap()
                .serve
                .log,
            LogDetail::Frames
        ));
        assert!(Args::try_parse_from(["test", "--store", ".", "--log", "invalid"]).is_err());
    }

    #[test]
    fn serve_parses_without_store() {
        for argv in [
            &["test"][..],
            &["test", "--print-socket"][..],
            &["test", "--tailscale", "--print-url"][..],
            &["test", "--rotate-token"][..],
        ] {
            let parsed = Args::try_parse_from(argv);
            assert!(parsed.is_ok(), "{argv:?}: {parsed:?}");
        }
    }
}
