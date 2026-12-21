use super::{
    default_listing, drop_thread, graph, label_in, merge_thread, park_thread, probe_live,
    pull_thread, revive_thread, rows, serve_live_for, thread_dir, thread_workers, view_thread,
    ListProbe,
};
use crate::chat::prompt::screen_columns;
use crate::chat::thread_cmd::{merge_line, record_cli_merge};
use crate::cli::{ThreadArgs, ThreadCommand, MERGE_TIMEOUT_SECS};
use crate::{run_curator, Curator};
use ralph_core::chat_memory::CallSite;
use ralph_core::chat_status::live_ids;
use ralph_core::chat_thread::empty_list_message;
use ralph_core::chat_thread::AutoMode;
use ralph_core::chat_thread_auto::settle_done;
use ralph_core::chat_thread_cmd::{parked_message, revived_message, view_posted_message};

pub fn run(args: ThreadArgs) -> Result<(), Box<dyn std::error::Error>> {
    if let ThreadCommand::Watch { connect } = args.command {
        return crate::chat::threads_pane::run(args.store, connect);
    }
    let main = crate::chat::store_dir(args.store)?;
    match args.command {
        ThreadCommand::Watch { .. } => {}
        ThreadCommand::Ls { merged } => {
            let served = serve_live_for(&main);
            let probe = ListProbe {
                workers: &|name| live_ids(&thread_workers(&main, name)).len(),
                live: &|name| probe_live(&main, served.as_ref(), name),
                current: None,
            };
            let rows = rows(&main, &probe)?;
            let empty = empty_list_message(&main, merged);
            println!(
                "{}",
                default_listing(&rows, screen_columns(), &empty, merged)
            );
        }
        ThreadCommand::Drop { name } => {
            let id = ralph_server::chat::thread::find(
                &main,
                &name,
                ralph_core::chat_thread::Accepts::OPEN_OR_PARKED,
            )?;
            let dropped = drop_thread(&main, &id, || thread_workers(&main, &id))
                .map_err(|refused| refused.line(&label_in(&thread_dir(&main, &id), &id)))?;
            println!("{dropped}");
        }
        ThreadCommand::Merge { name, view: true } => {
            let id = ralph_server::chat::thread::find(
                &main,
                &name,
                ralph_core::chat_thread::Accepts::OPEN,
            )?;
            let label = label_in(&thread_dir(&main, &id), &id);
            let message = view_thread(&main, &id, || thread_workers(&main, &id))?;
            let output = view_posted_message(&label, &message);
            println!("{output}");
            record_cli_merge(&main, &id, &label, &merge_line(&id, true), &output);
        }
        ThreadCommand::Merge { name, view: false } => {
            let id = ralph_server::chat::thread::find(
                &main,
                &name,
                ralph_core::chat_thread::Accepts::OPEN,
            )?;
            ralph_server::config::set_store_layer(&main);
            let dir = thread_dir(&main, &id);
            let label = label_in(&dir, &id);
            let curator = Curator {
                kind: CallSite::Merge,
                store: &dir,
                run: None,
                timeout: MERGE_TIMEOUT_SECS,
            };
            let message = merge_thread(
                &main,
                &id,
                || thread_workers(&main, &id),
                &mut |prompt: &str| run_curator(prompt, &curator),
            )?;
            let output = settle_done(&label.with_id(id.as_str()), AutoMode::Merge, &message);
            println!("{output}");
            record_cli_merge(&main, &id, &label, &merge_line(&id, false), &output);
        }
        ThreadCommand::Park { name } => {
            let id = ralph_server::chat::thread::find(
                &main,
                &name,
                ralph_core::chat_thread::Accepts::OPEN,
            )?;
            park_thread(&main, &id, || thread_workers(&main, &id))?;
            let label = label_in(&thread_dir(&main, &id), &id);
            println!("{}", parked_message(&label, &id));
        }
        ThreadCommand::Revive { name } => {
            let id = ralph_server::chat::thread::find(
                &main,
                &name,
                ralph_core::chat_thread::Accepts::PARKED,
            )?;
            revive_thread(&main, &id)?;
            println!(
                "{}",
                revived_message(&label_in(&thread_dir(&main, &id), &id))
            );
        }
        ThreadCommand::Log => graph::print_log(&main, screen_columns())?,
        ThreadCommand::Pull { name } => {
            let id = ralph_server::chat::thread::find(
                &main,
                &name,
                ralph_core::chat_thread::Accepts::OPEN,
            )?;
            println!("{}", pull_thread(&main, &id)?);
        }
    }
    Ok(())
}
