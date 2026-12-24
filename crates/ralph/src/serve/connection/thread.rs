use super::*;
use crate::chat::thread::{label_in, thread_dir, thread_workers};
use crate::chat::thread_cmd::{merge_line, record_cli_merge, run as run_thread, ThreadEnv};
use crate::serve::open::open_thread;
use ralph_core::chat_thread_table::ThreadLive;
use ralph_core::serve_close::Consent;

pub(super) fn thread(host: &Host, op: ThreadOp, consent: Consent) -> ServerMsg {
    if needs_consent(&op) && consent == Consent::No {
        return ServerMsg::Error {
            message: "not confirmed: answer y at the question first".to_string(),
        };
    }
    let result = match op {
        ThreadOp::Open(opts) => open_thread(host, &opts),
        op => remote_ops::resolve_op(&host.store_dir, &op)
            .and_then(|resolved| {
                step(
                    &host.supervisor,
                    &config_root(&host.store_dir),
                    Input::Thread(resolved),
                )
            })
            .and_then(|effects| {
                let op = permit_thread(&effects)?;
                drive(host, effects).map_err(|e| e.to_string())?;
                Ok(op)
            })
            .and_then(|op| run_thread_op(host, &op, consent)),
    };
    match result {
        Ok(message) => ServerMsg::Done { message },
        Err(message) => ServerMsg::Error { message },
    }
}

fn needs_consent(op: &ThreadOp) -> bool {
    match op {
        ThreadOp::Drop(_) | ThreadOp::Merge { view: false, .. } => true,
        ThreadOp::Merge { view: true, .. }
        | ThreadOp::Ls { .. }
        | ThreadOp::Open(_)
        | ThreadOp::Pull(_)
        | ThreadOp::Park(_)
        | ThreadOp::Revive(_) => false,
    }
}

fn run_thread_op(host: &Host, op: &ThreadOp<ThreadId>, consent: Consent) -> Result<String, String> {
    let main = config_root(&host.store_dir);
    let env = ThreadEnv {
        store_dir: &host.store_dir,
        current: None,
        harness: host.harness(),
        live: &|_| ThreadLive::Idle,
        mid_turn: false,
        width: 80,
        display: None,
        notice: &|_| {},
        curate: &|prompt, curator| crate::run_curator(prompt, curator),
    };
    let ref_op = op.map_name(ThreadRef::of);
    let merge = match op {
        ThreadOp::Merge { name, view } => {
            Some((name, *view, label_in(&thread_dir(&main, name), name)))
        }
        _ => None,
    };
    let mut confirmed = |_: &str| Some(consent == Consent::Yes);
    let message = run_thread(&ref_op, &env, &mut confirmed, &|name| {
        thread_workers(&main, name)
    })?;
    if let Some((name, view, label)) = merge {
        record_cli_merge(&main, name, &label, &merge_line(name, view), &message);
    }
    Ok(message)
}
