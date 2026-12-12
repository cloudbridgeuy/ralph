use super::context::{ansi, RenderContext};
use ralph_core::stream::blocks::{CloseMode, WorkerCall, WorkerOp, WorkerReply};

pub(crate) fn render_worker_call(ctx: &RenderContext, call: &WorkerCall) -> String {
    let (head, details) = match call {
        WorkerCall::Spawn {
            id,
            harness,
            model,
            phase,
            task,
            ticket,
            repo,
            lane,
        } => {
            let mut head = format!("Spawn worker {id} · {}", harness.as_str());
            if let Some(phase) = phase {
                head.push_str(&format!(" · {}", phase.as_str()));
            }
            if let Some(model) = model {
                head.push_str(&format!(" · {model}"));
            }
            let mut details = format!("    {task}\n");
            if let Some(ticket) = ticket {
                details.push_str(&format!("    ticket: {ticket}\n"));
            }
            if let Some(repo) = repo {
                details.push_str(&format!("    repo: {repo}\n"));
            }
            if let Some(lane) = lane {
                details.push_str(&format!("    lane: {lane}\n"));
            }
            (head, details)
        }
        WorkerCall::Close { id, mode } => (
            format!(
                "Close worker {}{id}",
                if *mode == CloseMode::Abandon {
                    "[ABANDON] "
                } else {
                    ""
                }
            ),
            String::new(),
        ),
        WorkerCall::Invalid { .. } => ("Invalid worker call".to_string(), String::new()),
    };
    if ctx.terminal {
        format!("{}▶ {head}{}\n{details}", ctx.tools.name_fg(), ansi::RESET)
    } else {
        format!("> {head}\n{details}")
    }
}

pub(crate) fn render_worker_reply(
    ctx: &RenderContext,
    reply: &WorkerReply,
    is_error: bool,
) -> String {
    let op = match reply.op {
        WorkerOp::Spawn => "spawn",
        WorkerOp::Close => "close",
    };
    let id = reply.id.as_ref().map(|id| id.as_str());
    let raw = reply.content.as_deref().unwrap_or("");
    let prefix = id.map(|id| match reply.op {
        WorkerOp::Spawn => format!("Worker {id} started in "),
        WorkerOp::Close => format!("Closed worker {id}: "),
    });
    let success = (!is_error)
        .then(|| {
            prefix
                .as_deref()
                .and_then(|prefix| raw.strip_prefix(prefix))
                .filter(|tail| !tail.trim().is_empty())
        })
        .flatten();
    let name = id
        .map(|id| format!("worker {id}"))
        .unwrap_or_else(|| "worker".to_string());
    let head = if is_error {
        format!("ERR {op} {name}")
    } else if success.is_some() {
        format!(
            "OK {name} {}",
            if reply.op == WorkerOp::Spawn {
                "started"
            } else {
                "closed"
            }
        )
    } else {
        format!("{op} {name}")
    };
    let clean: String = success
        .unwrap_or(raw)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let detail = if clean.trim().is_empty() {
        "(no output)"
    } else {
        clean.trim()
    };
    if ctx.terminal {
        let color = if is_error {
            ctx.tools.error_fg()
        } else {
            ctx.tools.name_fg()
        };
        format!("{color}{head}{}\n    {detail}\n", ansi::RESET)
    } else {
        format!("{head}\n    {detail}\n")
    }
}
