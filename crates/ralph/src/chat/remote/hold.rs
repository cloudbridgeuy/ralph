use super::{deliver, Departure, RemoteSession};
use crate::chat::send_it::prefill_commands;
use reedline::Reedline;
use std::error::Error;

pub(super) fn converse(
    remote: &RemoteSession,
    line: String,
) -> Result<Option<Departure>, Box<dyn Error>> {
    let mut next = Some(line);
    while let Some(line) = next {
        let departure = deliver(remote, &line)?;
        if departure.is_some() {
            return Ok(departure);
        }
        next = remote.auto_hold.take();
        if let Some(line) = &next {
            println!("auto-hold: {line}");
        }
    }
    Ok(None)
}

pub(super) fn fill_prompt(editor: &mut Reedline, line: Option<&str>) {
    if editor.current_buffer_contents().is_empty() {
        editor.run_edit_commands(&prefill_commands(line));
    }
}
