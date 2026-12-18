# ralph web Command

`ralph web [--store <DIR>] [--port <N>] [--tailscale]` serves a local HTTP API on 127.0.0.1. With `--tailscale` it also serves on the Tailscale IP of the machine. It runs in the foreground until Ctrl-C. It serves the embedded shell, its stylesheet and font, `GET /api/health`, `GET /api/config`, `GET /api/threads`, `POST /api/render` and `GET /tokens.css`.

## Open a view from chat

| Chat command | Action |
| --- | --- |
| `/web` | Print a loopback login link |
| `/web --tailscale` | Add the Tailscale IPv4 address |
| `/web --lan` | Warn and list eligible addresses without binding |
| `/web --lan <IP>` | Add one listed address, for example `/web --lan 192.168.1.20` |
| `/web --lan <IP> --tailscale` | Add both networks |
| `/web --tailscale --lan <IP>` | Add both networks in the other order |
| `/web stop` | Stop this client’s view |

Tailscale discovery needs a running Tailscale client and an IPv4 address. If discovery or any bind fails, the start fails without partial listeners.

The list includes active broadcast-capable private IPv4 interfaces, including virtual bridges. It excludes loopback, point-to-point, public, link-local, Tailscale and IPv6 addresses. Select a current address explicitly. A private address does not restrict who can reach it.

LAN HTTP is plaintext. Wi-Fi and LAN observers can see the token, cookie and store data. Tailscale uses WireGuard encryption, though authorized peers still need the token. Links can remain in terminal scrollback, recordings and browser history. Treat each link as a secret.

Links print only on a terminal. No browser opens automatically. Open a link in a browser. The login redirects to `/` and sets a cookie. The view serves the root store and its threads even when started from a thread. Repeat the same network scope to show the same links. To change scope, use `/web stop` first. A restart makes a new token and may choose a new port. The root store’s `[web] port` sets the port. Zero or an unset port selects a free port. An occupied fixed port makes the start fail.

The client owns the view. It survives same-root thread switches and closes. In direct chat, closing a thread returns to main while the view is active. A root change, listener failure, `/web stop` or client exit stops it. A same-store reconnect retains it. With `--connect`, the client requests the attached store through `Store` and serves it on the client host. No token goes to chat memory or the serve socket. This requires no change to the serve protocol or server.

The standalone `ralph web` command below runs separately in the foreground and uses its own store and options.

## Code Locations

| Component | File | Description |
|-----------|------|-------------|
| CLI args | `crates/ralph/src/cli/mod.rs` | `Web(WebArgs)`: `--store`, `--port`, `--tailscale` |
| Shell | `crates/ralph/src/web.rs` | `run()`: store, token, bind, print URL, serve |
| Tailscale shell | `crates/ralph/src/web_tailscale.rs` | `discover()`: runs `tailscale ip` and `tailscale status --json` |
| Tailnet parsing | `crates/ralph_api/src/tailnet.rs` | pure: `parse_ip_output()`, `parse_status_json()`, `pick_outcome()`, `TailnetError` |
| Tokens CSS | `crates/ralph_api/src/tokens.rs` | pure `tokens_css()`: the CSS text |
| Colour roles | `crates/ralph_api/src/roles.rs` | pure `role_lines()`: the colour role tokens |
| Tokens input | `crates/ralph/src/web_tokens.rs` | `render_tokens()`: theme slots and `[web]` to CSS |
| Token | `crates/ralph_api/src/token.rs` | `Token::generate()`, `Token::matches()`, `extract_tokens()` |
| Routes | `crates/ralph_api/src/route.rs` | pure `route()`: Host check, token check, paths |
| Bind rule | `crates/ralph_api/src/addr.rs` | `BindPolicy`, `check_bind()`, `allowed_hosts()` |
| Admit | `crates/ralph_api/src/admit.rs` | pure `admit()` and `MAX_HANDLERS`: the cap rule |
| Server | `crates/ralph_api/src/server.rs` | `bind()`, `serve()` on tiny_http |
| Assets | `crates/ralph_api/src/assets.rs` | embedded table: `find()` |
| Asset files | `crates/ralph_api/assets/` | `index.html`, `css/*.css` (including `css/memory.css` and `css/threads.css`), `threads.js`, `memory-tree.js`, `memory.js`, `app.js`, `fonts/` |
| Colour lint | `xtask/src/lint/web_colour.rs` | checks the files in `assets/` |
| Primitives | `crates/ralph_api/src/render/` | pure HTML builders, one file for each primitive, plus `escape.rs` |
| Markdown | `crates/ralph_api/src/render/{prose,md_event,md_link,code}.rs` | `render_markdown()`: pulldown-cmark events to HTML inside `<r-prose>`; `code.rs` highlights fenced blocks |
| Catalogue page | `crates/ralph_api/src/catalogue/` | `page()` builds `/catalogue`; `fixture.rs` parses the fixture |
| List routes | `crates/ralph_api/src/lists_api.rs` | `workers`, `schedules`, `watches` handlers |
| List rows | `crates/core/src/{schedule_command,watch_command}.rs`, `crates/core/src/workers_view/web.rs` | pure `task_rows()`, `watch_rows()`, `worker_state_rows()` |
| Worker facts | `crates/ralph_server/src/worker_facts.rs` | `worker_facts()`: reads the marker files and the spawn record |
| Fixture | `crates/ralph_api/fixtures/catalogue.json` | sanitised sample data for the catalogue |
| Fixture generator | `xtask/src/catalogue/` | `core.rs` is pure; `mod.rs` reads and writes files |

The stylesheet uses a 13px text size on a 20px line, 12px meta text, weights 400, 500 and 600, 24px rows, and gutters in `ch`.

## Start

Without `--tailscale`, `ralph web` prints one line: `ralph web listening on http://127.0.0.1:<port>/?token=<token>`. It also prints the store path. With `--tailscale` it prints a list of URLs. Open the URL. The server answers 302, sets the cookie and sends the browser to `/`.

## Host check

- `route()` accepts a request only when the `Host` header is in `allowed_hosts`. The shell builds the list after the bind: `127.0.0.1:<port>` and `localhost:<port>`. With `--tailscale` the list is longer.
- A missing or other Host gives 403. This stops DNS rebinding.

## Port

- `--port` sets the port. The default is `0`, which picks a free port.
- `[web] port` in `config.toml` sets a stable port. Precedence: `--port`, then `[web] port`, then `0`. `--port 0` forces a free port.
- A busy port exits with 1: `port <N> in use (from --port|[web] port|ephemeral): <os error>`.
- With `--tailscale` and an ephemeral port, a tailnet bind that hits a taken port retries the whole loopback and tailnet pair up to 5 attempts in total, each with a fresh port. A fixed port never retries.
- The printed URL shows the real port.

