# ralph serve Command

Agent notes: [docs/context/ralph-serve.md](../context/ralph-serve.md). User guide: [docs/guide/ralph-serve.md](../guide/ralph-serve.md).

`ralph serve [--store <DIR>]` keeps one chat store open in a long-lived process and listens on a private Unix socket (`--print-socket` prints the path and exits). A client greets it, sends text to the main chat or to thread sessions, runs thread operations, and asks it to stop.

## Code Locations

| Component | File | Description |
|-----------|------|-------------|
| CLI args | `crates/ralph/src/cli/serve.rs`, `crates/ralph/src/cli/mod.rs` | `Serve(ServeArgs)`, optional `--store <DIR>` (default `./.ralph`), optional `--print-socket` |
| Shell | `crates/ralph/src/serve/` | `run()`, accept loop, `connection.rs` (`classify()`, thread ops), `open.rs` (sessions), `reopen.rs` (startup reopen), `sink.rs` (socket sink) |
| Signals | `crates/ralph/src/signal.rs` | `init_serve()`: SIGINT, SIGTERM and SIGHUP set the stop flag |
| Store gate, refusal | `crates/core/src/serve.rs` | `resolve_serve_store()`, `ServeMode`, `serve_store_gate()`, `serve_refusal()` |
| Supervisor | `crates/core/src/serve_supervisor.rs` | pure state machine: `Supervisor::start()`, `step()`, `Input`, `Effect` |
| Startup rule | `crates/core/src/serve_reopen.rs` | `startup()`: which threads open at startup |
| Socket path | `crates/core/src/chat_socket.rs` | `serve_socket_path()` |
| Socket | `crates/ralph_server/src/chat/serve_socket.rs` | `ServeSocket::bind()`, `accept()` with the peer uid check |
| CLI arg | `crates/ralph/src/cli/mod.rs` | `ralph chat --connect <SOCK>` |
| Client | `crates/ralph/src/chat/remote.rs` | `RemoteSession` (`SessionPort` over the socket), `run()`, `thread_request()`, `status_summary()` |
| Client line | `crates/ralph/src/chat/remote/handle.rs` | `handle()`, `gate()` (ask, refuse or send) |
| Frames | `crates/ralph_server/src/chat/serve_proto.rs` | `Envelope`, `ClientMsg`, `ThreadCmd`, `ServerMsg`, `hello_reply()`, `turn_frame()` |

## Store

- The store comes from `--store <DIR>` or defaults to `./.ralph` in the current directory. A relative path is joined to the current directory.
- Without `--store` in the home directory, `serve` refuses in every mode before creating anything and asks for `--store <DIR>`.
- `RALPH_CHAT_STORE` never picks the store: `serve` refuses to start when it is set and not empty, and also refuses `--print-socket`, `--print-url` and `--rotate-token` when `--store` is omitted (explicit `--store` still ignores it in those three modes).
- A normal start logs the canonical store path once via `ServeEvent::Store` at startup.
- `serve` claims the store's `CHAT` lease (the same flock as `ralph chat`). When a chat or another serve holds it, `serve` exits with `ralph serve: store <DIR> is in use by pid <N>`. The lease `generation` is not used as a fence.

## Protocol

One JSON frame per line: `{"v":17,"id":<n>,"body":{...}}`, at most `MAX_FRAME_BYTES`. A frame with another `v` returns an error naming both versions and closes the connection. Before `hello` a connection has a 30 s read timeout. After `hello` it has none. Every connection has a 2 s write timeout (`WRITE_TIMEOUT`): a client that stops reading gets an error on the write and is dropped, so a push cannot block the serve loop.

