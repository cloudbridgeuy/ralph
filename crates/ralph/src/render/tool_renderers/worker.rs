use super::context::{ansi, RenderContext};
use ralph_core::stream::blocks::{CloseMode, WorkerCall, WorkerOp, WorkerReply};
use ralph_core::worker::TargetRequest;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

fn fit(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_string();
    }
    if width == 0 {
        return String::new();
    }
    let mut used = 0;
    let mut out = String::new();
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0);
        if used + w >= width {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

fn rows(text: &str, width: usize) -> String {
    if width == 0 || text.is_empty() {
        return String::new();
    }
    let indent = width.saturating_sub(1).min(4);
    let room = width - indent;
    let mut lines = Vec::new();
    'sources: for source in text.lines() {
        let mut line = String::new();
        let mut used = 0;
        for ch in source.trim().chars() {
            if lines.len() > 4 {
                break 'sources;
            }
            let w = ch.width().unwrap_or(0).max(1);
            if w > room {
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                    used = 0;
                }
                lines.push("…".to_string());
                continue;
            }
            if used + w > room {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            line.push(ch);
            used += w;
        }
        if !line.is_empty() {
            lines.push(line);
        }
    }
    if lines.len() > 4 {
        let last = text
            .lines()
            .rfind(|s| !s.trim().is_empty())
            .unwrap_or("")
            .trim();
        let mut start = last.len();
        let mut used = 0;
        for (offset, ch) in last.char_indices().rev() {
            used += ch.width().unwrap_or(0).max(1);
            if used > room {
                break;
            }
            start = offset;
        }
        lines.truncate(2);
        lines.push("…".to_string());
        lines.push(
            if start == last.len() {
                "…"
            } else {
                &last[start..]
            }
            .to_string(),
        );
    }
    lines
        .into_iter()
        .map(|line| format!("{}{line}\n", " ".repeat(indent)))
        .collect()
}

pub(crate) fn render_worker_call(ctx: &RenderContext, call: &WorkerCall) -> String {
    let (head, details) = match call {
        WorkerCall::Spawn {
            id,
            harness,
            model,
            phase,
            task,
            ticket,
            target,
        } => {
            let mut head = format!("Spawn worker {id} · {}", harness.as_str());
            if let Some(phase) = phase {
                head.push_str(&format!(" · {}", phase.as_str()));
            }
            if let Some(model) = model {
                head.push_str(&format!(" · {model}"));
            }
            let mut details = format!("{task}\n");
            if let Some(ticket) = ticket {
                details.push_str(&format!("ticket: {ticket}\n"));
            }
            match target {
                TargetRequest::InPlace { dir } => {
                    head.push_str(" · in place");
                    if let Some(dir) = dir {
                        details.push_str(&format!("folder: {dir}\n"));
                    }
                }
                TargetRequest::Auto { repo } | TargetRequest::Lane { repo, .. } => {
                    if let Some(repo) = repo {
                        details.push_str(&format!("repo: {repo}\n"));
                    }
                    if let TargetRequest::Lane { lane, .. } = target {
                        details.push_str(&format!("lane: {lane}\n"));
                    }
                }
            }
            (head, details)
        }
        WorkerCall::Close { id, mode } => {
            let label = if *mode == CloseMode::Abandon {
                "[ABANDON] "
            } else {
                ""
            };
            let head = format!("Close worker {label}{id}");
            let head = if head.width() + 2 > ctx.width {
                format!("Close {label}{id}")
            } else {
                head
            };
            (head, String::new())
        }
        WorkerCall::Invalid { .. } => ("Invalid worker call".to_string(), String::new()),
    };
    let head = fit(
        &format!("{} {head}", if ctx.terminal { "▶" } else { ">" }),
        ctx.width,
    );
    let details = rows(&details, ctx.width);
    if ctx.terminal {
        format!("{}{head}{}\n{details}", ctx.tools.name_fg(), ansi::RESET)
    } else {
        format!("{head}\n{details}")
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
    let head = fit(&head, ctx.width);
    let detail = rows(detail, ctx.width);
    if ctx.terminal {
        let color = if is_error {
            ctx.tools.error_fg()
        } else {
            ctx.tools.name_fg()
        };
        format!("{color}{head}{}\n{detail}", ansi::RESET)
    } else {
        format!("{head}\n{detail}")
    }
}