## Memory routes

The three memory routes read the chat store in `--store` (`thread=main`, the default) or a thread under `threads/<name>`. `thread` is `main` or a valid thread name. Each request reads the files once and never caches them. A thread list is read for each request.

- Exposed: `log.jsonl` entries (role, time, full text), `tree.jsonl` summaries, thread IDs, display labels and their parked and merged flags.
- `/api/memory/threads` returns `name` as the thread ID and `label` as its display name, or its ID for legacy threads. Rows sort by label, then ID. Use the ID in memory requests.
- Not exposed: `tags.jsonl`, analytics, `history.jsonl`, paths. Config has its own route.
- The read takes no lock and writes nothing: no `LOCK`, no index, no new directory. It uses `ralph_server::chat::memory::peek`, so a half-written last log line and a tree node past the log are not shown.
- Node fields in `/api/memory`: `id`, `lo`, `hi`, `leaf`, `summary`, `folded` and `stats` `{depth, children, blocks, summarised}`.
  - `depth` is the log2 of the node size. `children` is 2 for a block and 0 for a leaf.
  - `blocks` is the node size minus 1. `summarised` counts summaries at or below the node.
  - `folded` is true when the node has blocks and no summary at or below it. The screen draws it as one row with the text `no summary yet` and does not open it.
- A leaf root node (one entry) also has `entry`, in the same shape as an item of `/api/memory/entries`. A block root node has no `entry` key.
- The root answer has `stats` `{entries, blocks, summarised, last_at}`. It sums the root nodes. `last_at` is the time of the last entry, or `null` with no entries.
- The zoom answer has `path`: the node ids from the root node down to the zoomed node, in order. It is empty when no root node holds the node.
- The stats and the path are worked out in `ralph_api` from the tree and the entry count. There is no change in core.
- Code: `crates/ralph_api/src/memory_api.rs` (pure response builders and the thin read), `memory/query.rs` (query parser), `memory/json.rs` (JSON bodies), `memory/stats.rs` (node and tree stats, `folded`), `memory/path.rs` (zoom path).

## Threads route

`GET /api/threads` takes no parameters. Only `token` is allowed in the query.