| Client body | Reply |
|---|---|
| `{"type":"hello","proto":17}` (must be first) | `{"type":"hello","proto":17,"meta":{store,store_key,config_path,skills}}` |
| `{"type":"send","target":"attached"\|"main"\|{"thread":"name"},"text":"..."}` | `turn` frames with `{"type":"turn","event":{...}}`, then `{"type":"turn_done"}` |
| `{"type":"inbox","thread":null\|"name","line":"<as typed>"}` | `notice` and `turn` frames, then `turn_done`; or `screen` (empty text: nothing to do) when no turn runs; or `error` |
| `{"type":"hold","thread":null\|"name","line":"<as typed>"}` | one `notice` and `{"type":"holding","hold_id":<id>}` when the wait starts, then as `inbox`; `screen` when the hold ends with no turn |
| `{"type":"hold_resume","thread":null\|"name","hold_id":<id>,"number":<n>}` | `holding`, then as `hold`; or `{"type":"hold_gone","report":"kept"\|"read"}`: that hold is over; `read` when its report turn started. `error` when a `hold_resume` with a higher `number` has the hold. `number` counts the resumes of one hold, from 1. Send it with the envelope id of the first `hold` |
| `{"type":"pair","id":"calm-otter","role":"prompt"\|"output"}` | `done`; or `error` that names the id when another connection holds `prompt` on it. The connection keeps the claim until it ends. Many connections can hold `output` on one id |
| `{"type":"follow"}` (after a `pair` claim with role `output`) | `error` that names the id when no connection holds `prompt` on it. Else a stream until the connection ends: `{"type":"following","thread":null\|"label"}` at the start and each time the prompt pane is on another session; for each turn there `{"type":"watching","sent":"..."}`, the `turn` and `notice` frames from the start of the turn, then its end frame (`turn_done`, `screen` or `error`). `done` when serve drains |
| `{"type":"hold_end"}` | during a hold of this connection: the `screen` of the ended hold. At any other time: nothing |
| `{"type":"thread","op":"pull\|park\|revive","name":"n"}` | `{"type":"done","message":"..."}` |
| `{"type":"thread","op":"drop","name":"n","consent":"Yes"\|"No"}` | `done`, or `error` without `Yes` |
| `{"type":"thread","op":"merge","name":"n","view":false,"consent":"Yes"\|"No"}` | `done`, or `error` without `Yes` when `view` is false |
| `{"type":"thread","op":"open","name":"n","model":null\|"m","auto":null\|"merge"\|"drop"}` | `done` |
| `{"type":"thread","op":"switch","name":"n"}` and `{"type":"thread","op":"main"}` | `done` with `attached to <key>` |
| `{"type":"thread","op":"close","name":"<label or id>","auto":null\|"merge"\|"drop"}` | `close_ask` `{name, thread, auto, id}` (`name` is the label, `thread` the id), or `error` |
| `{"type":"thread","op":"settle","name":"<id>","id":<n>,"consent":"yes"\|"no"}` | `done` with the settlement result, or `error` |
| `{"type":"stage","thread":null\|"<label or id>","form":"view"\|"raw"}` | `{"type":"stage","reply":{"form":"view","view":{...}\|null}}` or `{"form":"raw","turn_text":"..."}` |
| `{"type":"cancel","thread":null\|"name"}` | `{"type":"done","message":"cancelled <key>"}` |
| `{"type":"answer","thread":null\|"name","worker":"id","request":"per_1","option":"once"}` | `{"type":"done","message":"Answered the permission request of worker <id>."}` or `error` with the host refusal |
| `{"type":"status","thread":null\|"name"}` | `{"type":"status","report":{"state":"Idle","msg":null},"unread":0,"blocked":["id"],"turns":0}` |
| `{"type":"bar","thread":null\|"name"}` | as `status` |
| `{"type":"store","thread":null\|"name"}` | `{"type":"store","path":"<store directory of the session>"}` |
| `{"type":"watch","thread":null\|"name","mode":"observe"\|{"rebind":{"request":<id>,"from":<n>}}}` | `{"type":"watching","sent":"..."}`, `report`, `turn` and `notice` frames, for `rebind` from frame `<n>` of that request, then the end of that turn; or `done` with an empty message: nothing to watch |
| `{"type":"standing"}` | `{"type":"standing","covered":[{"thread","label"}],"blocked":[{"thread","worker","content"}],"asks":[{"thread","content"}]}` or `error` |
| `{"type":"send_it","thread":null\|"name","command":{...},"width":80}` | `screen`, or a run: `notice`, `ask`, `alert` and `turn` frames, then one `screen` |
| `{"type":"command","thread":null\|"name","line":"<as typed>","width":80}` | `screen`, or `error` |
| `{"type":"reply","answer":{"line":"y"\|null}\|{"edited":{"outcome":"saved"\|"unchanged"\|"failed",...}}}` | none; answers the open `ask` |
| `{"type":"mute","op":"set"\|"clear"\|"status",...}` | `{"type":"mute","mute":...,"was_muted":bool}` |
| `{"type":"recap","thread":null\|"name"}` | `{"type":"recap","data":{...}\|null}` |
| `{"type":"reprint","thread":null\|"name","nth":1}` | `{"type":"reprint","reprint":{"header":"...","markdown":"..."}}` |
| `{"type":"history","thread":null\|"name","op":"load"\|"append",...}` | `{"type":"history","lines":[...]}` |
| `{"type":"threads"}` | `{"type":"threads","rows":[{"id","label","state"}]}` |
| `{"type":"diff","thread":null\|"name","target":{...}}` | zero or more `blob_chunk` frames, then `diff_done` `{note, empty}` |
| `{"type":"view","thread":null\|"name","path":"..."}` | zero or more `blob_chunk` frames, then `view_done` `{shown, base_dir}` |
| `{"type":"read_image","thread":null\|"name","path":"..."}` | zero or more `blob_chunk` frames, then `image_done` `{shown}` |
| `{"type":"attachment","step":"begin"\|"chunk"\|"commit",...}` | `done` per begin/chunk, then `{"type":"attachment","path":"..."}` on commit |
| `{"type":"shutdown"}` after hello | none; `serve` stops |

