# ralph serve Command

Spec: [docs/contributing/ralph-serve.md](../contributing/ralph-serve.md).

A connected `/web` runs in the client on the host where the store lives. It requests the attached path with `Store`, validates its root and keeps the view across same-root switches and reconnects; from a remote host where the store directory is absent, `/web` prints a refusal explaining that `/web` must run on the host running `ralph serve`. The token never enters socket frames.

## Socket

- Path: `<home>/.ralph/run/serve-<key12>/serve.sock` (`<home>` from `getpwuid_r(geteuid())`, no environment variables), where `<key12>` is the first 12 hex characters of the SHA-256 of the canonical store path (`StoreKey`).
- The directory is 0700 and the socket is 0600. The runtime root is checked by `ensure_store_root()`.
- `serve` holds the `CHAT` flock before it binds, so a socket file left at the path is stale and is removed.
- A peer whose uid is not the uid of `serve` is dropped before any frame is read.
- The socket directory is removed when `serve` stops.

## Turns

- A session runs one turn at a time. A `send` to a busy session gets `error` `<key> is busy`. A `send` to a session that is not open gets `<key> is not open`. A `switch` opens the session of a thread that is open on disk (`Input::Attach`); a thread that is closing, or that has the `closed` mark and no live session, is refused.
- `inbox` carries the line as typed, and `serve` (`crates/ralph/src/serve/inbox.rs`) routes it, so a stale unread count in the client starts no turn. It claims the session before it drains the queue. Reports drained for a turn that fails or is cancelled do not go back to the queue, as in the local chat; they are in the chat log.
- `hold` (`crates/ralph/src/serve/hold.rs`) waits inside the busy slot and marks the session idle for keepalive, as a `/send-it` hold does. It polls its connection every 50 ms (`crates/ralph/src/serve/liveness.rs`): `ping` frames receive `pong` and refresh the liveness clock; `hold_end` or any other frame ends the hold, as do `cancel` and a stop. It looks once more after a report matches, before it drains that report. One thread looks and starts the turn, so a `hold_end` that comes before that last look ends the hold and a later one does nothing.
- End of file, a reset or 15 s of silence parks a hold: its thread keeps the busy slot for `HOLD_REBIND_GRACE` (30 s) and starts no turn. `hold_resume` with the id from the `holding` frame moves the hold to the new connection, also from a connection that still looks alive. The client numbers the resumes of one hold from 1 and sends the `number`. The seat refuses a lower number than it has seen with an error, so a late old resume never takes the hold from the live connection. A new hold starts again at 1. `HoldSeat` (`crates/core/src/serve_hold_seat.rs`) says which thread owns the hold, so a thread that lost it never frees the slot. The client sends `hold_resume` with the envelope id of its first `hold`, so a later `rebind` finds the report turn. The hold leaves the seat just after the turn log starts: a client that gets `hold_gone` finds that turn. The seat remembers the last hold that started a turn, so `hold_gone` says if the report was read.
- Before the end of a `send`, `inbox` or `hold` turn, `serve` can send one frame, which the turn log keeps for a client that comes back: `unanswered` (the turn was cancelled; the client puts a typed message back as the draft), `hold` `{line}` (auto-hold: the client starts it) or `prefill` (the suggested reply). A `/send-it` run sends none of the first two.
- At startup, before the socket binds, `serve` opens every thread that is not closed, parked or merged (`reopen_threads`). It reads `thread.json` again under the thread claim, so a thread parked, merged or dropped meanwhile is skipped, and it never writes the file: the `refused` note stays. A thread that cannot open is a warning. A `serve` on a thread's own store opens no other thread.
- `cancel` stops the turn of a session key. Send it on another connection: the sender is blocked while its own turn runs. A `cancel` to an idle session gets `<key> is not running a turn`.
- Each turn gets a fresh cancel token. A `cancel` ends one turn only.
- The chat's own permission asks (an elevated `mcptools` call that grants do not cover) go to the client that sent the running turn and to each client that watches it, as a top-level `chat_ask` frame (`ServerMsg::ChatAsk`) with the envelope id of that `send` or `watch` and `content` holding the request token as `request_id`. The ask is held until it is answered, the turn is interrupted or `serve` stops; there is no timeout. The first answer wins. When no client got the ask, serve denies at once. Asks are not recorded; a new `watch` gets the ones still held. The client answers with `answer` and `worker` `"@chat"`, `request` the token and `option` one of `allow_once`, `deny`, `allow_always`, on a second connection, since the first is blocked by the turn. A stale token gets `error` `No matching main chat permission request.`. The `worker` of an `answer` is `@chat` or a dashed worker id; anything else gets `error` `Worker id '<text>' may only use letters, digits and dashes.` and the connection stays open. A client killed or silently lost without answering leaves the ask held, and `serve` does not detect it. `serve` therefore sends each held ask again, as the same `chat_ask` frame with envelope id `0` and ahead of the reply: before the reply to any `status`, for every open session, and before the `error` reply to a `send`, for the session of that `send`; an `inbox` or `hold` request counts as a `send` here. `hello`, `answer`, `cancel` and other frames get none. Any process of your uid that sends one of these gets the token and can answer, even while the first client lives; the first answer wins. Worker permission tokens across Claude, Codex, Cursor, and OpenCode are prefixed with `host_process_token()` (pid + 64-bit `getrandom` entropy).
- `status` is computed on request. `report` is the program status, `Working` while a turn runs. `blocked` is the sorted ids of workers waiting on a permission. `bar` holds the facts of the status bar; its cost is the one of the local chat, from the usage ledger. A `bar` request gets the same reply and sends no held ask again; the client polls with it.
- A `turn` frame over `MAX_FRAME_BYTES` is cut by `turn_frame()` before it is written: the text of every tool result is halved, largest first, until the whole encoded frame fits, and each cut ends in `…` and sets `truncated` when the result has that field. A frame that already fits is never cut.
- When `serve` is stopped by a signal during a turn, the client gets `error` `ralph serve stopped during this turn. Not sent again.`, not `turn_done`. The log gets the line and a `[ralph] Turn cut off` note.
- A turn writes `turn.json` (its lines and the log length) beside the `turn` marker. After a crash, the next `claim_chat` adds the missing lines and the note, then removes both files.
- A turn streams on the connection that sent it. Other connections see it only with `watch`.
- `serve` keeps one turn per session (`Recording`): its `turn`, `report` and `notice` frames, its next step and its end. It is kept until the next turn of that session starts, the session closes or `serve` stops. Over `TURN_LOG_BYTES` (4 MiB) the oldest frames go, and a watcher first gets the notice `earlier output of this turn was not kept`. That notice, like each notice that is not in the log, has envelope id 0, so a client can count the logged frames of its request.
- `watch` replays that turn on the connection that asked, then stays live to its end. The connection thread reads the recording, so a slow watcher does not slow the turn. With `rebind`, `request` is the envelope id of a turn request and `from` the count of its `turn` frames (but not thinking), `report` frames and `notice` frames that the client has: it plays the rest of that turn, running or ended, and then asks the schedule question if the slot is free and a proposed task still waits. With `observe` it plays from the start a running turn, or an ended one that its sender missed, until one client has played it to the end. The end is recorded after the session is free, so a watcher can send at once. A dead watcher's thread stays until the next event of that turn.
- Each open session runs the headless worker hosts for its own store (main, and each open thread). About once per second `serve` reads the `blocked/` markers of the open stores and broadcasts `ServerMsg::Push { seq, event: PushEvent::Blocked { thread, label, worker, content } }` to every client that sent `hello`, with envelope id `0`. `thread` is the thread id and `label` is its label; main omits `label`. `content` is the front permission request (`request_id`, `tool`, `summary`, `options`) when it is new or changed, and `null` when the request settled. Empty or unparsable markers are skipped. This read stops when draining starts: a closing session leaves the open stores while its markers stay on disk, so a later read would report them settled. Replies, turn events and pushes share one write lock per connection, so lines never interleave. A client with no read loop sees pushes at its next request. `ralph chat --connect` prints each push as one line.
- `hello` replies carry `serve_id: ServeId { generation, nonce }` (combining the `CHAT` lease generation with a 64-bit `getrandom` boot nonce) and `head_seq: EventSeq`. Every broadcast `PushEvent` (`Inbox`, `Alert`, `Blocked`) is appended to a bounded `EventLog` (`crates/core/src/serve_event_log.rs`, 256 frames / 2 MiB) under `Clients` before fan-out. On same-boot reconnect, a client sends `replay` `{ serve_id, after }` and receives missed `ServerMsg::Push` frames followed by `ServerMsg::ReplayEnd { head_seq, outcome }` while buffering concurrent `id == 0` pushes and deduplicating uniformly by `seq > last_seq`. If `serve_id` changed (`serve` restarted), the client resets its local cursor and falls back to `standing`.
- `serve` emits `ServerMsg::Heartbeat { seq }` every 5 s to all greeted clients (`Clients::push`), and answers `ClientMsg::Ping { token }` with `ServerMsg::Pong { token }`. Both sides enforce a ~15 s liveness deadline (`LivenessConfig` in `crates/core/src/serve_event_log.rs`): clients trigger reconnect on silence during turns, `watch`, `hold`, and at the idle prompt; server `WireAsk` (`crates/ralph/src/serve/ask.rs`) aborts and frees the busy slot after 15 s of silence while clients keep long `$EDITOR` / line-input asks alive with `AskKeepalive` (`crates/ralph/src/chat/remote/liveness.rs`).
- `thread_live` returns `{open, busy, attached}` thread ids from `serve`'s open sessions, `Supervisor::busy_threads`, and `Clients::attached_threads` (tracked per greeted client and cleared across all clients when a thread closes or settles). Short-lived side connections never send `switch` so they stay on `Main` and skip interleaved `id == 0` pushes/heartbeats. CLI `ralph thread ls` and standalone chats probe `thread_live` (500 ms timeout) and fall back to read-only `CHAT` lock probing if `serve` is absent or an older server returns an error.
- `standing` covers the open sessions: `covered` lists them with their labels, `blocked` holds one entry per readable marker and `asks` holds each held `@chat` ask. It prompts for nothing. A marker whose name is not a worker id is left out; `serve` logs it and sends the client a `notice` naming it before the reply. A reply over `MAX_FRAME_BYTES` becomes an `error`.
- `notice`: a line of session text, sent point-to-point to the connection that holds the bound sink. Logged broadcasts (`inbox`, `alert`, worker `blocked`) travel inside `ServerMsg::Push`.
- `ask`: a question the server needs answered. `{"kind":"line","prompt":"..."}` is a y/n or text line. `{"kind":"edit","name":"...","content":"..."}` sends the plan text so the client edits a private `0600` local temp file and replies with `EditOutcome` (`saved`, `unchanged`, or `failed`); `serve` writes saved content back atomically. The client answers with `reply` and sends periodic `ping` frames while the prompt or editor is open (`AskKeepalive`). A `reply` with no open question is ignored, with no frame back. Another non-`ping` frame while a question is open gets `error` for its id and the server keeps waiting until `reply` or the 15 s liveness deadline.
- `alert`: `PushEvent::Alert { thread, notice }`, where `thread` is the thread label (`null` for main), pushed with id `0` to every client inside `ServerMsg::Push` when a worker blocks.
- `screen`: `{text, styled}`, a rendered view: `/send-it`, a `command`, or an `inbox` or `hold` request that ran no turn. The client prints `styled` when stdout is a terminal, else `text`.
- `prefill`: `{line}`, the next prompt text after a run or a turn ends. The client inserts it only when the prompt buffer is empty, as local chat does.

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
- `edit` sends an `ask` of kind `edit` with the plan name and text. The client edits a private local temp file and returns the edited text, so `/send-it edit` works across hosts.
- A run drives its steps on the connection that sent `go`, inside one busy slot. A hold polls the inbox and the cancel token and marks the session idle.
- Take-over is Ctrl-C only. In a turn it ends the turn; in a hold it takes over.
- Detach does not stop a run. It continues, notices to that connection are dropped, and alerts reach the other clients. Serve shutdown cancels the run.
- A thread closed and reopened, or a `serve` restart, gives the session a new key: send `go` again.
- The run ends with one `screen` frame. The server sends `prefill` just before it.

