use std::path::PathBuf;

#[derive(clap::Args, Debug)]
pub struct MuteArgs {
    #[arg(
        value_name = "WHEN",
        help = "on, off, status, a duration like 30m, or until HH:MM (default: on)"
    )]
    pub words: Vec<String>,
    #[arg(
        long,
        value_name = "DIR",
        help = "Chat store whose mute to change (default: RALPH_CHAT_STORE or ./.ralph)"
    )]
    pub store: Option<PathBuf>,
    #[arg(long, help = "Mute sound only; notifications stay on")]
    pub sound: bool,
}
