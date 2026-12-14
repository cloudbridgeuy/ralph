use super::{pairs, section};

const SERVE_ROWS: &[(&str, &str)] = &[
    (
        "ralph serve --store <DIR>",
        "keep one chat store and its open threads running in the foreground on a private Unix socket (~/.ralph/run/serve-<key12>/serve.sock); unset RALPH_CHAT_STORE first",
    ),
    (
        "ralph serve --store <DIR> --print-socket",
        "print the Unix socket path for <DIR> to stdout and exit without creating directories or claiming locks",
    ),
    (
        "ralph chat --connect <SOCK>",
        "attach to a running serve locally or over an SSH-forwarded Unix socket (use ServerAliveInterval 15 / ServerAliveCountMax 3); Ctrl-D detaches without stopping serve",
    ),
    (
        "/web over --connect",
        "runs only on the host holding the store (bearer tokens stay off socket frames); for remote browsers, run standalone `ralph web --store <DIR>` on the serve host",
    ),
    (
        "Guide",
        "https://cloudbridgeuy.github.io/ralph/guide/ralph-serve.html (docs/guide/ralph-serve.md)",
    ),
];

pub(super) fn serve_help(width: usize) -> String {
    let mut out = String::new();
    section(
        &mut out,
        "ralph serve and ralph chat --connect",
        pairs(SERVE_ROWS),
        width,
    );
    out
}
