use std::path::PathBuf;

const SLASH_COMMANDS_PAGE: &str = "docs/slash-commands.md";

#[derive(Debug, clap::Parser)]
pub struct DocsCommand {
    #[arg(long, default_value = SLASH_COMMANDS_PAGE)]
    pub out: PathBuf,
}

pub fn run(command: DocsCommand) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::write(&command.out, ralph_core::chat_help::reference_text())
        .map_err(|error| format!("could not write {}: {error}", command.out.display()))?;
    Ok(())
}
