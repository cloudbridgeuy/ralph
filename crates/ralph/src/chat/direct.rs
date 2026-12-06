use crate::chat::route::LocalRoute;
use ralph_core::chat_direct::{failure_line, memory_line, resolve_direct, Direct};
use ralph_core::chat_memory::Role;
use ralph_core::schedule_worker::reply_refusal;
use ralph_core::worker::blocked_path;
use ralph_server::chat::memory::Store;
use ralph_server::chat::monitor::Monitor;
use std::io::{self, Write};

pub fn run(direct: Direct, ctx: &LocalRoute, out: &mut dyn Write) -> io::Result<()> {
    let monitor = ctx.monitor;
    let workers = monitor.status().workers;
    let blocked = |id: &str| blocked_path(&monitor.store_dir, id).exists();
    let direct = match resolve_direct(direct, &workers, blocked) {
        Ok(direct) => direct,
        Err(line) => return writeln!(out, "{line}"),
    };
    let result = match deliver(&direct, monitor) {
        Ok(result) => result,
        Err(error) => return writeln!(out, "{}", failure_line(&direct.id, &error.to_string())),
    };
    writeln!(out, "{result}")?;
    let entry = memory_line(&direct, &result);
    if let Err(error) = Store::new(ctx.store.to_path_buf()).append(Role::User, &entry) {
        writeln!(
            out,
            "{}",
            failure_line(&direct.id, &format!("not recorded in memory: {error}"))
        )?;
    }
    Ok(())
}

fn deliver(direct: &Direct, monitor: &Monitor) -> io::Result<String> {
    if let Some(refusal) = reply_refusal(&direct.id, &monitor.schedule.load_all()) {
        return Err(io::Error::other(refusal));
    }
    monitor.workers.reply(&direct.id, &direct.text, false, None)
}
