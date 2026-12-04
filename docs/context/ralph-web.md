# ralph web Command

User manual: [docs/guide/ralph-web.md](../guide/ralph-web.md).

## Token

- `ralph web` makes a new token at each start. The token has 32 lowercase hex characters from `/dev/urandom`.
- A request can carry the token in one of three places. The first one found is used:
  1. `Authorization: Bearer <token>`
  2. the `token=` query parameter
  3. the `ralph_token_<port>` cookie. A request can have many `Cookie` headers and many cookies with this name. One matching value is enough. Quotes around a value are removed.
- The cookie name holds the bound port. A browser does not scope cookies by port. With one name, a second `ralph web` run on 127.0.0.1 would overwrite the cookie of the first run. A cookie of another port is not accepted.
- The cookie is `HttpOnly; SameSite=Strict; Path=/`. It has no `Max-Age`, so it lasts until the browser session ends.
- A browser sends every `ralph_token_<port>` cookie to every port on 127.0.0.1. Cookies are not scoped by port. Any other local HTTP service on 127.0.0.1 can read the token of a running `ralph web`. The token ends when `ralph web` stops.
- The compare takes the same time for every wrong value of the same length.
- The `token=` value is not URL-decoded. The token is hex, so it needs no decoding. A percent-encoded value does not match.
- Every request needs the token, also a request for an unknown path.

## Loopback rule

