# ralph web Command

User manual: [docs/guide/ralph-web.md](../guide/ralph-web.md).

Chat `/web` owns a listener per client and validates the root store, including when started from a thread. It retains the view across same-root switches and closes and drops it on stop, root change or client exit. LAN access requires an explicit eligible private IPv4 address. LAN HTTP exposes the token, cookie and store data to network observers. Tailscale uses WireGuard. See [chat web](../guide/ralph-web.md#open-a-view-from-chat).

## Token

- A browser sends every `ralph_token_<port>` cookie to every port on 127.0.0.1. Cookies are not scoped by port. Any other local HTTP service on 127.0.0.1 can read the token of a running `ralph web`. The token ends when `ralph web` stops.

## Loopback rule

Loopback only is the default. `--tailscale` adds one address; see [Tailscale](#tailscale).

- On macOS, the bind to `127.0.0.1:<N>` can succeed while another process holds `0.0.0.0:<N>` with `SO_REUSEADDR`. `ralph web` does not detect this. Use `--port 0` to avoid it.

## Tailscale

`ralph web --tailscale` serves on the Tailscale IPv4 address too. Without the flag the server is loopback only: `BindPolicy::loopback()` is unchanged.

Risk:
- The traffic is plain HTTP inside WireGuard. A browser treats it as an insecure context. The cookie cannot have the `Secure` attribute.
- The cookie and URL token work as before. `ralph web` does not read Tailscale identity headers.
- Every device that the tailnet ACLs allow can reach the server, shared nodes included. Only the token stands between them and the data.
- If writes need per-user identity, use `tailscale serve` instead.

## Config route and screen

Rows that come from an environment variable are always hidden, whatever the key or value (`redacts` returns true when `from_env`).

`changes.diff_args` shows only listed git diff flags (`diff_flags.rs`). A flag value must be a listed word, such as `--color=always`, or a count of up to 4 digits with an optional `%`. A bare `--` shows. Bare words, pathspecs, unlisted flags and free-text values such as `--relative=<path>` hide the row.

A model id may have one `:`, and the tag after it must be `latest`, 1 to 3 digits, or a size such as `7b` or `0.5b`. So `qwen2.5:7b` and `...-v1:0` show, and `alice:hunter2` is hidden. This applies to every model key.

Known limits: the allow-list hides shape, not meaning.

- A short secret that meets every cap can pass: a lowercase word, a name or word of 24 characters or fewer, a piece of fewer than 8 characters that mixes letters and digits, or such pieces joined by `.` `_` `:` `-` up to 64 characters.
- A relative path such as `projects/acme` can pass as a `chat.worker_base` git ref. A value such as `name/name` passes as an `opencode.model` id. These are the same kind of limit as the short secret.
- A piece of digits only passes up to 24 characters (a 24-digit piece is served), but two such pieces that reach 32 hex characters together are hidden. A UUID, or a hex string of 32 or more characters, is hidden even when it is not a secret.
- `theme.name` and the code-theme fields take the name grammar with spaces, so a short phrase such as `my pass hunter2` can pass.
- Font fields take up to 120 characters, with the piece caps.
- A JSON number in `mermaid.style.config` is served at any size. Inside `rgb()`, `rgba()`, `hsl()` and `hsla()` the digits, `.`, `%`, `,` and spaces have no length cap.
- In `mermaid.style.config`, a TOML datetime is served when every field is in range. Its digits are a free carrier: the date and time fields, a fraction of up to 9 digits and an offset.
- Booleans and null are always safe, and numbers are safe except in a hidden field.

The rule is `crates/ralph_server/src/config/redact.rs`, with the field rules in `redact_shapes.rs`, `redact_shapes/charset.rs` and `redact_shapes/formats.rs`. The handler is `crates/ralph_api/src/config_api.rs`.

The config sources depart from DESIGN.md 4.6. The `default` source is `--r-muted` and the sources `global`, `store` and `env` are `--r-ink`. The design uses `--r-faint` for `default`, but faint text fails 4.5:1.

## Embedded assets

- The colour lint scans every file that `git ls-files` lists under `assets/`. An untracked file is not scanned until `git add`.
- The colour lint removes comments and CSS `url(...)` before it looks for colours. When it cannot tell what text is, it keeps the text, so it can give a false alarm but must not miss a colour. In JS, a `/` after `)`, `}`, `of`, `yield`, `await` or `let` can be a regex or a division, so the lint keeps the rest of that line, comments included. If that line can open a template or a block comment, it keeps the rest of the file. In HTML and SVG, a `<script>` body is read as JS and a `<style>` body as CSS. The rule is `xtask/src/lint/web_colour_scan.rs`. `xtask/src/lint/web_colour_corpus.rs` holds every input that hid a colour in the past.
- A body of 32 KB or more goes out with chunked transfer encoding. The test client decodes it.

## Catalogue fixture

`cargo xtask catalogue --store <DIR> --out crates/ralph_api/fixtures/catalogue.json` derives the fixture. Run it on a copy of a store, not on the live store. The command only reads the store.

## Limits

- The server handles each request on its own thread. It runs at most 8 at the same time. The next one gets 503 at once.
- An authorised `POST /api/render` can announce a body under the cap (by `Content-Length` or chunked) and never send it. That request keeps its slot until the read timeout below closes it. Any other request gets its answer without a body read.
- tiny_http 0.12.0 runs one thread for each open connection: the accept loop in `Server::from_listener` hands each connection to `TaskPool::spawn`, which starts a new thread when none is free (`lib.rs:411`, `util/task_pool.rs:69-76`). An admitted stalled request costs two threads: the tiny_http connection thread and the handler thread that holds the slot. Past 8 requests in progress, a stalled request costs the connection thread and a thread that sends the 503. All of these threads end when the client closes the socket or a timeout fires.
- The server reads a request body up to 256 KiB, and only for an authorised `POST /api/render`. It checks Host and token on the headers first. A request that fails a check, or that targets another path, gets its answer without a body read, so `Expect: 100-continue` gets no `100 Continue`. A `Content-Length` over the cap gets 413 `{"error":"too large"}` at once, without a body read, on every route and method, before the Host and token checks. The bytes read are checked again against the cap. The 413 comes after the 503 check and before the 403 and 401 checks, so it leaks nothing about auth. 
- Each connection has a 10 s read timeout and a 10 s write timeout (`Limits` in `server.rs`). They come from the vendored tiny_http `Timeouts` (`vendor/tiny_http`). They apply to loopback too. A stalled request body is closed by the read timeout.
- After a rejected request (401, 403 or 413), the handler thread drains the unread body. It releases the handler slot first, after the response is written and flushed (`Request::respond_then` in the vendored tiny_http). The drain stops after 64 KiB or 2 s since it started. It checks both between reads. The drain can run for about 12 s (2 s plus one 10 s read), but it holds no slot.
- The drain reads through a fixed 8 KiB buffer (the vendored `EqualReader` in `vendor/tiny_http/src/util/equal_reader.rs`). A huge declared `Content-Length` does not allocate that size.
- The server stops reading headers 10 s after the first request-line byte (`Limits.header`). The client gets 408 and a close. This applies to loopback too. Keep-alive idle time before the first byte does not count. The deadline is checked only after a byte arrives, so the real bound is the 10 s header deadline plus one 10 s read timeout, about 20 s.
- Known limit: a drain that stops early leaves the connection open (keep-alive). tiny_http drops a `Connection` header set on a response and does not close on it. The leftover body bytes can be parsed as the next request on that connection. Garbage gets a 400 and a close. A crafted body is routed and authenticated like any request, so it gives no auth bypass.
- Per-peer cap: a peer IP can have at most 2 draining rejected requests at a time. These are 401, 403, 413, and the 503 from the 8-request cap. The 8-request 503 is counted before routing. A peer whose request gets this 503 is counted, even if the request would have passed authentication. A count lasts until the response is written and the body drain ends. A further rejected request from that peer gets 503 `{"error":"busy"}`. This applies to the 8-request 503 too. The server closes that connection with no body drain, and the request is not counted. It holds no thread and no count after the write. A routed request that is not rejected (any status other than 401, 403 and 413) is never counted and never refused. A tailnet device has a 100.x IPv4 address and an `fd7a:` IPv6 address. The cap counts per IP address, so one device can have 4 draining rejected requests. The cap is in `admit.rs` and `server.rs`.
- Every accept error (for example `EMFILE`, `ENFILE`, `ENOMEM`, `ENOBUFS` or `ConnectionAborted`) waits 50 ms and retries. A good accept resets the count. The accept thread ends only on close. The log is throttled: it shows the first error of a streak and every 100th. Connections wait in the kernel backlog meanwhile. A connection whose `set_timeouts` or socket clone fails after accept is dropped alone.
- Loopback peers (127.0.0.0/8, `::1`, and IPv4-mapped loopback) and requests with no peer address are exempt from the per-peer cap. Their drain threads have no cap. The 8 slots no longer bound them, because the slot is released before the drain. Every drain runs in the `run_off_loop` thread of its request, not in the accept loop, for up to about 12 s. This includes the 8-request 503. Residual risk: no total thread cap exists. A tailnet peer can hold at most 4 draining rejected requests per device. A loopback peer has no limit.
- The close after a closing 503 is `Request::respond_and_close` in the vendored tiny_http. It shuts down the socket after the write. If the client is still sending, the close can send a TCP reset. The client may then see the reset and not the 503.
- A stalled request never blocks the stop check.

## Contract tests

- `crates/ralph_api/tests/health_contract.rs` starts the real server in a thread on 127.0.0.1 port 0. Each test has its own server and its own temp store, so tests run in parallel.
- The client is a raw `TcpStream` in `crates/ralph_api/tests/common/mod.rs`. It can set any `Host` header, send two `Cookie` headers, or send no `Host`.
- The test config uses the fixed version `0.0.0-test`. The version never changes a golden.
- Each case compares the answer to `crates/ralph_api/tests/golden/<case>.txt`. A golden holds the status, the stable headers (`Content-Type`, `Cache-Control`, `Allow`, `Location`, `Set-Cookie`, `Content-Security-Policy`, `Referrer-Policy`, `X-Content-Type-Options`) and the body.
- `crates/ralph_api/tests/shell_contract.rs` does the same for the shell, `/assets/*` and the cookie hand-off. The font test checks bytes, with no golden. Cookie names in goldens show as `ralph_token_<port>`.
- `crates/ralph_api/tests/tokens_contract.rs` does the same for `/tokens.css`. Its goldens are `crates/ralph_api/tests/golden/tokens_*.txt` and use a fixed response body. The CLI golden `crates/ralph/src/golden/tokens_default.css` checks the rendered default stylesheet. An asset test checks that its tokens reach a bundled CSS reader or belong to the ANSI table.
- `crates/ralph_api/tests/render_contract.rs` does the same for `POST /api/render`. Its goldens are `crates/ralph_api/tests/golden/render_*.txt`: ok, a hostile `<script>` input, 400, 401, 403, 405, 413 and 415. The pure parse and response logic is in `crates/ralph_api/src/render_api.rs`.
- Every new route ships with golden cases. Change a golden only as a compatibility decision, and say so in the commit.
- A missing or different golden fails the test with a line diff.
- To write or refresh goldens, run `UPDATE_GOLDEN=1 cargo test -p ralph_api --test health_contract`. Read every changed file before you commit.
- `cargo xtask lint` runs these tests, because it runs `cargo test --all-targets`.

## Human approval

1. Run `cargo xtask shots check`.
2. Open `~/.local/share/ralph-shots/report/report.md` and the PNG files in `report/diff/`. Look at the current shot as well.
3. If a change is wanted, run `cargo xtask shots approve --baseline ~/.local/share/ralph-shots/baseline --current ~/.local/share/ralph-shots/current <NAMES>` or add `--all`.

Never approve with `--all` before you read the report.
