# ralph wire

User manual: [docs/guide/ralph-wire.md](../guide/ralph-wire.md).

## Proxy behaviour

- One thread and one connection per call; the connection closes after each response.
- Method, path, query, and body go upstream unchanged. Hop-by-hop headers and `host` are dropped. Other headers, including `accept-encoding` and credentials, are forwarded as given.
- A path that does not start with `/` gets 400 and goes nowhere. A request body over 32 MiB gets 413 and is not forwarded (the Messages API limit is 32 MB; Batch and Files uploads over 32 MiB are refused by the proxy).
- Response capture stops at 32 MiB while the relay continues; the call is marked `INCOMPLETE` with a truncation error. Responses to `HEAD` and with status 1xx, 204, or 304 relay no body.
- Live rows stop if stdout closes; recording continues.
- Redirects are not followed and bodies are not decompressed. The response is streamed to the client chunk by chunk and copied into a buffer.
- Decoding happens after the response: gzip and deflate are decoded; `br` and `zstd` are recorded as an `Unsupported` decode error with usage `missing`.
- Client disconnect or a ralph reset records the call as incomplete. Ctrl-C, SIGTERM, or SIGHUP accepts no new calls, waits up to 2 seconds for calls already started, then records any still open as incomplete (`INCOMPLETE: interrupted`) and exits. An unreachable upstream returns 502 and records the error.
- A request header with non-ASCII bytes is refused by `tiny_http`, which closes the connection with an empty reply. The call reaches neither the provider nor `calls.jsonl`.
- `metadata.user_id` is stored as `<redacted>` in both `facts.params` and `request_body`; the forwarded bytes are unchanged.

## Using it with chat

Start `ralph wire`, export the printed variable in the shell that will run `ralph chat`, then start the chat. The persistent claude process inherits it at spawn and respawns with ralph's env on a reset (`reset_reason` returns a reason), so all turns route through the proxy. Records carry no turn ids; correlate them with `usage.jsonl` by time.

Workers started in tmux get the environment of the tmux server, not the chat shell. Export the variable before the tmux server starts, or their traffic is not recorded.
