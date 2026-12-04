# ralph serve Command (experimental, hidden)

`ralph serve --store <DIR>` keeps one chat store open in a long-lived process and listens on a private Unix socket. It does not show in `ralph --help`. A client greets it, sends text to the main chat or to thread sessions, runs thread operations, and asks it to stop.

## Code Locations

| Component | File | Description |
|-----------|------|-------------|
| CLI args | `crates/ralph/src/cli/mod.rs` | hidden `Serve(ServeArgs)`, required `--store <DIR>` |
| Shell | `crates/ralph/src/serve/` | `run()`, accept loop, `connection.rs` (`classify()`, thread ops), `open.rs` (sessions), `sink.rs` (socket sink) |
| Signals | `crates/ralph/src/signal.rs` | `init_serve()`: SIGINT, SIGTERM and SIGHUP set the stop flag |
| Store gate, refusal | `crates/core/src/serve.rs` | `serve_store_gate()`, `serve_refusal()` |
| Supervisor | `crates/core/src/serve_supervisor.rs` | pure state machine: `Supervisor::start()`, `step()`, `Input`, `Effect` |
| Socket path | `crates/core/src/chat_socket.rs` | `serve_socket_path()` |
| Socket | `crates/ralph_server/src/chat/serve_socket.rs` | `ServeSocket::bind()`, `accept()` with the peer uid check |
| CLI arg | `crates/ralph/src/cli/mod.rs` | hidden `ralph chat --connect <SOCK>` |
| Client | `crates/ralph/src/chat/remote.rs` | `RemoteSession` (`SessionPort` over the socket), `run()`, `thread_request()`, `status_summary()` |
| Frames | `crates/ralph_server/src/chat/serve_proto.rs` | `Envelope`, `ClientMsg`, `ThreadCmd`, `ServerMsg`, `hello_reply()`, `turn_frame()` |

## Store

- The store comes only from `--store`. A relative path is joined to the current directory.
- `serve` refuses to start when `RALPH_CHAT_STORE` is set and not empty. Unset it first.
- `serve` claims the store's `CHAT` lease (the same flock as `ralph chat`). When a chat or another serve holds it, `serve` exits with `ralph serve: store <DIR> is in use by pid <N>`. The lease `generation` is not used as a fence.

## Socket

- Path: `<home>/.ralph/run/serve-<key12>/serve.sock` (`<home>` from `getpwuid_r(geteuid())`, no environment variables), where `<key12>` is the first 12 hex characters of the SHA-256 of the canonical store path (`StoreKey`).
- The directory is 0700 and the socket is 0600. The runtime root is checked by `ensure_store_root()`.
- `serve` holds the `CHAT` flock before it binds, so a socket file left at the path is stale and is removed.
- A peer whose uid is not the uid of `serve` is dropped before any frame is read.
- The socket directory is removed when `serve` stops.

## Protocol

One JSON frame per line: `{"v":4,"id":<n>,"body":{...}}`, at most `MAX_FRAME_BYTES`. A frame with another `v` is an error. Before `hello` a connection has a 30 s read timeout. After `hello` it has none. Every connection has a 2 s write timeout (`WRITE_TIMEOUT`): a client that stops reading gets an error on the write and is dropped, so a push cannot block the serve loop.

