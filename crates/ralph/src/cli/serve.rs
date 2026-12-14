use std::path::PathBuf;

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
}
