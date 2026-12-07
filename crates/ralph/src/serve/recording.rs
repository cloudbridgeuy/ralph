#![cfg_attr(
    not(test),
    expect(dead_code, reason = "serve calls it in the commit that records turns")
)]

use super::clients::Writer;
use super::sink::SocketSink;
use ralph_server::chat::serve_proto::ServerMsg;
use std::io;

pub(super) struct Recording;

pub(super) fn watch(
    _sink: &SocketSink,
    _wanted: Option<u64>,
    _id: u64,
    _writer: &Writer,
) -> io::Result<ServerMsg> {
    Ok(ServerMsg::Done {
        message: String::new(),
    })
}

pub(super) fn end_turn(
    _sink: Option<&SocketSink>,
    free: impl FnOnce() -> Result<(), String>,
    outcome: Result<ServerMsg, String>,
) -> ServerMsg {
    free()
        .and(outcome)
        .unwrap_or_else(|message| ServerMsg::Error { message })
}

#[cfg(test)]
mod tests;