| Client body | Reply |
|---|---|
| `{"type":"hello","proto":4}` (must be first) | `{"type":"hello","proto":4}` |
| `{"type":"send","thread":null\|"name","text":"..."}` | `turn` frames with `{"type":"turn","event":{...}}`, then `{"type":"turn_done"}` |
| `{"type":"thread","op":"pull\|park\|revive\|drop","name":"n"}` | `{"type":"done","message":"..."}` |
| `{"type":"thread","op":"merge","name":"n","view":false}` | `done` |
| `{"type":"thread","op":"open","name":"n","model":null\|"m","auto":null\|"merge"\|"drop"}` | `done` |
| `{"type":"thread","op":"switch","name":"n"}` and `{"type":"thread","op":"main"}` | `done` with `attached to <key>` |
| `{"type":"thread","op":"close","name":"<label or id>","auto":null\|"merge"\|"drop"}` | `close_ask` `{name, thread, auto, id}` (`name` is the label, `thread` the id), or `error` |
| `{"type":"thread","op":"settle","name":"<id>","id":<n>,"consent":"yes"\|"no"}` | `done` with the settlement result, or `error` |
| `{"type":"stage","thread":null\|"<label or id>","form":"view"\|"raw"}` | `{"type":"stage","reply":{"form":"view","view":{...}\|null}}` or `{"form":"raw","turn_text":"..."}` |
| `{"type":"cancel","thread":null\|"name"}` | `{"type":"done","message":"cancelled <key>"}` |
| `{"type":"answer","thread":null\|"name","worker":"id","request":"per_1","option":"once"}` | `{"type":"done","message":"Answered the permission request of worker <id>."}` or `error` with the host refusal |
| `{"type":"status","thread":null\|"name"}` | `{"type":"status","report":{"state":"Idle","msg":null},"unread":0,"blocked":["id"],"turns":0}` |
| `{"type":"send_it","thread":null\|"name","command":{...},"width":80}` | `screen`, or a run: `notice`, `ask`, `alert` and `turn` frames, then one `screen` |
| `{"type":"reply","answer":{"line":"y"\|null}\|{"edited":{"Ok":null}\|{"Err":"msg"}}}` | none; answers the open `ask` |
| `{"type":"shutdown"}` after hello | none; `serve` stops |

`send`, `cancel` and `status` with `"thread":null` go to the connection's attached session. It is main until `switch` or `main`. The attached key belongs to the connection only.

Every reply carries the request `id`. A failure replies `{"type":"error","message":"..."}`.

### Errors

| Error | Connection |
|---|---|
| frame before `hello`, bad frame, wrong `v`, `hello` with another `proto` | closed |
| session busy, session not open, session not running a turn (`cancel`), draining, invalid thread name, a failed thread op, a refused answer | stays open |

## Turns

- A session runs one turn at a time. A `send` to a busy session gets `error` `<key> is busy`. A `send` to a session that is not open gets `<key> is not open`.
- `cancel` stops the turn of a session key. Send it on another connection: the sender is blocked while its own turn runs. A `cancel` to an idle session gets `<key> is not running a turn`.
- Each turn gets a fresh cancel token. A `cancel` ends one turn only.
- The chat's own permission asks (an elevated `mcptools` call that grants do not cover) go to the client that sent the running turn, as a `blocked` frame with `worker` `"@chat"`, the envelope id of that `send` and `content` holding the request token as `request_id`. The ask is held until it is answered, the turn is interrupted or `serve` stops; there is no timeout. With no bound client, or when the write fails, serve denies at once. The client answers with `answer` and `worker` `"@chat"`, `request` the token and `option` one of `allow_once`, `deny`, `allow_always`, on a second connection, since the first is blocked by the turn. A stale token gets `error` `No matching main chat permission request.`. The `worker` of an `answer` is `@chat` or a dashed worker id; anything else gets `error` `Worker id '<text>' may only use letters, digits and dashes.` and the connection stays open. A client killed without answering leaves the ask held until a `cancel` or a stop.
- `status` is computed on request. `report` is the prompt-phase program status. `blocked` is the sorted ids of workers waiting on a permission.
- A `turn` frame over `MAX_FRAME_BYTES` is cut by `turn_frame()` before it is written: the text of every tool result is halved, largest first, until the whole encoded frame fits, and each cut ends in `…` and sets `truncated` when the result has that field. A frame that already fits is never cut. Protocol version 2 added this; a version 1 client is refused at `hello`.
- A turn streams on the connection that sent it. Other connections do not see its events.
- Each open session runs the headless worker hosts for its own store (main, and each open thread). About once per second `serve` reads the `blocked/` markers of the open stores and pushes a `blocked` frame to every client that sent `hello`, with envelope id `0`: `{thread, label, worker, content}`. `thread` is the thread id and `label` is its label; main omits `label`, and an older version 4 server omits it too. `content` is the front permission request (`request_id`, `tool`, `summary`, `options`) when it is new or changed, and `null` when the request settled. Empty or unparsable markers are skipped. Replies, turn events and pushes share one write lock per connection, so lines never interleave. A client with no read loop sees pushes at its next request. `ralph chat --connect` prints each push as one line.
- Protocol version 4 added `close`, `settle` and `stage` (client) and `close_ask` (server). A version 3 client is refused at `hello`.
- Protocol version 3 added `send_it` and `reply` (client) and `notice`, `ask`, `alert`, `screen` and `prefill` (server). A version 2 client is refused at `hello`.
- `notice`: a line of session text, sent to the connection that holds the bound sink. A block event goes to every client.
- `ask`: a question the server needs answered. `{"kind":"line","prompt":"..."}` is a y/n or text line. `{"kind":"edit","path":"..."}` asks the client to open that server path in an editor. The client answers with `reply`. A `reply` with no open question is ignored, with no frame back. Another frame while a question is open gets `error` for its id and the server keeps waiting.
- `alert`: `{thread, notice}`, where `thread` is the thread label (`null` for main), pushed with id `0` to every client, the one that runs the turn included, when a worker blocks.
- `screen`: `{text, styled}`, a rendered `/send-it` view. The client prints `styled` when stdout is a terminal, else `text`.
- `prefill`: `{line}`, the next prompt text after a run ends. The client inserts it only when the prompt buffer is empty, as local chat does.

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