A `send`, `inbox` or `hold` turn can also give one frame before its end: `prefill`, `hold` or `unanswered`, see [Turns](../context/ralph-serve.md#turns).

`send`, `inbox`, `hold`, `command`, `store`, `cancel`, `watch`, `status` and `bar` with `"thread":null` go to the connection's attached session. It is main until `switch` or `main`. The attached key belongs to the connection only. A `send` with `"target":"main"` runs on main whichever session is attached.

Every reply carries the request `id`. A failure replies `{"type":"error","message":"..."}`.

### Errors

| Error | Connection |
|---|---|
| frame before `hello`, bad frame, wrong `v`, `hello` with another `proto` | closed |
| session busy, session not open, session not running a turn (`cancel`), draining, invalid thread name, a failed thread op, a refused answer, an oversize `standing` or `command` reply, a command or inbox line that is not served, a hold on names that are not listed | stays open |

## Schedule question

After a plain turn that proposed a schedule, the connection that sent the turn gets an `ask` inside the busy slot, with the sink still bound. One session has one question at a time.

| At the question | Outcome |
|---|---|
| `y` / `n` / other | arm / remove / ask again |
| Ctrl-C or Ctrl-D at the client prompt | remove, as local; no `cancel` frame |
| client closed, killed or SIGHUP | keep proposed; stop asking |
| `cancel` from another connection, serve shutdown | keep proposed; stop asking |
| turn was interrupted | still asks, with a new cancel token |
| turn returned an error or exit | no question; the next turn asks |

A `/send-it` run cannot propose a schedule: ralph refuses the tool and the run stops. If an earlier turn left a proposal, the same question runs after the next run turn; the run then stops, as local.

## Threads

- At startup `serve` opens every thread that is not closed, parked or merged, then binds the socket. Their schedules, watches, inbox pushes and headless workers run with no client. A thread that cannot open is a warning. A thread you left without a close, such as Ctrl-D in a local chat with no auto choice or an answer of `n` to its merge question, opens too; `park` keeps it shut.
- `serve` holds the claim of each thread it opens. Until the thread is closed, a local `ralph chat --thread X` and `ralph thread pull|park|drop|merge X` get `thread X is in use by pid <N>`, and `/thread open X` from a client gets an error. `/thread switch X` works even while workers or watches run; `serve` owns them.
- `open` runs `prepare_open` (checks the thread, writes `model` to its meta) and then opens a session in the `serve` process. It does not start a Rex block. A second `open` of an open thread gets `thread <name> is already open`.
- `open` accepts `auto`: a `--auto-merge` or `--auto-drop` thread is served, and the choice is stored in `thread.json`.
- `pull`, `park`, `drop` and `merge` need the thread claim. If the thread is open, `serve` closes its session first, then runs the operation. A failed or refused operation leaves the thread closed. Reopen it with `open`. `revive` does not close.
- These operations are refused with `<key> is busy` while the thread runs a turn.
- `drop`, and `merge` without `view`, are confirmed by the client, which sends the answer as `consent`. `serve` does not ask. It refuses the frame with `not confirmed: answer y at the question first` unless `consent` is `Yes`, before it closes the thread's session. The merge notice is part of the `done` message. The merge is recorded in main as the CLI does.
- `ls` is a `command` frame, not a `thread` op.

## Stop

SIGINT, SIGTERM, SIGHUP or a client `shutdown` feed `Stop` to the supervisor. It moves to Draining. An idle session starts closing at once. Closing stops its maintenance host and waits for any tick, keepalive ping, or scheduled worker start already in progress. A session in a turn gets its turn cancelled (`Cancel`), and it closes only after the turn ends and its `turn_done` or `error` frame is written (`TurnDone` then `Close`). The close also runs when that frame cannot be written because the client is gone. `serve` exits when every session is closed (main releases the `CHAT` lease and the runtime dir goes). If a session does not close within 5 s (`DRAIN_BOUND` in `crates/ralph/src/serve/mod.rs`), `serve` warns and exits anyway, so a stuck turn or maintenance task cannot hang shutdown. While it drains, `hello`, `send` and thread operations get `error` `ralph serve is shutting down`. A stop waits for a close that is gating or settling; the 5 s bound does not run while one settles. An unanswered offer does not hold the stop: it is dropped and the mark stays. A stop with an open auto thread records nothing. A second stop does nothing.

## Program resume

`ralph chat --connect` reports `ralph chat --connect <absolute socket>`, plus `--no-inbox-sound` and `--no-inbox-notification` when set, before it connects. Ctrl-D, and Ctrl-C while it waits for `serve`, clear the record. SIGTERM, SIGHUP and an error keep it.

When stdout is a terminal, `serve` reports `ralph serve --store <store>` with OSC 7577 after it binds the socket. The gate, the `[chat] program_resume` key and the limits are the ones of [ralph chat](ralph-chat.md#program-resume). A client `shutdown` or Ctrl-C clears the record after the drain. SIGTERM and SIGHUP keep it, and so does an exit with an error. If the SIGTERM and SIGHUP handler cannot be installed, the record is kept.

## Maintenance

- Main and each open thread have their own attachments directory and maintenance host. The host runs queued watches, armed schedules, inbox checks, and configured idle keepalive. Main runs the daily drift check. A successful reply starts the usual memory nap.
- Each fresh report stays unread. Serve sends one `inbox` frame with envelope id `0` to every greeted client, regardless of the client's attached session. The body carries `thread` (null for main), `report` (`WireReport`: worker, status, timestamp `at`, and text, all strings), and the session's total `unread` count. Reports that fit the frame travel in full. If a frame would exceed 1 MiB, serve caps the report's worker, `at` and text at 32 KiB each for transport. The inbox retains the original report.
- `ralph chat --connect` opts in. It displays the session, worker, status, unread count, and report text on one line of up to 240 characters. A push can arrive between replies, during a turn, or at the idle prompt. At the idle prompt the client reads the socket every 100 ms and prints the line above the prompt; what you typed stays. `blocked`, `alert` and `notice` frames print there too. A `blocked`, `question` or `check` report also raises the inbox alert, and so does an `alert` frame (a `/send-it` that stops). Any other status, `done` and one the client does not know included, prints the line only. In a split chat only the prompt pane raises it; an output pane alone is silent. An alert that arrives while a question or an edit is open rings at once; its line prints after the answer.

## Client (`ralph chat --connect <SOCK>`)

Input starts at column zero by default. Set `[chat] prompt_prefixes = true` in the client's global config to restore the working directory, `> ` and hard/soft continuation markers (`::: `). The served store's setting does not affect this client. Both settings keep the submitted text and history search. Hidden markers take no columns, so with the default a draft row is as wide as a reply row; shown markers take their own width.

The prompt edits like the prompt of the local chat, with the client's own config: `[chat] edit_mode`, `editor`, `wrap_width` (also `--wrap-width` and its variable; replies wrap there too) and the theme. `[chat] open_editor` is only for worker checkouts. In vi mode the line below the prompt shows `INSERT` or `NORMAL`.

The status bar of the local chat shows above the input, with the theme and the bar settings of the client's config. Its values are those of the attached session: name, thread, model, unread mail, workers, watches, schedules, stage, process and session cost. The queue and hold segments of the local chat do not show. The client sends a `bar` frame once per second at the idle prompt. A value that `serve` does not know has no segment. Until the first answer, and while the client is disconnected, the stock prompt with the clock shows instead.

The terminal status (OSC) and title follow the attached session, with `terminal_status` and `terminal_title` of the client's config and the name that `serve` gives the session. Exit, SIGTERM and SIGHUP clear them. A finished reply shows `done`. A turn that this client cancels shows `idle`, even after some text. A worker block does not change the status.

`serve` always tells the model that images draw, whatever clients are attached. On a terminal that draws images, `![alt](../../../../../../../../../path)` in a reply draws inline by fetching image bytes over `read_image` from `serve`'s host; a client that can't draw shows the raw `![alt](../../../../../../../../../path)` and skips `read_image`.

After a terminal resize the client fetches the last reply over `reprint` and prints it again at the new width, as the [local chat](ralph-chat.md) does, and keeps the draft. A resize during a turn does this at the next prompt. With no reply on screen since the attach or the last thread change, nothing is printed.

A `ralph chat` flag that the client does not use is a usage error: `--name`, `--new`, `--model`, `--recent-history-tokens`, `--skill`, `--permission-mode`, `--worktree-dir`, `--thread` and `--store`. Values from the environment or a config file are not errors.

- History is `history.txt` in the store of the attached session on `serve`, loaded and appended over `history` frames; a `/thread switch` reloads it. If `serve` cannot read or save history, the client warns once and keeps no saved history. Answers at a question are not saved.
- Tab completes commands, paths, threads (via `threads`), and the workers, watches and schedules from the cached `bar` status.
- Ctrl-G opens the draft in the client's editor using a private `0600` local temp file prefilled via `reprint`. Ctrl-V uploads a clipboard image in chunks (`attachment`) to `serve`'s `attachments/` directory. Esc Esc clears the draft in emacs mode.
- Ctrl-Q stashes the draft until the next line is sent. A stash left at exit goes to the history. Without saved history Ctrl-Q is refused.
- Ctrl-C clears the draft and stays attached.

Served:

- Plain text: a `send` to the attached session.
- `/inbox`, `/inbox next`, `/inbox <n>` and Enter on an empty line: one `inbox` frame for the attached session. `serve` picks the reports from its own queue at that moment, takes them off it and runs one turn. Each report shows in a `report` frame, with the header and markdown of the local chat, cut at about 32K characters; the model gets the full text. A client that watches the turn shows the same reports before the reply, also those of a `/hold` or `/send-it` turn. With nothing to read there is no turn: `/inbox` prints the message of the local chat, an empty line prints nothing. `[chat] empty_submit` and `empty_prompt` come from the config of `serve`, read when the session opens; the client's are not used. A busy session gets `<key> is busy` and its reports stay unread. If the connection is lost, the client never sends the request again; it watches the turn as in the Reconnect table.
- `/hold [<target> ...]`: one `hold` frame for the attached session. It waits for the first matching report, whichever target it is from, then runs one turn on that report. Ctrl-C ends the hold with no turn. If the connection is lost, the hold stays for 30 s and a client that reconnects continues it, as in the Reconnect table; after that it ends with no turn and the reports stay unread. SIGHUP or SIGTERM at the client, such as a closed terminal, ends the hold at once, unless its turn has started: then the turn runs on. The session is busy while it is held; `status`, `standing` and `/answer` from another client still work. `serve` knows the listed targets, so it reads the names. Several words that are not all listed, such as `/hold on, check the CI first`, get an error and never go to the model.
- After a turn, the reply that the model suggests comes to the prompt. A suggested `/hold` starts by itself when `[chat] auto_hold` is on in the config of `serve`, read when the session opens. A message whose turn is cancelled comes back as the draft.
- `/answer <worker> <request> <option>`: one `answer` frame for the attached key. All three words are required, else the usage line prints. The frame takes the same answer-file path as the `reply` tool, so a stale or unknown request is refused by the host. The connection thread waits up to the 30 s handoff timeout. An `error` leaves the chat open. The terminal chat prints `/answer is only served over --connect`.
- `y`, `n` or `a` alone at the idle prompt, with one worker request shown: the client prints the request and fills the prompt with its `/answer` line; your Enter sends it. With several requests, one in another thread, or an option that is not offered, it prints the lines to type. If the request was settled since your last line, it says so once. None of these starts a turn. With no request, or typed during a turn, the key is a message; so is `yes`. An `@chat` ask does not count. A stashed draft comes back after the `/answer` line.
- `/thread switch|main|open [--model]|pull|park|revive|drop|merge [--view]`: one `thread` frame. The reply text is printed. The attached thread changes only after a `done` reply. `switch` to an open thread with no live session, as when it could not open at startup, opens the session first. `switch` to a closed thread that waits for its merge or drop answer, with no live session, is refused with `thread <T> is closed, /thread open <T> reopens it`; the `closed` mark stays. `drop`, and `merge` without `--view`, ask `[y/n]` first. Any answer but `y` or `yes`, Ctrl-C included, prints `cancelled, nothing sent` and sends no frame. If the connection is lost before the frame is written, the resent line asks again.
- Ctrl-C: `cancel` for the attached key, sent on a second connection.
- Ctrl-D: detach. The client closes its connection. `shutdown` is never sent. This is a user quit: it clears the resume record.
- SIGTERM / SIGHUP: detach and exit 0 at the prompt or mid-request; neither `cancel` nor `shutdown` is sent.
- Tool blocks: `serve` runs every turn with tool blocks on, so `turn` frames carry `ToolInvocation` and `ToolResult` blocks. The client prints them only when its stdout is a terminal, the same gate as the terminal chat. Piped, it drops them and prints the rest.
- Inbox alerts: the sound and the notification of [Inbox alerts](ralph-chat.md#worker-inbox), for the reports and frames listed under [Maintenance](#maintenance), with the idle terminal state. The client reads the `[chat] inbox_alert_*` keys from its own config and obeys `--no-inbox-sound` and `--no-inbox-notification`. `/mute` and `/unmute` send `mute` frames to `serve`, which persists root `mute.json` and reflects active mute state in `bar` polls. If the config does not load, it warns and uses the defaults. The Edit ask opens `[chat] editor` from that config, then `$VISUAL`, then `$EDITOR` (with none set, an error) on a private local temp file and sends edited content back to `serve`.
- Dial: while the socket is missing, refuses connections, closes before the `hello` reply or refuses `hello` because it is shutting down, the client tries again, from 250 ms doubling to 5 s. It prints one waiting notice. Ctrl-C quits and clears the resume record. SIGTERM / SIGHUP quits and keeps it. Any other dial error, including a protocol version mismatch or any other `error` reply to `hello`, ends the client immediately.
- Attach: the client sends `status` and prints `<key>: <state>, <n> unread[, blocked: <ids>]`. Once, not after a reconnect, it then fetches `recap` from `serve` (which reads the served store log and counts unpushed commits in `serve`'s working directory) and prints the [startup recap](ralph-chat.md#startup-recap); `--skip-summary` and `[chat] resume_summary = false` in the client's config turn it off. Then it sends `standing` and prints each worker block that serve already holds, one time; a held `@chat` ask it got with `status` does not print again. Last it watches main.
- Watch: at attach, and after `/thread switch` or `/thread main`, the client asks for the turn it missed. If there is one, it prints `watching <key>: <message>`, the turn from its start, and what still comes. When the client comes back to its own turn after a lost connection, it prints `reconnected` and only the output it does not have, obeys the next step of the turn, and Ctrl-C cancels it, as in a turn it sent. Else Ctrl-C prints `stopped watching, the turn goes on` and does not cancel the turn; watch again with `/thread main`, `/thread switch` or a new client. If the connection is lost, it prints `connection lost, stopped watching. The turn may still be running.`, reconnects and sends nothing again.
- Held `@chat` asks: if the client that got an ask is gone, the ask waits with no timeout. A new client that watches the turn gets the `Allow?` prompt; Ctrl-C there stops watching and the ask still waits. A client also prints one `@chat blocked:` line with the token when it attaches. Answer with `/answer @chat <token> allow_once` (or `deny`, `allow_always`). Or type any message: the `Allow?` prompt shows, then `main is busy`. A client that was already attached sees the ask at its next message, and after a reconnect if it had not read it. For a thread ask, run `/thread switch <name>` first.

- `/send-it ...`: one `send_it` frame, see [/send-it](../context/ralph-serve.md#send-it). A question is answered at the prompt. Ctrl-C during a run cancels it.

- Commands, each one `command` frame that `serve` parses and runs for the attached session, with the output and the memory row of the local chat:
  - `/thread ls [--merged]` (shows live `busy`, `attached`, `open` state, `*` on the caller's thread, and `LAST`)
  - `/stage add`, `/stage done`, `/stage edit`
  - `/inbox list`, `/inbox peek <n>`, `/inbox drop <n>`
  - `/watch` and `/schedule`, with all their forms
  - `/read`, `/zoom`, `/recall`, `/search`, `/rules`
  - `/workers`, `/workers <id>` and `/workers costs`
  - `@<worker> <message>`
  - `/config`: the config that `serve` reads from its files at that moment, with the environment of `serve`

  A malformed one prints its usage or error and never goes to the model. `serve` checks the line itself and refuses any other. During a turn of that session, `/inbox drop`, `/watch start`, `/watch stop`, `/schedule cancel`, `@<worker>` and the three `/stage` commands get `<key> is busy` and do not run. If the connection is lost, the client prints `connection lost, <line> may or may not have run` and never sends the command again: look before you retype it.

- Cross-host client commands (rendered with the client's own config and terminal, using data fetched over the socket):
  - `/help` renders locally using `SessionMeta` from `hello`.
  - `/view` fetches server markdown over `view` + `blob_chunk` (resolved against `serve`'s working directory) and renders inline or opens a local cache file in Rex.
  - `/rerender` fetches the reply over `reprint` and caches rendered diagrams in the client's cache directory.
  - `/diff` runs `git --no-pager --no-ext-diff diff` on `serve` (rejecting `--output` and `--ext-diff`), streams `blob_chunk` frames, and pipes to the client's configured `[changes] pager`.
  - `/web` remains same-host-only (bearer tokens never enter socket frames): if the served store directory is not present on the client host, `/web` prints an explicit refusal.
  - Over SSH port/socket forwarding (`ssh -L`), enable `ServerAliveInterval 15` and `ServerAliveCountMax 3`. At the idle prompt, an unanswered `bar` poll times out after 5 s and starts background redial.
  - Shell cells: `!cmd` and a message with a `!` fence run the cell, then send the message with its output. `!!cmd` sends nothing. A cell that is cancelled or cannot run sends nothing and puts the line back at the prompt. If the message is sent again after a lost connection, it carries the output of the first run. A cell typed for a thread that is gone does not run.

Type during a turn: as in the local chat ([queued messages](ralph-chat.md#queued-messages)), a line typed during a message or inbox turn waits in the client and is sent when the reply ends.

- Lines join with a blank line into one turn. A line that starts with `/`, `@` or `!` runs alone, in typed order.
- Ctrl-C, a failed turn, a lost connection, a busy session or a change of the attached session sends nothing: the lines return to the prompt. A queued line is never sent again by itself.
- `/help`, `/answer` and the read-only `command` lines above run at once on a second connection: `/workers`, `/inbox list`, `/inbox peek`, `/read`, `/zoom`, `/recall`, `/search`, the `/watch` and `/schedule` lists, `/config`, `/thread ls [--merged]`. Other commands wait for the turn.
- A question such as `Allow?` that comes while you type a line waits: a notice says so, and the question shows when you leave the line. Enter or Ctrl-Q queues the line first. Ctrl-C on an empty line cancels the turn and the question is not asked. Text typed in the line never answers a question: a `y` in the queue is text. A command entered while a question waits is queued.
- The same is true for `Allow?` in a watched turn, such as after a reconnect, and for the question of `/thread drop`, `merge` or `close`: what you typed before the question opens as a line, and the question shows when you leave it. Ctrl-C on the empty line stops watching (or cancels the client's own turn), or leaves the `/thread` question unasked. Lines entered before a watched question return to the prompt unsent.
- The same is true for a question in a hold or a `/send-it` run, and before `/send-it edit` opens the editor. Ctrl-C on the empty line cancels the hold's turn or the run, or leaves the editor closed. These lines return to the prompt unsent when the hold, the run or the edit ends.
- When a prompt opens pre-filled, a key that came before it shows never sends it. An early Enter does nothing. Early text opens as the line, in place of a suggested reply or below your own draft, and is sent only on a new Enter. Early control keys do nothing.
- No line opens during a hold, a `/send-it` run or a watched turn, except before a question. A detach saves unsent lines to history.

Not served (prints `<line> is not served over --connect`): `/nudge` in every form (it can start a paid worker turn). `/thread close` and `/stage`, `/stage raw` are served; see [Close and settle](../context/ralph-serve.md#close-and-settle). Ctrl-D still detaches.

Errors:

- An `error` frame (`main is busy`, `ralph serve is shutting down`) is printed. The prompt returns.
- A connection that drops during a line is dialled again, see below. On the first connect, a drop between the `hello` reply and the `status` reply ends the client. So does any other I/O error.

Reconnect:

At the idle prompt a drop shows at once: the client prints `ralph serve closed the connection. Reconnecting.` one time and dials again on a background thread, so typing never waits. Each try sends `hello` and `standing` and has 5 s; a failed try waits 250 ms, doubling to 5 s, and prints nothing. When serve answers, the client prints `reconnected`, then each push that came before the `standing` reply and what it missed, as below. Before the next line it sends `switch` and `status` for a thread, as below. If that puts the client on main, it does not run the line, a `/` command included, and prints `reconnected, thread not open, not sent`. A failure that a retry cannot fix (a `hello` refused for any reason but a shutdown, a denied socket) prints `Could not reconnect to ralph serve: <reason>. The next command reconnects.` and stops the tries. A line sent before the background dial lands dials on the prompt thread instead; the late result is dropped. That dial waits as for the first dial, sends `hello`, and for a thread sends `switch` and `status`. A restarted `serve` has the thread open; if it could not open it, the `switch` tries again. So the client stays on its thread. If `serve` refuses the `switch` (the thread was dropped, merged or parked, is closed or closing, or did not open), the client sends `main`, stays on main and prints `cannot return to thread <T>: <reason>. Now on main.` If the refusal is that `serve` is shutting down, it dials again. If two clients go back to one thread within milliseconds, the second can find it not yet open; it then lands on main and says that `/thread open <T>` opens it. Last it sends `standing` and, after the line from the table below, prints what it missed: each worker block or held `@chat` ask that is new or changed since the last one it read, and `permission settled` for a worker block that is gone from an open session. It does not repeat a block it already read, gives no line for a `@chat` ask that is gone, and says nothing about a thread that is not open. A held ask of your own session can print twice, here and at the prompt of a refused send. A worker block raised while the `standing` reply is on its way can also print twice, as a push and in this list; the same is true at the first attach. If the list does not fit in one frame, it prints `Could not list missed blocks: ...`. Ctrl-C while it waits quits and clears the resume record. SIGTERM / SIGHUP quits and keeps it.

| Drop | Attachment | The line | Printed |
|---|---|---|---|
| the write failed | restored | sent once more, but never a queued line (it returns to the prompt), a command, an inbox request or a hold | `reconnected`; for those `reply lost, not sent again` |
| the write failed | fell back to main | not sent | `reconnected, thread not open, not sent` |
| closed or reset after the write, or second drop of the same line | restored | not sent; the client goes back to the turn of that line | `reconnected` and the rest of the turn; if serve does not have it, `reply lost, not sent again` |
| the same, during a `/hold` | restored | not sent; the client resumes the hold, or goes back to its report turn | `reconnected`; if both are gone, `hold ended while disconnected; reports are kept`, or `reply lost, not sent again` when the report turn ran |
| as above | fell back to main | not sent | `reply lost, not sent again` |

Limits:

- `serve` keeps one turn per session. When another turn has started since, the lost one shows `reply lost, not sent again`.
- `serve` remembers the last hold of a session that started a turn. If a later hold also started one, the client of the older hold is told that its reports are kept.
- After a turn so long that its first frames were dropped, a second lost connection can print some output twice. It never leaves output out.
- A new client always attaches to main. After a `serve` restart a connected thread client goes back to its thread, as above.