Loopback only is the default. `--tailscale` adds one address; see [Tailscale](#tailscale).

- `ralph web` binds only to an address in the `BindPolicy`. `BindPolicy::loopback()` allows `127.0.0.1` and `::1`. It is the only place that holds these values. The shell reads the bind address from `BindPolicy::primary()` and the host names from `bind_hosts()`. An IPv6 host is written as `[::1]:<port>`.
- `bind()` checks the requested address. It binds. Then it checks the address that the OS bound.
- Any other address is refused with an error that names the address.
- A busy port gives `could not bind 127.0.0.1:<N>: <os error>`.
- On macOS, the bind to `127.0.0.1:<N>` can succeed while another process holds `0.0.0.0:<N>` with `SO_REUSEADDR`. `ralph web` does not detect this. Use `--port 0` to avoid it.

## Tailscale

`ralph web --tailscale` serves on the Tailscale IPv4 address too. Without the flag the server is loopback only: `BindPolicy::loopback()` is unchanged.

Detection:
- `ralph web` runs `tailscale ip`. It tries `tailscale` on PATH first. Then it tries `/Applications/Tailscale.app/Contents/MacOS/Tailscale`.
- It never guesses the address from 100.64.0.0/10. That range is shared CGNAT space. The address that `tailscale ip` reports must be in 100.64.0.0/10. Any other address exits with 1 and an error that names the range.
- It uses the first IPv4 address. It ignores IPv6 and extra addresses.
- It exits with 1 and no fallback to loopback only when:
  - Tailscale is not installed. The error names both paths.
  - Tailscale is stopped or logged out. The error shows the first stderr line.
  - Tailscale reports no IPv4 address.
- `tailscale status --json` gives the MagicDNS FQDN (`Self.DNSName`). The machine name is the first label of that FQDN. `ralph web` does not use `Self.HostName`. If it fails, `ralph web` prints a warning and allows only the IP.

Bind:
- The servers bind `127.0.0.1` and exactly the reported IP, on the same port. With port 0, the second bind uses the port of the first.
- The policy is `BindPolicy::loopback_and(ip)`. `bind()` checks it before and after the bind.
- There are two servers on two threads. They share one token and one stop predicate. If one fails, both stop.
- Allowed Host values, each with `:<port>`: `127.0.0.1`, `localhost`, the IP, the machine name and the FQDN. The compare is case-insensitive. Any other name gets 403, which stops DNS rebinding.
- The start output lists the URLs: loopback, the Tailscale IP and the FQDN when known. Each has `?token=`.
- A stable port helps the tailnet URL: set `[web] port` (see [Port](../guide/ralph-web.md#port)).

Risk:
- The traffic is plain HTTP inside WireGuard. A browser treats it as an insecure context. The cookie cannot have the `Secure` attribute.
- The cookie and URL token work as before. `ralph web` does not read Tailscale identity headers.
- Every device that the tailnet ACLs allow can reach the server, shared nodes included. Only the token stands between them and the data.
- If writes need per-user identity, use `tailscale serve` instead.

## Routes

| Request | Answer |
|---------|--------|
| more than 8 requests in progress | 503 `{"error":"busy"}`, checked first, before Host and token |
| wrong Host | 403 `{"error":"forbidden host"}` |
| no token or wrong token | 401 `{"error":"unauthorized"}` |
| `GET /api/health` | 200 `{"status":"ok","version":"<version>"}` |
| other method on `/api/health` | 405 with `Allow: GET` |
| `POST /api/render` with `application/json` and `{"markdown": "<text>"}` | 200 `{"html":"<r-prose>…</r-prose>"}` from `render_markdown()`, with `no-store`, `nosniff` and `no-referrer` |
| `POST /api/render` with another content type | 415 `{"error":"unsupported media type"}`; `; charset=utf-8` and any case are accepted |
| `POST /api/render` with invalid JSON, no `markdown`, a non-string `markdown` or a non-UTF-8 body | 400 `{"error":"bad request"}` |
| other method on `/api/render` | 405 with `Allow: POST` |
| `GET /` with a valid `?token=` | 302 to `/` with `Set-Cookie` |
| `GET /` with the cookie or Bearer token | 200 `text/html` shell, with a `Content-Security-Policy` |
| `GET /assets/app.css` | 200 `text/css`; the build joins `assets/css/*.css` in a fixed order |
| `GET /assets/geist-mono.woff2` | 200 `font/woff2` |
| other method on `/` or `/assets/*` | 405 with `Allow: GET` |
| `GET /catalogue` | 200 `text/html` page with the same headers and CSP as the shell |
| other method on `/catalogue` | 405 with `Allow: GET` |
| `GET /tokens.css` | 200 `text/css; charset=utf-8` with `Cache-Control: no-store` |
| other method on `/tokens.css` | 405 with `Allow: GET` |
| `GET /api/memory` with `?thread=` and `?node=` | 200 root nodes of the memory tree (`{thread, entries, nodes, stats}`), or with `node` one zoom step (`{thread, node, path, children}`); every node has `folded` and `stats`; a leaf root node also has `entry`; see [Memory routes](../guide/ralph-web.md#memory-routes); `after` and `limit` are ignored |
| `GET /api/memory/entries` with `?thread=`, `?after=` and `?limit=` | 200 `{thread, entries, items, next_after}`; `limit` defaults to 50, is at most 200 and `0` is 400; `next_after` is `null` on the last page; `node` is 400 |
| `GET /api/memory/threads` | 200 `{store, threads: [{name, parked, merged}]}` sorted by name; `store` is the last component of the store path (`store` when there is none), never the full path, and the shell header shows it with a `read-only` badge; any key other than `token` is 400 |
| bad `thread`, `node`, `after` or `limit`, an unknown or repeated key, or bad percent-encoding on a memory route | 400 `{"error":"<reason>"}` |
| unknown thread, or `node` past the last entry | 404 `{"error":"not found"}` |
| memory store missing or unreadable | 500 `{"error":"memory unavailable"}`, with no path and no system text |
| other method on a memory route | 405 with `Allow: GET` |
| `GET /api/threads` | 200 `{store, rows}` with one row for each line of the threads table; see [Threads route](../guide/ralph-web.md#threads-route) |
| any query key but `token` on `/api/threads` | 400 `{"error":"unknown query key"}` |
| store unreadable on `/api/threads` | 500 `{"error":"threads unavailable"}`, with no path |
| other method on `/api/threads` | 405 with `Allow: GET` |
| `GET /api/workers`, `GET /api/schedules`, `GET /api/watches` | 200 `{"store","rows"}`; see [Workers, schedules and watches](../guide/ralph-web.md#workers-schedules-and-watches) |
| other method on those three routes | 405 with `Allow: GET` |
| other path | 404 `{"error":"not found"}` |

The 503 is the only answer that does not pass the Host and token checks. The server sends it before `route()` runs, so a request without a token also gets it. The other rows apply in the order shown, after the 503 row.

Every answer has `Cache-Control: no-store`. Every answer is JSON, except `/tokens.css`, `/catalogue`, the embedded assets and the 302 hand-off (it has no body). `/tokens.css` needs the token like every route, after the Host check. The health answer does not show the store path.

## Config route and screen

`GET /api/config` reads the merged `config.toml` (global file, then the store file, then environment overrides) once for each request and writes nothing. It takes no parameters.

| Answer | When |
|--------|------|
| 200 `{"store":"<name>","rows":[{"section","key","value","source","redacted"}]}` | the config loads; `store` is the last path component only, not a path, with no parent directory; it is intended (the shell header shows it, GUZ-1816) and the token gates it, as for the other routes; `source` is `default`, `global`, `store` or `env` |
| 404 `{"error":"store not found"}` | the store directory is missing |
| 422 `{"error":"config invalid","why":"<text>"}` | the config has an error; `why` is always the fixed text ``config.toml has an error; run `ralph config check` ``, never the error text |
| 500 `{"error":"config unavailable"}` | the file cannot be read or serialised |
| other method | 405 with `Allow: GET` |

Redaction: a row has `redacted: true` and its value is the text `[redacted]` when any of these holds.

- The value comes from an environment override.
- The key is on the redact list: commands (`workers.shell`, `chat.editor`, `chat.send_it_verify`, `chat.view_pager`), paths (`chat.worktree_dir`, `claude.config_dir`, `usage.ledger`), prompts (`chat.prompt_file`, `chat.append_prompt_files`, `chat.empty_prompt`), `chat.skills`, MCP servers (`chat.mcp_servers`), and any key with a `sandbox` segment or a segment that starts with `permission`.
- The key is not on the safe list.
- A value or a key segment fails its field rule.

Field rules:

- Loose fields use a charset allow-list. They are `*.model` (except the formats below), `*.effort`, `*.harness`, `chat.name`, `chat.edit_mode`, `changes.pager`, `wire.prices.<name>` and the like. Each string, and each string in an array, is served only when every character is a letter, a digit or one of `.` `_` `:` `-`. The value has 64 characters or fewer. Each piece between non-alphanumeric characters has 24 characters or fewer. No piece of 8 or more characters mixes letters and digits. No run of hex-only pieces reaches 32 characters. Anything else is hidden, including spaces, quotes, `/`, `=`, `@`, `~`, `\`, `$`, `%`, `!`, `#` and non-ASCII characters. The charset has no path characters, so path shapes cannot pass.
- `web.font` and `mermaid.style.font_family*` also allow space, `,` and `"` (120 characters or fewer).
- `changes.diff_args` also allows `=`. It is the only field with a marker check: a value that holds `key=`, `token=`, `password=` or `secret=` in any case is hidden.
- The numeric settings `chat.reset_turns`, `chat.reset_tokens` and `chat.worker_quiet_secs` are number-only: text, arrays and tables are hidden.
- `tickets.*` takes the loose charset, but the value must not be empty.
- `theme.name`, `theme.agent`, `theme.assistant.code` and `theme.agent.code` take a name: 40 characters or fewer, the first character a letter or a digit, then letters, digits, spaces, `.`, parentheses and `-`. A name also passes the piece rules.
- Other `theme.*`, `mermaid.style.*` and `web.ansi_*` take a colour: `#` and 3, 4, 6 or 8 hex digits; `rgb()`, `rgba()`, `hsl()` or `hsla()` with digits, `.`, `%`, `,` and spaces; a lowercase word of 24 characters or fewer (lowercase letters, `_` and `-`, starting with a letter); or an index of 1 to 3 digits.
- `mermaid.style.palette` and `mermaid.style.curve` take a word: 24 characters or fewer, starting with a letter, then letters, digits and `-`, with the piece rules.
- `workers.view` and `workers.pr_provider` take their enum words.
- Strings in `mermaid.style.config` must be a colour, a word, a number of digits and `.` (12 characters or fewer) or a TOML datetime.

Format fields:

- Base name rule: the first character is a letter or a digit, the rest are letters, digits and `.` `_` `:` `-`. A whole value has 64 characters or fewer, no `..`, and the piece rules.
- `opencode.model` is one name or two names joined by one `/`.
- `claude.model` and `chat.claude.model` are a name with an optional alias suffix: `[`, 1 to 3 digits, `k` or `m`, then `]`, as in `opus[1m]`. The 64-character and piece rules apply to the name before the suffix.
- `chat.worker_base` is 1 to 3 names joined by `/`. No `..` is allowed, and a part must not contain `:` and must not end with `.` or `.lock`.
- A TOML datetime is ASCII and 35 characters or fewer. It is a date (`2024-01-02`), a date and time (`T`, `t` or a space between them, optional fraction of 1 to 9 digits, optional `Z` or `+hh:mm` or `-hh:mm` offset), or a time only (`hh:mm:ss`, optional fraction, no offset). The fields are range checked: month 01-12, day 01-31, hour 00-23, minute 00-59, second 00-60, offset hour 00-23 and offset minute 00-59.

Keys:

- Map keys use the same check as loose values: the charset, the 24-character piece cap, no mixed piece of 8 or more, and the hex-run cap of 32. This holds for keys under `theme.*`, `mermaid.style.colors.*`, `mermaid.style.config.*`, `wire.prices.*` and `tickets.*`, and for object keys inside values at any depth, also inside arrays.
- The part of a row key after that prefix counts as one string with its dots. It is not empty and has 64 characters or fewer, and an empty segment fails. Each object key is not empty and has 64 characters or fewer.
- A key that fails redacts the row.
- A key is masked when a key segment fails its check, or when the key is not on the safe list, has more than 2 segments and is not a declared nested name. A masked key keeps only its section: everything after the section is hidden, field name included. The names `chat.claude.permission_mode` and `ask.claude.permission_mode` are declared nested names and are exempt from this masking. Their key is shown. Their value is still hidden, because permission keys are on the redact list.
- A masked key is served as `[redacted-N]` in the same section. N counts the masked rows of that section in output position. It shows no key text and no key length.
- The rows come in sorted key order, so the place of a masked row among the other rows still shows roughly where the hidden key sorts. The row count shows how many fields the hidden entries set.
- A key with a sensitive segment redacts the row even under a safe prefix such as `wire.prices.`.

Known limits: the allow-list hides shape, not meaning.

- A short secret that meets every cap can pass: a lowercase word, a name or word of 24 characters or fewer, a piece of fewer than 8 characters that mixes letters and digits, or such pieces joined by `.` `_` `:` `-` up to 64 characters.
- A relative path such as `projects/acme` can pass as a `chat.worker_base` git ref. A value such as `name/name` passes as an `opencode.model` id. These are the same kind of limit as the short secret.
- A piece of digits only passes up to 24 characters (a 24-digit piece is served), but two such pieces that reach 32 hex characters together are hidden. A UUID, or a hex string of 32 or more characters, is hidden even when it is not a secret.
- `theme.name` and the code-theme fields take the name grammar with spaces, so a short phrase such as `my pass hunter2` can pass.
- Font fields take up to 120 characters, with the piece caps.
- A JSON number in `mermaid.style.config` is served at any size. Inside `rgb()`, `rgba()`, `hsl()` and `hsla()` the digits, `.`, `%`, `,` and spaces have no length cap.
- Booleans and null are always safe, and numbers are safe except in a hidden field.

The rule is `crates/ralph_server/src/config/redact.rs`, with the field rules in `redact_shapes.rs`, `redact_shapes/charset.rs` and `redact_shapes/formats.rs`. The handler is `crates/ralph_api/src/config_api.rs`.

The shell shows the route as the sixth tab, `#/config`. It opens with the breadcrumb `config`, the precedence `default < global < store < env` at the right in 12px muted, and a stat line: "N settings · default N · global N · store N · env N · hidden N". A pure function, `configStatLine`, builds the line. The sections sit in a two-column grid of `r-box`, one box for each section with the row count in the border. The grid has one column at 760 px and below. Each row is an `r-kv` line with the key, the value and the source as 12px right-aligned text, not a pill. A redacted row shows an outline `hidden` pill. A value wraps after a comma, so a hex list such as `ansi_dark` does not break inside a token. No rows give an `r-empty` "No settings." with the chip `ralph config show`. A failed load gives an `r-error` with the status-code pill, "Config did not load.", the `why` text, a retry button and the chip `ralph config check`. The contract is `crates/ralph_api/tests/config_screen_contract.rs`.

The config sources depart from DESIGN.md 4.6. The `default` source is `--r-muted` and the sources `global`, `store` and `env` are `--r-ink`. The design uses `--r-faint` for `default`, but faint text fails 4.5:1 (see the tokens.css section).

## Embedded assets

- The files in `crates/ralph_api/assets/` are in the binary through `include_bytes!`. There is no build step.
- The CSP is `default-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`. Assets also send `Referrer-Policy: no-referrer` and `X-Content-Type-Options: nosniff`.
- The shell loads one style sheet, `/assets/app.css`, and one script, `/app.js` (`threads.js` then `app.js`, joined by `concat!` in `assets.rs`; `<script src="/app.js" defer>`, same origin, so the CSP is unchanged: no `'unsafe-inline'`). It has no inline script and no `style=`. Its nav links use `#/name`.
- The font is the full variable font Geist Mono (`GeistMono[wght].woff2`) from vercel/geist-font tag v1.9.2, unchanged. It is not a latin-only subset. The repo name has no brackets: `fonts/geist-mono.woff2`.
- `fonts/NOTICE` records the tag, the source path and the SHA-256. `fonts/OFL.txt` is the upstream licence. `ralph licenses` prints both.
- The `[web]` font default starts with `"Geist Mono"`.
- `cargo xtask lint` runs a colour lint on `assets/`. It refuses raw colours, named colours (also in custom properties), `var()` outside `--r-*`, any `--r-*` definition (tokens come only from `/tokens.css`) and custom elements that are not one of the 14 allowed primitives. All fourteen are built: r-box, r-rule, r-table, r-kv, r-tree, r-pill, r-status, r-empty, r-error, r-spinner, r-spark, r-code, r-prose and r-graph. It skips binary assets (woff, woff2, png, jpg, jpeg, gif, ico, webp). It refuses `.svgz` files, because it cannot scan gzipped SVG; use plain `.svg`. A file that is not UTF-8, or that it cannot read, fails the lint. It does not scan `url(...)` contents or comments (`/* */`, and `//` in `.js` and `.mjs` only), and it does not read a css id selector such as `#add` as a hex colour. A `color-mix()` may take a `var(--r-*)` token as its percentage. In `.css` files it judges each declaration as one statement, even when it spans lines; HTML `style=` and `<style>` content stay judged line by line.
- `css/memory.css` holds the memory screen rules and joins `app.css` after `css/responsive.css`. The test `css_files_stay_under_1000_lines` keeps every CSS file under 1,000 lines.
- `css/threads.css` holds the threads screen rules and joins `app.css` after `css/memory.css`. The `.drop-1`, `.drop-2` and `.drop-3` classes hide table columns at 1180px, 1000px and 760px.
- `css/memory.css` classes: `.tabs`, `.crumbs`, `.statline`, `.split`, `.detail`, `.summary`, `.pager` and `kbd`, plus the selected tree row and the focus rings. Read the file for the rules.
- The colour lint scans every file that `git ls-files` lists under `assets/`. An untracked file is not scanned until `git add`.
- A body of 32 KB or more goes out with chunked transfer encoding. The test client decodes it.

## Catalogue fixture

`cargo xtask catalogue --store <DIR> --out crates/ralph_api/fixtures/catalogue.json` derives the fixture. Run it on a copy of a store, not on the live store. The command only reads the store.

- It reads `usage.jsonl` for the cost series, durations, and turn and nap counts. It reads `log.jsonl` for role counts only. It reads the files in `status/` for titles.
- It keeps counts, durations, whole-dollar costs for each day (the last 60 days) and short titles. It drops paths, prompts, tool arguments and message bodies.
- A title with `/`, `\`, `@`, `sk-` or `token`, or with more than 200 characters, is dropped.
- `very_long_title_derived` is the longest real title, repeated to at least 300 characters.
- The command refuses to write a file that holds `sk-`, `/Users/`, `@` or `token`, or that is over 20 KB. A unit test checks the committed fixture for the same.

## Limits

- The server handles each request on its own thread. It runs at most 8 at the same time. The next one gets 503 at once.
- An authorised `POST /api/render` can announce a body under the cap (by `Content-Length` or chunked) and never send it. That request keeps its slot until the read timeout below closes it. Any other request gets its answer without a body read.
- tiny_http 0.12.0 runs one thread for each open connection: the accept loop in `Server::from_listener` hands each connection to `TaskPool::spawn`, which starts a new thread when none is free (`lib.rs:380`, `util/task_pool.rs:69-76`). An admitted stalled request costs two threads: the tiny_http connection thread and the handler thread that holds the slot. Past 8 requests in progress, a stalled request costs the connection thread and a thread that sends the 503. All of these threads end when the client closes the socket or a timeout fires.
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
- `crates/ralph_api/tests/tokens_contract.rs` does the same for `/tokens.css`. Its goldens are `crates/ralph_api/tests/golden/tokens_*.txt`.
- `crates/ralph_api/tests/render_contract.rs` does the same for `POST /api/render`. Its goldens are `crates/ralph_api/tests/golden/render_*.txt`: ok, a hostile `<script>` input, 400, 401, 403, 405, 413 and 415. The pure parse and response logic is in `crates/ralph_api/src/render_api.rs`.
- Every new route ships with golden cases. Change a golden only as a compatibility decision, and say so in the commit.
- A missing or different golden fails the test with a line diff.
- To write or refresh goldens, run `UPDATE_GOLDEN=1 cargo test -p ralph_api --test health_contract`. Read every changed file before you commit.
- `cargo xtask lint` runs these tests, because it runs `cargo test --all-targets`.

### Human approval

1. Run `cargo xtask shots check`.
2. Open `~/.local/share/ralph-shots/report/report.md` and the PNG files in `report/diff/`. Look at the current shot as well.
3. If a change is wanted, run `cargo xtask shots approve --baseline ~/.local/share/ralph-shots/baseline --current ~/.local/share/ralph-shots/current <NAMES>` or add `--all`.

Never approve with `--all` before you read the report.