The same question runs when a turn proposes a schedule during a `/send-it` run; the run then stops, as local.

## /send-it

The client turns a `/send-it` line into one `send_it` frame. The server runs it on the session of that frame.

| Command | Session idle | Session busy (turn, question or run) |
|---|---|---|
| status, save, templates, usage | answered | answered, no slot taken |
| propose, edit, go | takes the slot | `<key> is busy` |
| off | plan deleted | run: flag, cancel, Off stop, then delete; busy with no run: refused |

- Another session's busy state never blocks `go`.
- Over `--connect`, any process that runs as your uid can connect and approve a plan with `go`. This is intended.
- The server keeps `shown` per connection as the session key and plan hash. `go` is accepted only for the plan this connection was shown by a proposal, `status` or `edit`. After a reconnect `shown` is lost: `go` is refused until `status`. The run state is unchanged.
- The frame carries no `shown` and no `typed_at_prompt`. The server sets the latter to true. The peer uid of the connection signs the approval.
- `edit` sends an `ask` of kind `edit` with the plan path on the server. The client opens it, so the client must run on the same host as `serve`.
- A run drives its steps on the connection that sent `go`, inside one busy slot. A hold polls the inbox and the cancel token and marks the session idle.
- Take-over is Ctrl-C only. In a turn it ends the turn; in a hold it takes over.
- Detach does not stop a run. It continues, notices to that connection are dropped, and alerts reach the other clients. Serve shutdown cancels the run.
- A thread closed and reopened, or a `serve` restart, gives the session a new key: send `go` again.
- The run ends with one `screen` frame. The server sends `prefill` just before it.

Limits:

- A run closes with one `screen` frame and no `turn_done`.
- A hung-up terminal read as closed input before SIGHUP could cancel a task.
- An unanswered schedule question holds the slot, with no timeout.
- A `held_item` block at the end of a run shows as a notice.
- A `prefill` is skipped when the prompt buffer is not empty.

## Threads

- `open` runs `prepare_open` (checks the thread, writes `model` to its meta) and then opens a session in the `serve` process. It does not start a Rex block. A second `open` of an open thread gets `thread <name> is already open`.
- `open` accepts `auto`: a `--auto-merge` or `--auto-drop` thread is served, and the choice is stored in `thread.json`.
- `pull`, `park`, `drop` and `merge` need the thread claim. If the thread is open, `serve` closes its session first, then runs the operation. A failed or refused operation leaves the thread closed. Reopen it with `open`. `revive` does not close.
- These operations are refused with `<key> is busy` while the thread runs a turn.
- `merge` without `view` is confirmed by the client: `serve` answers yes. The merge notice is part of the `done` message. The merge is recorded in main as the CLI does.
- `ls` is not served.

### Close and settle

