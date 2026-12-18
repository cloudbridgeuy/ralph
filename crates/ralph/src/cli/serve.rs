use ralph_core::serve_access::{check_listen, ListenAddr};
use std::net::SocketAddr;
use std::path::PathBuf;

fn parse_listen(arg: &str) -> Result<ListenAddr, String> {
    let addr: SocketAddr = arg.parse().map_err(|e| format!("{arg}: {e}"))?;
    check_listen(addr).map_err(|e| e.to_string())
}

#[derive(clap::Args, Debug)]
pub struct ServeArgs {
    #[arg(
        long,
        value_name = "DIR",
        help = "Chat store directory to serve (required; unset RALPH_CHAT_STORE first)"
    )]
    pub store: PathBuf,

    #[arg(
        long,
        help = "Print the Unix socket path for --store and exit without starting or claiming the store"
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
