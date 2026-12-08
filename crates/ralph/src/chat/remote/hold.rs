use super::one_key;
use super::{deliver, Departure, RemoteSession};
use crate::chat::send_it::prefill_commands;
use reedline::Reedline;
use std::error::Error;

pub(super) fn converse(
    remote: &RemoteSession,
    line: String,
) -> Result<Option<Departure>, Box<dyn Error>> {
    if one_key::takes(remote, &line) {
        return Ok(None);
    }
    let mut next = Some(line);
    let mut queued = false;
    while let Some(line) = next {
        let thread = remote.attached.borrow().clone();
        remote.typing.queued.set(queued);
        remote.typing.stopped.set(false);
        if let Some(departure) = deliver(remote, &line)? {
            return Ok(Some(departure));
        }
        next = remote.next_queued(*remote.attached.borrow() != thread);
        queued = next.is_some();
        if !queued {
            next = remote.auto_hold.take();
            if let Some(line) = &next {
                println!("auto-hold: {line}");
            }
        }
    }
    Ok(None)
}

pub(super) fn fill_prompt(editor: &mut Reedline, line: Option<&str>) {
    if editor.current_buffer_contents().is_empty() {
        editor.run_edit_commands(&prefill_commands(line));
    }
}