Limits:

- A run closes with one `screen` frame and no `turn_done`.
- A hung-up terminal read as closed input before SIGHUP could cancel a task.
- An unanswered schedule question from a live client holds the slot (a silent tunnel releases it after 15 s).
- A `held_item` block at the end of a run shows as a notice.
- A `prefill` is skipped when the prompt buffer is not empty.

## Close and settle

`/thread close [--merge|--drop]` over `--connect` takes two frames, so no wait holds the supervisor lock. The thread moves through three states (`Closing` in `crates/core/src/serve_close.rs`):

- Gating: `close` runs the worker gate, ends the session and sets the `closed` mark. A refusal (live worker, busy turn) keeps the session.
- Offered: serve replied `close_ask` with a close `id`. The client goes back to main, so a later `/stage` or send goes to main, then asks `merge <label> (<id>) into main? 1 curator call, up to 3 [y/n]` (`drop <label> (<id>)? [y/n]` for drop) and sends `settle` with the thread id as `name`, the same `id` and `consent` `yes` or `no`. A second or stale `settle` is refused.
- Settling: the guarded merge or drop runs, as local main does. A refusal keeps the thread and stores the reason (see [Threads](../guide/threads.md#close-from-inside-the-thread)).

A reopen or a named op on the thread withdraws the offer; the mark stays, so the next local main asks. While a close is gating or settling, `open`, `send` and thread ops get `thread <id> is closing`. A client lost after `settle` does not stop the settlement. A serve close only marks the thread: it posts no `thread-closed` inbox report.
- `stage` returns the stage of the attached session as `StageReply` (`crates/ralph_server/src/chat/serve_proto/stage.rs`): `form` `view` carries the typed `StageView`, `raw` carries the model text. The client paints the view with its own width and colour. `/stage add`, `done` and `edit` run through the `command` frame.

## Limits

- `NOTICE_SINK` is process-wide. All sessions share it.
- A write to a client that fails, or a frame that the client does not take within 2 s, closes the sending side of that connection for good. The client reads what was buffered, then end of file; `serve` still reads what it sends, such as the answer to an open `ask`. Accepted: `serve` waits about 2 s once for each stuck client, whatever the frame size, and a reader that takes a few bytes at a time can hold writes for longer.
- Worker ownership is per open session. Each open gets the instance `pid@start#n` for its store, and the owner records of its workers carry it. When a thread or main closes and opens again in the same process, the new session reclaims the owner records the closed session left: it stops their agent groups and drops their queued prompts. Records of other processes follow the pid rules as before.
- There is no live end-to-end test. Unit tests cover the supervisor, the frames and the routing.
