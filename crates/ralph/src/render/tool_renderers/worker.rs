use super::context::{ansi, RenderContext};
use ralph_core::stream::blocks::{CloseMode, WorkerCall};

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
