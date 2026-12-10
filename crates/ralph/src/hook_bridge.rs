use crate::cli::HookBridgeArgs;
use ralph_core::chat_socket::encode_line;
use ralph_core::worker::{
    bridge_ask, cursor_pre_tool, hook_output, parse_hook_input, read_outcome, BridgeAsk, HookEvent,
    HookOutcome, BRIDGE_TIMEOUT,
};
use ralph_server::hook_bridge::LINE_LIMIT_BYTES;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

#[cfg(test)]
mod tests;

pub fn execute_hook_bridge(args: HookBridgeArgs) -> Result<(), Box<dyn std::error::Error>> {
    let mut stdin = String::new();
    let (outcome, event) = match io::stdin()
        .take(LINE_LIMIT_BYTES)
        .read_to_string(&mut stdin)
    {
        Ok(_) => match parse_hook_input(&stdin) {
            Ok(input) => {
                let event = input.hook_event_name;
                let outcome = if event == HookEvent::PreToolUse {
                    cursor_pre_tool(&input)
                } else {
                    ask_bridge(&args.socket, &bridge_ask(input))
                };
                (outcome, Some(event))
            }
            Err(e) => (HookOutcome::BadInput(e), None),
        },
        Err(e) => (HookOutcome::BadInput(e.to_string()), None),
    };
    println!("{}", hook_output(&outcome, event));
    Ok(())
}

fn ask_bridge(socket: &Path, ask: &BridgeAsk) -> HookOutcome {
    read_outcome(send_ask(socket, ask))
}

fn send_ask(socket: &Path, ask: &BridgeAsk) -> io::Result<String> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(BRIDGE_TIMEOUT))?;
    stream.write_all(encode_line(ask).as_bytes())?;
    stream.flush()?;
    let mut line = String::new();
    BufReader::new(stream.take(LINE_LIMIT_BYTES)).read_line(&mut line)?;
    Ok(line)
}