`/thread close [--merge|--drop]` over `--connect` takes two frames, so no wait holds the supervisor lock. The thread moves through three states (`Closing` in `crates/core/src/serve_close.rs`):

- Gating: `close` runs the worker gate, ends the session and sets the `closed` mark. A refusal (live worker, busy turn) keeps the session.
- Offered: serve replied `close_ask` with a close `id`. The client goes back to main, so a later `/stage` or send goes to main, then asks `merge <label>? [y/n]` (`drop` for drop) and sends `settle` with the thread id as `name`, the same `id` and `consent` `yes` or `no`. A second or stale `settle` is refused.
- Settling: the guarded merge or drop runs, as local main does. A refusal keeps the thread and stores the reason (see [Threads](../guide/threads.md#close-from-inside-the-thread)).

A reopen or a named op on the thread withdraws the offer; the mark stays, so the next local main asks. While a close is gating or settling, `open`, `send` and thread ops get `thread <id> is closing`. A client lost after `settle` does not stop the settlement. A serve close only marks the thread: it posts no `thread-closed` inbox report.
- `stage` returns the stage of the attached session as `StageReply` (`crates/ralph_server/src/chat/serve_proto/stage.rs`): `form` `view` carries the typed `StageView`, `raw` carries the model text. The client paints the view with its own width and colour. `/stage add`, `done` and `edit` are not served.

## Stop

SIGINT, SIGTERM, SIGHUP or a client `shutdown` feed `Stop` to the supervisor. It moves to Draining. An idle session starts closing at once. Closing stops its maintenance host and waits for any tick, keepalive ping, or scheduled worker start already in progress. A session in a turn gets its turn cancelled (`Cancel`), and it closes only after the turn ends and its `turn_done` or `error` frame is written (`TurnDone` then `Close`). `serve` exits when every session is closed (main releases the `CHAT` lease and the runtime dir goes). If a session does not close within 5 s (`DRAIN_BOUND` in `crates/ralph/src/serve/mod.rs`), `serve` warns and exits anyway, so a stuck turn or maintenance task cannot hang shutdown. While it drains, `hello`, `send` and thread operations get `error` `ralph serve is shutting down`. A stop waits for a close that is gating or settling; the 5 s bound does not run while one settles. An unanswered offer does not hold the stop: it is dropped and the mark stays. A stop with an open auto thread records nothing. A second stop does nothing.

## Program resume

`ralph chat --connect` reports `ralph chat --connect <absolute socket>`, plus `--no-inbox-sound` and `--no-inbox-notification` when set, before it connects. Ctrl-D, and Ctrl-C while it waits for `serve`, clear the record. SIGTERM, SIGHUP and an error keep it.

When stdout is a terminal, `serve` reports `ralph serve --store <store>` with OSC 7577 after it binds the socket. The gate, the `[chat] program_resume` key and the limits are the ones of [ralph chat](../guide/ralph-chat.md#program-resume). A client `shutdown` or Ctrl-C clears the record after the drain. SIGTERM and SIGHUP keep it, and so does an exit with an error. If the SIGTERM and SIGHUP handler cannot be installed, the record is kept.

## Maintenance

- Main and each open thread have their own attachments directory and maintenance host. The host runs queued watches, armed schedules, inbox checks, and configured idle keepalive. Main runs the daily drift check. A successful reply starts the usual memory nap.
- Each fresh report stays unread. Serve sends one `inbox` frame with envelope id `0` to every greeted client, regardless of the client's attached session. The body carries `thread` (null for main), `report` (`WireReport`: worker, status, timestamp `at`, and text, all strings), and the session's total `unread` count. Reports that fit the frame travel in full. If a frame would exceed 1 MiB, serve caps the report's worker, `at` and text at 32 KiB each for transport. The inbox retains the original report.
- `ralph chat --connect` opts in. At its next socket read it displays the session, worker, status, unread count, and report text on one line of up to 240 characters. A push can arrive between replies or during a turn. A `blocked` or `question` report also raises the inbox alert. Any other status, one the client does not know included, prints the line only.

## Limits

- `NOTICE_SINK` is process-wide. All sessions share it.
- Worker ownership is per open session. Each open gets the instance `pid@start#n` for its store, and the owner records of its workers carry it. When a thread or main closes and opens again in the same process, the new session reclaims the owner records the closed session left: it stops their agent groups and drops their queued prompts. Records of other processes follow the pid rules as before.
- There is no live end-to-end test. Unit tests cover the supervisor, the frames and the routing.

## Client (`ralph chat --connect <SOCK>`, hidden)

Served:

- Plain text: a `send` to the attached session.
- `/answer <worker> <request> <option>`: one `answer` frame for the attached key. All three words are required, else the usage line prints. The frame takes the same answer-file path as the `reply` tool, so a stale or unknown request is refused by the host. The connection thread waits up to the 30 s handoff timeout. An `error` leaves the chat open. The terminal chat prints `/answer is only served over --connect`.
- `/thread switch|main|open [--model]|pull|park|revive|drop|merge [--view]`: one `thread` frame. The reply text is printed. The attached thread changes only after a `done` reply.
- Ctrl-C: `cancel` for the attached key, sent on a second connection.
- Ctrl-D: detach. The client closes its connection. `shutdown` is never sent. This is a user quit: it clears the resume record.
- SIGTERM / SIGHUP: detach and exit 0 at the prompt or mid-request; neither `cancel` nor `shutdown` is sent.
- Tool blocks: `serve` runs every turn with tool blocks on, so `turn` frames carry `ToolInvocation` and `ToolResult` blocks. The client prints them only when its stdout is a terminal, the same gate as the terminal chat. Piped, it drops them and prints the rest.
- Inbox alerts: the sound and the notification of [Inbox alerts](../guide/ralph-chat.md#worker-inbox), with the same focus check and the idle terminal state. The client reads the `[chat] inbox_alert_*` keys from its own config and obeys `--no-inbox-sound` and `--no-inbox-notification`. If the config does not load, it warns and uses the defaults. The Edit ask opens `[chat] editor` from that config, then `$VISUAL`, `$EDITOR`, then `vi`.
- Dial: while the socket is missing, refuses connections or closes before the `hello` reply, the client tries again, from 250 ms doubling to 5 s. It prints one waiting notice. Ctrl-C quits and clears the resume record. SIGTERM / SIGHUP quits and keeps it. Any other dial error, an `error` reply to `hello` included, ends the client.
- Attach: the client sends `status` and prints `<key>: <state>, <n> unread[, blocked: <ids>]`. The terminal status line (OSC) is not sent.

- `/send-it ...`: one `send_it` frame, see [/send-it](#send-it). A question is answered at the prompt. Ctrl-C during a run cancels it.

Not served (prints `<line> is not served over --connect`): `/thread ls`, `/stage add`, `/stage done`, `/stage edit`, inbox, hold, shell, cost. `/thread close` and `/stage`, `/stage raw` are served; see [Close and settle](#close-and-settle). Ctrl-D still detaches.

Errors:

- An `error` frame (`main is busy`, `ralph serve is shutting down`) is printed. The prompt returns.
- A connection that drops during a line is dialled again, see below. On the first connect, a drop between the `hello` reply and the `status` reply ends the client. So does any other I/O error.

Reconnect:

A drop shows at the next line you send. There is no idle poll. The client waits as for the first dial, sends `hello`, and for a thread sends `switch` and `status`. If the thread is not open, it sends `main`, stays on main and says that `/thread open <T>` opens it. It never opens a thread itself. Ctrl-C while it waits quits and clears the resume record. SIGTERM / SIGHUP quits and keeps it.

| Drop | Attachment | The line | Printed |
|---|---|---|---|
| the write failed | restored | sent once more | `reconnected` |
| the write failed | fell back to main | not sent | `reconnected, thread not open, not sent` |
| closed or reset after the write | any | not sent | `reply lost, not sent again` |
| second drop of the same line | any | not sent | `reply lost, not sent again` |

Limits:

- No re-bind of a running turn. A re-attach during a turn gets `<key> is busy`. That turn's events are lost.
- A new client always attaches to main. After a `serve` restart no thread is open, so a thread client lands on main.