- Body: `{store, rows: [{kind, id, name, state, auto, age, base, created, active, messages, workers, unread, svg}]}`. `store` is the last path component, as in the other routes. There is no paging. Thread and dropped rows carry `id` (the stable `ThreadId`) and `name` (the display label); the head row has no `id`.
- Row order is the order of the table in `ralph thread ls`: the head row (`kind` `head`, name `main`), then open, parked and merged threads, then dropped threads sorted by id. `ralph thread log` has a different layout (a graph by fork point); this route does not follow it.
- `kind` is `head`, `thread` or `dropped`. `state` is `head`, `open`, `closed`, `parked`, `merged` or `dropped`. `closed` is an open thread whose auto turn ended and that waits for a merge or drop; it has the open lane and sorts with the open threads. A thread row has `auto`, the mode `merge` or `drop` of an auto thread, else `null`; the head and dropped rows have no `auto`. The table shows `auto` as a small outline pill after the state pill, and a state the page does not know gets a neutral fallback pill. `age` is the time since the park or merge, and `null` for the other states.
- The head row has `messages` (the length of the main log) and nulls for `age`, `base`, `created`, `active`, `workers` and `unread`. A dropped row has only `id`, `name`, `kind`, `state` and `svg`; the other fields are null.
- A thread row has `base` (the fork point), `created` (in UTC as `YYYY-MM-DDTHH:MM:SSZ`; a stored value that does not parse is sent as it is), `active` (the time since the last write to its log, or `null`), `messages`, `workers` (running workers) and `unread` (unread inbox reports). The values come from the same readers as `ralph thread ls`: `Store::log_len`, the mtime of `log.jsonl`, `running_workers` and `Inbox::unread_count`. The code is a second copy of that read in `ralph_server::chat::memory::thread_rows`, and both sort with `sort_rows`.
- `svg` is one three-cell lane for each row, drawn on the server as an [r-graph](#primitives). Column 0 is `├` on every row except the last. The last row has `╰`, which ends the trunk at the curve. The head row keeps `●`. A dropped row is `├─✕` unless it is the last row.
- Read: the thread folders, the length and mtime of each log, `threads/dropped.jsonl`, the worker and inbox counts. Not read: costs, `history.jsonl`, `tags.jsonl`, paths.
- Each request reads the store again. There is no cache and no lock, and nothing is written.
- Code: `crates/ralph_api/src/threads_api.rs` (the thin read), `threads/json.rs` (the body), `threads/cells.rs` (the lanes), `render/graph.rs` (the SVG).

## Primitives

Each primitive is a hyphenated tag that the server renders as plain HTML. A browser treats an unknown hyphenated tag as an inline element, and the stylesheet styles it. The stylesheet is the files in `crates/ralph_api/assets/css/`, joined in order by `concat!` in `assets.rs` and served as `/assets/app.css`. The colour lint allows only these tags. The script `app.js` draws the memory screen with the same markup; see [Memory screen](#memory-screen).

| Tag | Builder | Notes |
|-----|---------|-------|
| `r-box` | `frame(shape, title, inner_html, aside_html)` | shape `square`, `round` or `heavy`; optional title and optional aside. The aside is trusted HTML in a `div.aside` on the right of the top border, after the title. The caller escapes its own text. The title sits in the top border and a long title is cut with `…`. With a title the box has `role="group"` and an `aria-label` with the full text |
| `r-rule` | `rule()` | `role="separator"` |
| `r-table` | `table(headers, rows)`, `table_marked(headers, rows, marks)`, `table_state(headers, inner_html)` | `th scope="col"`; a short row is padded to the header count; `table_marked` sets `aria-selected="true"` or `class="open"` on chosen rows (the catalogue's `selected` state uses it); a column whose non-empty cells are all numbers gets `class="num"` on `th` and `td` (right, tabular digits); `table_state` puts one primitive (`r-empty`, `r-spinner` or `r-error`) in a `tr.state` row that spans every column; see [r-table look](#r-table-look) |
| `r-kv` | `kv(pairs)` | a `dl` of `dt` and `dd` |
| `r-pill` | `pill(tone, shape, icon, text)`, `pill_with(variant, …)` | shape `square` or `round`; tone fill is 8% of the role over `--r-bg`, which keeps 4.5:1 for every tone in both themes (checked in `roles.rs`); `variant="outline"` has no fill; the fill lives on the tone rules in `assets/css/data.css`; optional inline SVG icon (check, cross, warning, info, dot, pause) with `aria-hidden`; the text is cut with `…` at 32ch, and text over 32 chars is also in `title` |
| `r-status` | `status(tone, text)` | `role="status"`, `aria-live="polite"`; a word (OK, Error, Warning, Info, Note) shows the tone, so colour is never the only signal |
| `r-empty` | `empty(what)`, `empty_next(what, next)`, `empty_compact(what)` | the empty state; a `span.what` and an optional `span.next`; `compact` drops the padding |
| `r-error` | `error(what)`, `error_with(&ErrorParts)` | `role="alert"`; a `span.what` with an optional outline bad `r-pill` status code, an optional `span.why` and an optional `span.next`; every text is escaped; `compact` is one flex row with `next` on the right |
| `r-spinner` | `spinner()` | `role="status"` with visually hidden "Loading" text |
| `r-spark` | `spark_svg(values, w, h)` | returns `None` for an empty series; the caller renders `r-empty` |
| `r-graph` | `graph_svg(&[Cell])` | one inline SVG for a lane of cells; a cell is 8px wide and the row is 24px high, so three cells make a 24px by 24px SVG with `aria-hidden`; the glyphs `● ○ ├ ╰ ─ ◄ ✕` are drawn as shapes, not as text; a tone (`plain`, `ok`, `warn`, `bad`) maps to a role token (`--r-muted` and `--r-ink`, `--r-ok`, `--r-warn`, `--r-bad`) in `css/controls.css`; the horizontal lines of the `warn` tone are dashed (`2 2`); an open node takes the hover or selected fill of its table row |

- Every builder is a pure function that returns a `String`. One `escape()` handles text and attribute values (`& < > " '`).
- Attribute values come from closed enums (`Tone`: ok, bad, warn, info, accent, neutral; `Shape`; `PillShape`; `PillVariant`; `Icon`), never from free text. The one exception is the `r-box` title: it goes into `aria-label`, escaped by `escape()`. `inner_html` of `frame()` must be built from these builders.
- No builder writes a `style` attribute, because the CSP forbids inline style. No builder writes a raw colour. SVG uses `stroke="currentColor"` and classes.
- `spark_points()` drops NaN and infinite values. A flat series and a single point draw a mid line. Huge values do not overflow.
- `render_markdown(&str)` parses with tables, strikethrough and task lists. Its own emitter writes the HTML. Raw HTML is escaped as text, never passed through. Links keep `href` only for `http`, `https`, `mailto` and `#fragment`. An email autolink becomes a `mailto:` link. The check trims control characters and whitespace at both ends, drops control characters inside, writes each inner whitespace character as `%20`, and ignores case. A space inside the scheme gives no `href`. Other links keep their text without `href`. Links get `rel="noreferrer noopener"`. An image is never `<img>`: its alt text goes in a `<span>`. Tags nested deeper than 64 levels render as plain text. NUL bytes become U+FFFD. A table becomes `<table tabindex="0">`. A fenced or indented code block becomes `<r-code data-lang="rust"><pre tabindex="0"><code>…</code></pre></r-code>`. `highlight()` in `code.rs` uses the `two_face::syntax::extra_newlines()` set (built once in `prose.rs`) and the syntect `ClassedHTMLGenerator` with class prefix `t-`. There is no generated theme CSS; `assets/css/code.css` maps the `t-*` scope classes to `--r-*` slots. `data-lang` is the first word of the info string, lower-cased, and must match `[a-z0-9+#-]{1,32}`; otherwise the attribute is dropped. An unknown language, no language, a block over 64 KiB, or a block with a line over 4 KiB, gives plain escaped text inside `r-code`. The `[theme]` syntax theme does not apply on the web.
- The browser wraps each returned `r-code` in a `figure` after `setRendered` installs the response. The caption shows the language and line count; an `aria-hidden` gutter has one marker per line, numbered by CSS. The original `pre` and `code` remain intact for selection, scrolling and focus. The script-free catalogue builds the same frame on the server. Empty source has zero lines; a final newline adds no extra line.
- Goldens are in `crates/ralph_api/tests/golden/render/<primitive>_<state>.html`. Unit tests in `render/` compare them. The states are empty, sparse, dense, error and very-long where they apply, plus hostile text for escaping.
- `assets/css/` holds the primitive styles, including `r-prose`, `r-code` and the `t-*` scope rules. They use semantic role colours, including for the `t-*` scope rules. Rows and inner rules use `--r-line`. Boxes, headers and code use `--r-line-strong`. The heavy box is the one deliberate exception. It uses a 2px `--r-ink` border for emphasis. Accent is used for focus (a 2px outline), links, syntax entities and the accent tone. The info tone and the accent tone differ. Code stays on one line and scrolls sideways inside `pre`. Prose table headers use muted text and do not wrap. Both `pre` and a prose `table` carry `tabindex="0"`, so the keyboard can scroll them, and both show a `:focus-visible` outline. The spinner fades in after 200 ms from opacity 0, so a short load shows no spinner. `prefers-reduced-motion` turns its animation off.

## Catalogue

`GET /catalogue` shows every primitive in the states that apply to it. r-box, r-table, r-kv, r-pill, r-status, r-spark, r-prose and r-code show all five: empty, sparse, dense, error and very-long. r-box also shows an aside state. r-table also shows loading and selected states; its empty, loading and error states are state rows. r-pill also shows an outline state. r-empty shows empty, sparse and very-long. r-error shows empty, error and very-long. r-rule and r-spinner show only sparse. The r-prose states use `render_markdown()`. The r-code states use source samples with the shared syntax highlighter, including Rust and diff; their frames show the language and line count. The very-long states use fixture text; the error states are `r-error`. The page has two columns, `<section data-theme="dark">` and `<section data-theme="light">`. The shell nav links to the server route `/catalogue`.

- The route passes the same Host and token checks as the shell. It sends `no-store` and the shell CSP, unchanged.
- `include_str!` embeds the fixture. `catalogue::page()` renders it. A fixture that does not parse gives an `r-error` in both columns.
- `tokens.css` ends with `[data-theme="dark"]` and `[data-theme="light"]` blocks. They hold the two ANSI tables, so a column shows its own theme whatever the browser theme is.
- `crates/ralph_api/tests/catalogue_contract.rs` has the contract cases and goldens `catalogue_*.txt`. Unit tests in `catalogue/` scan the page for `style=` and for raw colours.

## tokens.css

`ralph web` loads the store `config.toml` over the global file. It builds the CSS once at start-up from the `[theme]` slots and `[web]`. See [configuration](../configuration.md#web---ralph-web-fonts-and-ansi-colours). The file does not change while `ralph web` runs. Any invalid config stops `ralph web` before it binds, with the config error. This covers every section and both files, not only `[web]`.

- The assistant palette slots `heading1`, `heading2` and `heading3` become `--r-heading1`, `--r-heading2` and `--r-heading3`. Other theme colours remain available to the terminal.
- `--r-font` holds the `font` value. The generator drops `;`, braces, angle brackets, `\`, `/`, `*`, parentheses, square brackets, control characters and unbalanced quotes, so a font cannot break the stylesheet.
- `--r-ansi-0` to `--r-ansi-15` hold the ANSI table.
- A named colour or an index 0-15 becomes `var(--r-ansi-N)`.
- An index 16-255 becomes `#rrggbb` through the xterm cube and greys.
- A `#rrggbb` value passes through.
- A slot set to the terminal default (Reset) is omitted. A slot that is unset is omitted too.
- The dark table is in the default `:root` block. The light block overrides the 16 ANSI variables and the roles inside `@media (prefers-color-scheme: light)`.
- `[theme] border` does not drive web borders. The web uses the neutral `--r-line` and `--r-line-strong` roles. The heavy box border is the one exception: it uses `--r-ink`.

### Colour roles

`role_lines()` in `roles.rs` writes the colour roles. Roles come from the ANSI table, so one table change moves every role. The roles are in the `:root` block, the light `@media` block and both `[data-theme]` blocks.

- There are 16 roles: `--r-bg`, `--r-ink`, `--r-ink-strong`, `--r-muted`, `--r-faint`, `--r-line`, `--r-line-strong`, `--r-surface`, `--r-hover`, `--r-accent`, `--r-selected`, `--r-ok`, `--r-warn`, `--r-info`, `--r-bad` and `--r-code-keyword`.
- There are 3 heading roles: `--r-h1`, `--r-h2` and `--r-h3`. Each mixes its heading slot toward ink by `--r-head-k`. `--r-head-k` is 62% in dark and 50% in light. A heading role falls back to ink if its heading slot is unset.
- Each theme picks its sources with `--r-bg-src`, `--r-ink-src`, `--r-ink-strong-src`, `--r-accent-src` and `--r-bad-src`. Two more values, `--r-tone-k` and `--r-head-k`, set the mix strength.
- `--r-bg`, `--r-ink`, `--r-ink-strong`, `--r-accent` and `--r-bad` copy their `-src` pick.
- `--r-muted` is ink 62% in bg. `--r-faint` is ink 42% in bg.
- `--r-line` is ink 14% in bg. `--r-line-strong` is ink 30% in bg.
- `--r-surface` is ink 5% in bg. `--r-hover` is ink 9% in bg.
- `--r-selected` is accent 16% in bg.
- `--r-ok`, `--r-warn` and `--r-info` are ANSI 2, 3 and 6 at `--r-tone-k` in ink. `--r-tone-k` is 100% in dark and 62% in light.
- `--r-code-keyword` is ANSI 5 at 50% in ink.
- Syntax colours in `css/code.css` use roles only: strings `--r-ok`, constants `--r-warn`, entities `--r-accent`, support and markup `--r-info`, keywords and storage `--r-code-keyword`, variables and punctuation `--r-ink`, comments `--r-muted`, diff insertions `--r-ok` and diff deletions `--r-bad`. Each reaches 4.5:1 on `--r-surface` in both themes; the lowest is constants in light, about 4.52.
- `--r-faint` and `--r-line-strong` are for decoration (guides, rules, borders). Do not use them for text. They do not reach 4.5:1: about 2.97 and 2.82 for `--r-faint`, and 2.07 and 2.00 for `--r-line-strong`, on the background in dark and light. `--r-muted` and the heading roles reach AA 4.5:1 text contrast in both themes. `--r-muted` gives 5.16 in dark and 5.37 in light.
- In the light theme, the roles take the background from ANSI slot 8. They take text and strong text from slot 7. The default light table has `#f2f2f2` in slot 8 and `#0c0c0c` in slot 7. Slot 0 is `#cccccc`. The page background does not use it. A custom `[web] ansi_light` table that changes slot 7 or 8 moves every role, so contrast can drop below AA. Dark uses slot 0 for the background, slot 7 for text and slot 15 for strong text.

## Store

- `--store` sets the store. Without it, `RALPH_CHAT_STORE` is used, then `./.ralph`.
- The store must exist. `ralph web` does not create it. A missing store gives `store not found: <path>`.

## Shutdown

- SIGINT, SIGTERM and SIGHUP stop the server. The server checks for a stop every 100 ms.
- A stop exits with code 0.

## Memory screen

- Routes `#/memory`, `#/threads`, `#/workers`, `#/schedules`, `#/watches` and `#/config`. A hash with any other route is replaced by `#/memory`. Rust serves one deferred `/app.js` from four plain scripts. The router starts last. Memory layout and entries live in `memory.js`; tree navigation and rows live in `memory-tree.js`. Pure helpers (`parseHash`, `buildHash`, `defaultAfter`, `clampAfter`, `rangeAfter`, `olderAfter`, `newerAfter`, `treeStep`, `leafRootKey`, `pagerScope`, `pagerLabel`, `pagerDirection`, `crumbParts`, `statLine`, `compactAt`, `roleAttrs`, `navTarget`) sit apart from the DOM code. The styles are in `css/memory.css`.
- The Threads sidebar sits left of the stat line, summary tree and detail pane. At viewport widths of 760px or less it stacks above the content and scrolls vertically within 30% of the viewport height. The tree and detail also stack whenever their own column is 760px wide or less.
- The first-level link is `main`. Named threads sit one level below it, in API order within each group. Active parked threads have a badge. Merged threads appear under **Merged (N)** with no row badge. Labels shared by rows show the thread ID in parentheses; links and selection use IDs. The disclosure opens on a merged deep link and is omitted when the count is zero. The current thread has `aria-current="page"`. The breadcrumb shows the same label and retains the ID in links.
- Stat line: from the root `stats`, for example `45 entries, 2 of 8 blocks summarised, last entry <time>`.
- State is in the hash: `#/memory?thread=<thread-id>&node=<id>&after=<n>`. Defaults (`main`, no node, no `after`) are left out. `hashchange` draws the screen again, so back and forward work.
- Selection is the hash `node`. A click on a node in the tree selects it, writes the hash with `replaceState` (no history entry, no redraw) and loads the detail pane. Selecting the selected node does nothing. A hash with `node` opens the tree down to that node and selects it. When that row is not drawn, the nearest visible row is selected instead: the folded block that contains the node, or the entry row of a leaf root (`node=44` selects the row `#44`). The detail pane still shows the hash node.
- With no node selected, the detail pane shows the whole thread. The newest page opens first (`max(0, entries - 20)`, from `defaultAfter`). An `after` in the hash, even `after=0`, overrides this. An `after` at or past the entry count opens the newest page (`clampAfter`).
- Detail pane, top to bottom:
  - Breadcrumb from `path`: `memory / <thread> / [lo-hi] …`. Each part links to its hash. The last part is plain text with `aria-current="page"`.
  - Detail head (`r-kv`): range, entries, depth, children and summary (`none` or `summarised`). Only for a selected node.
  - The summary, rendered once. A node with no summary shows the muted text `no summary yet` (class `none`) in place of the text. There is no count, pill or border.
  - The entries of the node range, 20 rows a page, in an `r-table`. With no node the range is the whole thread.
  - Columns `#`, `role` and `at` stay on one line (`white-space: nowrap` in `css/memory.css`; data cells do not break words and scroll inside the table wrapper, and state rows wrap inside the visible width). The text column takes the rest and ends with an ellipsis. In the stacked layout (760px or narrower) the three cells are the meta line and the text is the second line.
  - `at` shows `YYYY-MM-DD HH:MM` (UTC, from `compactAt`). The full time is in the `title` of the cell. A value that is not an ISO UTC time is shown as it is.
  - The pager.
- Tree rows:
  - A folded block is one row with the `no summary yet` text. It has no `aria-expanded` and does not open.
  - Each tree leaf shows the entry number and role, compact time and first line. Tree leaf buttons and detail-table entry rows open the same native `<dialog>` reader without changing the URL hash.
  - The reader shows one message. Its header contains `Message #i`, the role, the full timestamp and a `Close` button. The rendered `r-prose` body scrolls below the header. Block summaries stay inline in the detail pane.
  - Opening a block adds only its child blocks or entry rows. The tree group has no summary row: the summary is in the detail pane.
  - A block with no summary shows `no summary yet` in its row.
  - Colours (role tokens only, set in `css/memory.css`): the role of an entry is in a `data-role` attribute, set only for `user` (`--r-ink`), `assistant` (`--r-accent`) and `worker` (`--r-info`). Other roles get no attribute and keep the inherited colour. It colours the `role` cell and the role in a leaf row (`#44 user`). Times (`.at`, in the table and in leaf rows) are `--r-muted`. Row summary text is `--r-ink`. The extent span is `--r-faint`. The `n` count stays `--r-muted` and range labels stay bold `--r-ink-strong`, both from `css/tree.css`.
  - Row fills: the fill is a `::before` on the `li`, placed in grid row 1 across all columns, so it never covers the child group. A hovered row gets `--r-hover` and a selected row gets `--r-selected`, both with a 2px `--r-accent` bar on the left. Selected wins over hover. A row whose child group is hovered is not drawn as hovered. The `::before` has `align-self: stretch`: the grid has `align-items: center`, which gave the empty pseudo-element a height of 0, so the old selected fill did not show.
- Entries and paging:
  - Paging stays inside the node range. `older` stops at `lo`. `newer` stops at `hi`.
  - The label reads `entries A–B of N`. A and B are absolute 0-based inclusive positions. With no node, N is the entry count. In a node, N is the node range `lo–hi-1`, as in the tree labels, so node 32-63 on its first page reads `entries 32–51 of 32–63`. An empty page reads `entries 0 of N` with the same N.
  - Each entry has a button named `Open message #i` (class `.entry-button`) in the `#` cell. Click anywhere on the row or activate the button to open the reader. The first-line preview stays visible in the table. Use `Close` or Escape to dismiss the reader. Clicking the backdrop leaves it open. The reader ignores late `POST /api/render` responses after dismissal or navigation.
  - The pager has two `.btn` links, `older` with `kbd` `[` and `newer` with `kbd` `]`. An end of range shows `aria-disabled="true"` and no `href`. The `.btn` look comes from `css/controls.css`; `css/memory.css` only lays the links out and mutes a disabled one, hover included.
  - The keys `[` and `]` follow the older and newer links while the reader is closed. They are ignored in `input`, `button`, `select`, `textarea` and editable fields (a focused tree row is a `button`), and with Ctrl, Meta or Alt.
- Summary and entry text go to `POST /api/render`. The returned `r-prose` HTML goes through `setRendered`, the only `innerHTML` in the scripts. All other text uses `textContent`.
- Requests use the cookie (`credentials: same-origin`). The script never reads the token.
- States: loading (`r-spinner` after 200 ms), empty store (`r-empty`), HTTP error (`r-error` with status code, server message as text and a `.btn` Retry button; the retry runs the same load again and moves focus to the new content or the new Retry button), and 404 for an unknown thread or node. A slow detail load is dropped if you select another node first.
- **Keyboard.** Skip to content focuses the memory column. After a keyboard thread switch, focus returns to the current link. Tab reaches the thread links, the merged disclosure (Enter or Space to toggle), the breadcrumb links, one tree item (roving tabindex), each detail row's `.entry-button` and the pager.
  - In the tree, Up and Down move between visible items. Right expands a block or moves to its first child. Left collapses a block or moves to its parent. Home and End go to the first and last item. Enter or Space toggles an expandable block or opens the reader from a leaf button. The same keys activate a detail entry button. Links, `.btn`, entry buttons and tree buttons show a `:focus-visible` outline. Focus returns to the same tree item after a redraw if it is still present.
  - The reader opens with focus on `Close`. Tab and Shift+Tab wrap inside the dialog. The pager ignores `[` and `]` while the dialog is open. Escape or `Close` returns focus to the button that opened the reader, or to `<main>` if the button is gone.
- Not shown: `tags.jsonl`, analytics, `history.jsonl`, paths.
- Contract tests: `tests/memory_screen_contract.rs` (script served like the other assets, one `innerHTML`, no `eval(`, `style.`, `<img`, only primitive tags) and `src/assets/tests/memory.rs` (`css/memory.css` precedes `css/threads.css` in `app.css`, the 1,000 line cap, role tokens only, every class the script uses has a rule).
- Run `node --test crates/ralph_api/tests/js/*.test.cjs` from the workspace root. `memory-sidebar.test.cjs` covers grouping, labels, ID qualification of duplicate labels, the merged disclosure, the parked pill (it shows "P"; its tooltip and screen-reader name say "parked"), missing-thread fallbacks, and breadcrumb labels with ID links through root, zoom and node selection. `memory-message.test.cjs` covers Tab wrapping and stale render results. `code-frame.test.cjs` covers line counts, frame labels and gutters, and preservation of the original code nodes. These tests run separately from Cargo. The Rust screen contracts inspect the served JavaScript and CSS.

## Threads screen

- Route `#/threads`, the second nav link (memory, threads, workers, schedules, watches, config, catalogue). State is in the hash: `#/threads?thread=<id>`. A hash with no `thread` leaves it out. Legacy name bookmarks select the first matching row after an exact ID lookup. New selections use IDs. The code is in `assets/threads.js`, which `assets.rs` joins before `app.js`, and the styles are in `css/threads.css`, after `css/memory.css`.
- Layout: breadcrumb, a stat line (`N threads, N open, N parked, N merged, N dropped, N messages on main`) and a `.split.master-wide`: the table on the left (`3fr`) and the detail pane on the right (`2fr`, at least 40ch). The split stacks at 760px or narrower.
- Columns: name (with the r-graph lane), state, fork, created, active, msgs, workers, unread. The `active` column is hidden at 1180px or narrower, `unread` at 1000px, and `workers` at 760px. At 760px the age after the state pill is also hidden.
- The head row (`main`) and the dropped rows are muted. You cannot select them and they have no `tabindex`. Only `thread` rows are selectable.
- The default selection is the first selectable row. A `thread` in the hash selects that row. A click selects a row and writes the hash with `replaceState`.
- Detail pane: the state pill, fork (`#base of N on main` and an extent bar), created, active, messages, workers and unread; a link `Open the memory of <name>` to `#/memory?thread=<id>`; and, for a state that has commands, `in the terminal` chips:
  - open: `ralph chat --thread <id>`, `ralph thread pull <id>`, `ralph thread merge <id>`
  - parked: `ralph thread revive <id>`, `ralph thread drop <id>`
  - merged: no chips
  - The chips are text only. The screen runs nothing.
- Keys: Up and Down move the selection, Home and End go to the first and last thread, Enter selects the focused row and opens its memory (with no focused row, it opens the selected thread), Space selects the focused row, and `r` retries after an error, also while focus is on the Retry button. The other keys are ignored in `input`, `button`, `select`, `textarea` and editable fields, on links, and with Ctrl, Meta or Alt.
- States: loading (`r-spinner` after 200 ms), a whole-screen `r-error` "The threads screen did not load." with the status code, the reason and a Retry button (the retry runs the load again and focus moves to the new Retry button; a 503 says that the server is busy), an unknown `thread` (a 404 `r-error` in the detail pane, the table stays and no row is selected, with up to three links to threads that exist), and no threads (an `r-empty` row with `ralph chat --thread <name>`).
- The server `svg` of each row goes through `setRendered` in `app.js`, the one `innerHTML` sink of the scripts. All other text uses `textContent`.
- The screen is read-only and makes one request, `GET /api/threads`, for each load. See [Threads route](#threads-route). The command guide is [threads.md](../guide/threads.md).

- `tests/js/threads-routing.test.cjs` covers ID routing, duplicate names, legacy bookmarks and keyboard actions.

## r-tree markup

- `tree(&[TreeNode])` in `render/tree.rs` builds `<r-tree><ul role="tree">…</ul></r-tree>`. No nodes gives `<r-tree><r-empty compact>…</r-empty></r-tree>`.
- A `Branch` is `<li role="treeitem" aria-expanded aria-level><button type="button">guides, chevron, <span class="id">label</span></button>cells<ul role="group">…</ul></li>`. A `Leaf` has `<span class="label">` with the same parts and no button. A `Row` is `<li role="none">` and holds a ready `r-error` or `r-empty`.
- Cells come from `Cells { count, extent, summary }`. They follow the label as `<span class="n">`, the extent bar and `<span class="sum">`. Each row is a CSS grid: `minmax(24ch, 2fr) 7ch 9ch minmax(0, 1fr)`. The count column fits six digits. The nested `ul` spans all columns on row 2. The label track has a 24ch minimum and grows with the row (2fr against the 1fr summary track). A label wider than the track still clips and does not wrap.
- Only native tags go inside `r-tree`, plus inline `svg`, `path`, `rect` and `r-pill`. The depth comes from `.g` guide spans, one per level below the first. `aria-level` starts at 1.
- The chevron is an inline SVG that turns 90 degrees when the branch is open. The CSS has no `data:` URI and no inline style.
- The extent bar is an inline SVG with `viewBox="0 0 100 6"` and `preserveAspectRatio="none"`. A grey track holds one span from `lo` to `hi` of `total`. A span is never narrower than 1 unit, so a one-entry node stays visible when the total is 5,000 or more. Without an extent the cell is an empty `<span class="extent">`.
- `Summary` is `Empty`, `Text` or `Pending`. Text is escaped and its whitespace is collapsed to one line. The CSS adds the ellipsis when the text is too long. `Pending` draws one neutral `r-pill` with the text `pending`.
- `aria-expanded="false"` hides the child group in CSS. The children stay in the HTML.
- The button has no default chrome and a `:focus-visible` outline. `/app.js` makes the button toggle the branch.
- Every label and summary text goes through `escape()`. Long text wraps with `overflow-wrap: anywhere`.
- The memory screen does not call the Rust renderer. `memory-tree.js` builds the same markup, and `tests/memory_screen_contract.rs` reads the `tree_extent` and `tree_pending` goldens and checks that the script builds the same classes (the script has no `pending` text; the Rust renderer keeps its `Pending` pill for the catalogue), SVG and attributes. It also checks the keyboard selectors `li[role=treeitem] > button` and `:scope > ul[role=group]`.
- The catalogue shows empty, sparse, dense (4 levels), error, very-long, collapsed, expanded, hostile, pending and focus; the code is in `catalogue/tree.rs`.

## r-table look

- The header is muted, 12px and does not wrap. `.num` cells align right with tabular digits. A stray number in a text column does not change that column.
- `.clip` cuts a cell on one line with a CSS ellipsis on the real column width. the memory screen sends the first line of an entry whole and no longer cuts it at a fixed length.
- Rows reserve a 2px left bar. Hover fills with `--r-hover` and leaves the text colour alone. `aria-selected="true"` fills with `--r-selected` and shows an accent bar. `.open` shows the accent bar with no fill.
- `.stackable` is opt-in and only the entries table has it. At 760px or narrower it hides the header and turns each row into two lines: `#`, role and time, then the text, clipped at two lines.

## Workers, schedules and watches

`GET /api/workers`, `GET /api/schedules` and `GET /api/watches` take no parameters. Each answers `{"store":"<name>","rows":[...]}`. `store` is the last path component. Rows hold metadata only. Commands, briefs, follow-up text, report text, pending request text, paths, branches and URLs are never returned. Each row says only whether a follow-up exists.

| Route | Row fields |
|-------|------------|
| `/api/schedules` | `thread: {name, label}`, `id`, `kind` (`command` or `worker`), `status` (`proposed`, `pending` or `running`), `at`, `late`, `deadline`, `timeout_secs`, `repeat`, `has_follow_up`; sorted by UTC `at`, `id`, then thread `name` |
| `/api/watches` | `thread: {name, label}`, `id`, `kind` (`normal` or `persistent`), `started_at`, `timeout_secs`, `timeout_deadline`, `wake_deadline`, `has_follow_up`; sorted by UTC `started_at`, `id`, then thread `name` |
| `/api/workers` | `id`, `thread: {name, label}`, `harness`, `state`, `tone`, `pending_count`, `ticket`, `last_report_status`, `last_report_at`; sorted by `id`, thread `name`, then `harness` |

Free text in a stored field is dropped, not masked. `ticket` is returned only in the shape `^[A-Z][A-Z0-9]*-[0-9]+$` with a project of at most 10 characters and a number of at most 8 digits, and `repeat` only for a valid `daily HH:MM` or an `every` span; both are `null` otherwise. `last_report_status` is always `done`, `blocked` or `question`, because the report reader keeps no other status, `last_report_at` is a canonical UTC time or `null`, and `harness` comes from a fixed list of owner directories.

Ids and thread display labels are exceptions. `GET /api/schedules` and `GET /api/watches` return each `id` exactly as stored, with no hashing and no filtering, and `GET /api/workers` does the same for worker ids. Thread labels expose the parsed display label, with surrounding whitespace trimmed; a missing label falls back to the thread ID. An id or label is a name that the model or the user chose, so it may contain text they put there. The per-run token is the only guard. With `--tailscale`, these routes reach every tailnet device that holds the token.

Worker state comes from the marker files, in this order: `gone`, `blocked`, `waiting`, `unreported`, then the activity label (`running`, `background`, `idle`, `failed`), then `running`. `tone` is chosen on the server: `running` and `background` are `ok`, `blocked` is `warn`, `waiting` is `info`, `unreported` is `accent`, `idle` and `gone` are `neutral`, `failed` is `bad`. All three routes include main and all valid retained threads, including closed, parked and merged threads. Watches include saved records only. Each owner gives a row identified by worker id, thread name and harness. Main has `name` and `label` both set to `main`; legacy threads use their ID as the label. Workers are listed from the store files only. There is no git, monitor or network lookup.

| Answer | When |
|--------|------|
| 200 with `"rows":[]` | the store exists and schedules or watches have no records, or no workers exist in any scanned scope |
| 404 `{"error":"store not found"}` | the store directory is missing |
| 405 with `Allow: GET` | other method |
| 500 `{"error":"schedules unavailable"}` or `{"error":"watches unavailable"}` | Cannot enumerate threads |
| 500 `{"error":"workers unavailable"}` | Workers cannot enumerate a directory |

Missing or linked `threads/` is skipped. Invalid threads, linked directories, linked metadata and records, multiply linked metadata and records on Unix, hidden files, and unreadable or corrupt records are skipped; good rows are returned. A missing worker directory is skipped while other scopes are scanned. `GET /api/schedules` and `GET /api/watches` use `ScheduleStore::read_all` and `WatchStore::read_all`, which never write: a corrupt file stays on disk. The chat uses the `load_all` readers, which still delete a corrupt record. These readers warn on stderr only, never in the body, and return no error for per-store read failures. Thread enumeration errors return 500 and discard partial results. Workers return 500 on an enumeration I/O error.

The shell shows the routes as tabs 3 to 5: `#/workers`, `#/schedules` and `#/watches`; config is tab 6 and Catalogue is tab 7. Each screen is an `r-table`. The second column links to the owning thread in Memory: main opens `#/memory`, and other threads open `#/memory?thread=<id>`. A distinct label is shown with its ID. State, status, kind and late cells are `r-pill` marks. Workers use the `tone` from the API. Schedules: `pending` is `info`, `running` is `ok`, `proposed` is `neutral`, and a late task has a `bad` pill. Watches: `normal` is `neutral` and `persistent` is `accent`. An empty list gives an `r-empty` ("No live workers", "No scheduled tasks" or "No active watches"). A failed load gives an `r-error` with a retry button. There is no live refresh. The contracts are `crates/ralph_api/tests/lists_contract.rs` and `lists_screen_contract.rs`.

Workers show Thread second at every width. The native link opens `#/memory` for main or `#/memory?thread=<id>` for a thread. It displays the label and, when different, the ID in parentheses. Labels render as text. Narrow tables scroll horizontally.

## Screenshot check (shots)

`cargo xtask shots` takes screenshots of the shell and compares them with approved baselines. It runs on one machine, by hand. It is not in CI. No `cargo test` starts a browser or a server. The code is in `xtask/src/shots/`.

Subcommands:

- `list [--screen S] [--theme T]` prints the shot names. It runs nothing.
- `diff <BASELINE> <CURRENT> [--out diff.png] [--tolerance 8]` compares two PNG files and writes a diff image. It fails on a size mismatch.
- `compare --baseline D --current D --out D [--tolerance 8]` compares two folders of PNG files. It writes `<out>/report.md` and `<out>/diff/<name>.png` for each changed shot. It prints the report. It exits with an error when the folders are not clean.
- `approve --baseline D --current D (<NAMES>... | --all)` copies the named shots from current to baseline. It fails with no names and no `--all`, and for a name that is not in current. `--all` approves only the listed shots (the 26 names of the matrix). It prints a `skipped` note for each other file in current and does not copy it. It copies nothing and fails when a listed shot is missing from current. The error names the missing shots.
- `seed --out <DIR>` writes the fixture store (see below).
- `run` and `check` write the name of each shot that times out waiting for ready to `<current>/.timed-out` as it times out, one name per line, so a later error cannot leave a timed-out PNG unmarked. The file is not a PNG, so the stale and `png_names` logic ignores it. A capture with no timeouts removes the file. A partial `--screen` or `--theme` run replaces the entries inside its selection and keeps the others. `approve --all` copies nothing and fails, naming the shots, when it would approve a shot listed in that file. `approve <NAME>` of a listed shot is allowed and prints a warning.
- `run [--root D] [--ralph PATH] [--firefox PATH] [--screen S] [--theme T]` captures the shots into `<root>/current`. Defaults: root `~/.local/share/ralph-shots`, ralph `target/debug/ralph` under the workspace root (not the current directory) or, when `CARGO_TARGET_DIR` is set and not empty, `<CARGO_TARGET_DIR>/debug/ralph` (a relative value resolves against the current directory, as Cargo does; `build.target-dir` in a cargo config is not read, so pass `--ralph <PATH>` in that case), Firefox `/Applications/Firefox Developer Edition.app/Contents/MacOS/firefox`.
- `check` takes the same flags as `run` and `--tolerance 8`. It runs, then compares `<root>/baseline` with `<root>/current` into `<root>/report`.

### Fixture store

`shots seed` writes a store of neutral, made-up data. Every time derives from one pinned instant, `2026-03-02T12:00:00Z`, so two seeds give equal stores. It refuses an `--out` folder that has any entry. Pass a missing or empty folder. `run` seeds a temporary store and starts `ralph web --store <it> --port 0` on it. Each screen gets:

- Memory: 40 log entries on 20 topics and 6 summary nodes.
- Threads: 5 threads, one in each state (open, parked, merged, closed, auto-merge).
- Workers: 8 workers, one in each state (running, background, idle, failed, blocked, waiting, unreported, gone). The blocked worker is in `retry-backoff`; the other seven are in main.
- Schedules: 8 tasks, one of each kind; 7 in main and the late task in open `retry-backoff`.
- Watches: 4 watches (plain, timeout, wake, persistent); 3 in main and the persistent watch in parked `docs-outline`.
- Config: a `config.toml` with the `tokyo-night` theme, `wrap_width = 100` and `cell_output_limit = 40`.
- Catalogue: no store data.

The threads screen prints relative times (`4s ago`, `269d ago`) that depend on the wall clock. Before each capture, the browser step rewrites every text node in `#main` that matches `<digits><unit> ago` to `--`, waits one settle, and rewrites again. The threads screen has no refresh timer. The code is `xtask/src/shots/mask.rs`. Other screens have no relative times.

### Server environment

The `ralph web` child starts with `env_clear`, so nothing from the caller reaches it except two values. The child gets only these variables:

- `PATH` and `TMPDIR`, copied from the caller when set.
- `HOME`, set to `home` in the temporary directory.
- `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME`, set to `config`, `data` and `cache` under that `home`.
- `RALPH_CONFIG_DIR`, set to `config/ralph` under that `home`.

No `RALPH_*` variable (except `RALPH_CONFIG_DIR`) and no `NO_COLOR` from the caller reach the server. The config screen shows no value from the real global config. The working directory is `cwd` in the temporary directory.

### Partial runs

`--screen` and `--theme` limit `run` and `check` to the matching shots. A partial `run` deletes and replaces only the PNG files of the selected shots in `<root>/current`. It leaves other files there. `check --screen S` compares only the selected names in baseline and current. Shots outside the selection are not listed as New or Missing. `check --screen S` also removes the diff images of shots outside the selection.

### Baselines

The root is `~/.local/share/ralph-shots/` and lies outside the repo. It holds three folders: `baseline` (approved), `current` (the last run) and `report`. The matrix has 26 PNG files: six screens (memory, threads, workers, schedules, watches, config) in two themes (dark, light) and two widths (1440 and 390), plus `catalogue-1440.png` and `catalogue-390.png`. Names are `<screen>-<theme>-<width>.png` and `catalogue-<width>.png`. The catalogue has no theme in its name and is taken in the dark theme. The window is 1200 px high.

### Browser

The browser is Firefox Developer Edition. `run` starts it headless with `--marionette` and drives it over the built-in Marionette socket. The tool needs no geckodriver.

- There is one Firefox session for each theme. Each session gets its own profile whose `user.js` sets `layout.css.prefers-color-scheme.content-override` (0 dark, 1 light) and `marionette.port` set to `0`. Firefox picks the port and writes it to `MarionetteActivePort` in the profile. The tool reads the port from that file. The run stops with an error if the browser does not report the expected scheme.
- For each shot the window is resized, the page goes to `about:blank`, then to the screen URL. The first navigation of a session carries the per-run token.
- Ready wait: a screen is ready when `document.readyState` is `complete`, there is no `.r-spinner`, and `#main` has child nodes. The catalogue is ready at `readyState` `complete`. The wait polls every 100 ms for up to 10 s, then settles 250 ms and takes the shot.
- The profile is quiet. Telemetry, update checks, first-run and welcome pages, safe browsing and prefetch are off. `ui.useOverlayScrollbars` is `0`, so shots show classic scrollbars and not overlay scrollbars.
- Timeouts: the listen line from `ralph web` must arrive within 30 s. The connect and the hello each have a 10 s limit. Each later Marionette read and write has a 60 s limit.
- Launch retries: `run` tries to launch Firefox up to 3 times for each theme. It retries when Firefox exits early, when the connect times out, when the hello is bad, when the connection is lost, and when the Marionette `NewSession` or the first navigation fails. It stops with an error after the third failure and lists the reason of each attempt.
- `--theme` does not change the catalogue. The catalogue has no theme in its name, so it is still captured in the dark session.
- Before `run` stops Firefox, it sends `DeleteSession` to end the Marionette session. Then it kills the process.
- Printed errors hide the per-run token. Each `token=<value>` shows as `token=<redacted>`.
- A shot that never became ready is still saved. `run` prints `timed out waiting for ready:` and the names. Treat a name in that list as suspect: the PNG may show a spinner.

### Diff rule

A pixel is changed when any channel differs by more than 8 (of 255). A shot is changed when more than 0.1% of its pixels changed. A size mismatch counts as changed. The diff image dims unchanged pixels and paints changed pixels red. The report lists Changed, New (in current only), Missing (in baseline only) and Unchanged. Only an empty Changed, New and Missing list is clean.

### Rebuild a baseline from scratch

1. Run `cargo build -p ralph`.
2. Run `cargo xtask shots run`.
3. Review each PNG in `~/.local/share/ralph-shots/current`.
4. Approve with the `approve --all` form above.

### Limits

- Baselines are valid on the machine that made them. Fonts and anti-aliasing differ between machines and cause noise above the threshold. Rebuild the baseline on a new machine.
- The nav wraps. At the 500 px minimum window, pages are 485 to 500 px wide. There is no mobile layout. The memory tab strip clips the merge pill. Config values wrap after a comma, so a hex list no longer breaks inside a token.
- The tool needs a built ralph and an installed Firefox Developer Edition. It does not check the version of either.
- After the Vercel guidelines audit, the shots were rechecked with `cargo xtask shots` against a throwaway baseline outside the repo. Those shots were not kept and nothing was approved, so no stored baseline shows the audited pages.
