use crate::chat::route::LocalRoute;
use ralph_core::chat_direct::{failure_line, memory_line, resolve_direct, Direct};
use ralph_core::chat_memory::Role;
use ralph_core::schedule_worker::reply_refusal;
use ralph_core::worker::blocked_path;
use ralph_server::chat::memory::Store;
use ralph_server::chat::monitor::Monitor;
use std::io::{self, Write};
use std::path::Path;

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
    record_then_print(&direct, &result, ctx.store, out)
}

fn record_then_print(
    direct: &Direct,
    result: &str,
    store: &Path,
    out: &mut dyn Write,
) -> io::Result<()> {
    let entry = memory_line(direct, result);
    let recorded = Store::new(store.to_path_buf()).append(Role::User, &entry);
    writeln!(out, "{result}")?;
    if let Err(error) = recorded {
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

#[cfg(test)]
mod tests {
    use super::*;

    struct Broken;

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_delivered_message_is_recorded_even_when_the_writer_fails() {
        let dir = tempfile::tempdir().unwrap();
        let direct = Direct {
            id: "GUZ-1".to_string(),
            text: "run tests".to_string(),
        };
        let printed = record_then_print(&direct, "sent", dir.path(), &mut Broken);
        let (entries, _) = Store::new(dir.path().to_path_buf()).load().unwrap();
        assert!(printed.is_err());
        assert_eq!(entries.len(), 1);
    }
}
