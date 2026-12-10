use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;

use ralph_core::docs_capture::{splice, wire_ls_capture};

const SLASH_COMMANDS_PAGE: &str = "docs/slash-commands.md";
const KEYS_PAGE: &str = "docs/keys.md";
const STATUS_BAR_PAGE: &str = "docs/status-bar.md";
const WIRE_GUIDE: &str = "docs/guide/ralph-wire.md";
const CLI_REFERENCE: &str = "docs/cli-reference.md";
const SAMPLE_CALLS: &str = "docs/examples/wire/calls.jsonl";

#[derive(Debug, clap::Parser)]
pub struct DocsCommand {
    #[arg(long, default_value = SLASH_COMMANDS_PAGE)]
    pub out: PathBuf,
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path)
        .map_err(|error| format!("could not read {}: {error}", path.display()))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text)
        .map_err(|error| format!("could not write {}: {error}", path.display()))
}

fn splice_page(path: &Path, name: &str, body: &str) -> Result<(), Box<dyn Error>> {
    let page = splice(&read(path)?, name, body)
        .map_err(|error| format!("{}: {error:?}", path.display()))?;
    Ok(write(path, &page)?)
}

fn ralph_help() -> Result<String, Box<dyn Error>> {
    let output = Command::new("cargo")
        .args(["run", "--quiet", "--package", "ralph", "--", "--help"])
        .output()?;
    if !output.status.success() {
        return Err(format!("ralph --help failed: {}", output.status).into());
    }
    Ok(String::from_utf8(output.stdout)?.trim_end().to_string())
}

pub fn run(command: DocsCommand) -> Result<(), Box<dyn Error>> {
    write(&command.out, &ralph_core::chat_help::reference_text())?;
    write(
        Path::new(KEYS_PAGE),
        &ralph_core::chat_help::keys_page_text(),
    )?;
    write(
        Path::new(STATUS_BAR_PAGE),
        &ralph_core::chat_help::status_bar_page_text(),
    )?;
    let calls = read(Path::new(SAMPLE_CALLS))?;
    splice_page(Path::new(WIRE_GUIDE), "wire-ls", &wire_ls_capture(&calls)?)?;
    splice_page(Path::new(CLI_REFERENCE), "ralph-help", &ralph_help()?)
}
