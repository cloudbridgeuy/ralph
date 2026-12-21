# Changelog

## Unreleased

### Breaking changes

- The `/fork <name>` chat command is removed, with no alias. Use `/thread open <name>`; typing `/fork` now sends the text as a normal message. (GUZ-1619)
- No worker runs in tmux: the tmux Claude worker is removed, and the default `claude` harness is now the headless Claude worker. The `claude-headless` and `tmux` names are no longer accepted, and the old `cursor: true/false` worker records no longer load. Store dirs `claude-headless*` are now `claude*`. (GUZ-1538, GUZ-1849)
- The `[claude] shell` setting is removed. `ralph config check` reports it as `unknown key: claude.shell`. Delete the key from your config. (GUZ-1843)
- Chat no longer sends an automatic continue message after a worker API error. Existing config files still load. `ralph config check` flags `chat.auto_continue` as an unknown key. Remove the key from your config. (GUZ-2030)
- `close_worker` no longer takes `force`, which closed a tmux session tagged with another chat's store or with no tag. (GUZ-1846)
- Inbox alerts no longer ask tmux whether you are looking at the chat. In tmux, a new report now alerts also while you do; `[chat] inbox_alert_unknown_focus = "silent"` mutes every inbox alert. (GUZ-1844)

### Upgrade

1. Close all workers, in every chat, before you reinstall. The new build can neither see nor stop a worker that still runs in tmux; run `tmux ls` to find one.
2. Delete the old store dirs by hand: `rm -r <store>/claude-headless*`.
3. Run `ralph worker verify claude` again.

### Features

- `ralph chat --connect <SOCK> --prompt` opens a prompt pane: only the status line and the prompt, no transcript. The status line shows a pair ID (`--pair <ID>`, or two generated words) and `no output pane` while nothing follows it. During a turn the prompt stays open, the status line says `turn running`, and a sent line goes after the turn. The serve protocol is now v16: restart `ralph serve` after the upgrade. (GUZ-2147)
- `ralph chat --connect <SOCK> --output --follow <ID>` opens an output pane: it shows the sent messages, replies, turn results and notices of the prompt pane with that pair ID, and goes with it to another thread. Several output panes can follow one ID. Ctrl-C or Ctrl-D only detaches the pane. The prompt pane must be open first. The serve protocol is now v17: restart `ralph serve` after the upgrade. (GUZ-2148)
- A prompt pane with an output pane sends the results of reading commands (`/workers`, `/stage`, `/help`, `/diff`, `/view`, `/config` and similar) to the output pane. A question (permission ask, `/send-it go`, y/n merge or drop) shows in full in the output pane; the prompt pane shows `answer pending: y/n` and takes the answer, and the output pane shows `answered: <key>`. With no output pane following, the prompt pane shows all of it as before. Type `?` at the hint to print the full question in the prompt pane. An output pane that opens or reconnects while a question waits shows the question once. Protocol stays v18. (GUZ-2152)
- The `ralph serve` guide has a split panes section: the prompt and output pane commands, what each pane shows, pairing, lifecycle, limits, and recipes for Rex and tmux. The CLI reference has a table of `--prompt`, `--pair`, `--output` and `--follow`. (GUZ-2154)
- `[schedule] harness` and `model` choose where scheduled workers run; unset is claude, as before. opencode is not supported yet and is refused before the worker starts. The "did not start" alert now says that the schedule was removed. (GUZ-1895)
- `[schedule] harness = "cursor"` now runs. A scheduled cursor worker runs shell commands except `git push`, `gh pr`, `gh api` and the `mcptools` CLI, and cannot call mcptools `execute` or `call_tool`; before, every shell command was denied. (GUZ-1896)

### Fixes

- An output pane no longer exits quietly 15 seconds after it starts to follow. It now pings `ralph serve`, so it keeps following when its prompt pane leaves and comes back. Protocol stays v18. (GUZ-2163)
- The worker capability matrix now tells the truth. claude and codex `unattended` are partial: a scheduled claude worker can write outside its worktree, and codex keeps the git common dir writable. agy `report`, `perm-yolo` and `resume` and cursor `perm-yolo` are full. The cursor, codex `perm-yolo` and claude `resume` reasons now name the real limits. (GUZ-2046)

## v0.4.0 - 2026-11-04

This release adds threaded work (fork, squash and rebase merge, park and revive), a reworked `/send-it` with a planning driver, and chat commands for nudging workers, holding progress, running local shell commands with `!!`, and rendering markdown with `/view`. It also adds a usage ledger that prices every agent call at list rates by token kind, `ralph worker verify` for all five harnesses, hardens external inbox reports against control and bidi characters, and fixes several worker, snapshot, and upgrade bugs, including musl hosts downloading the glibc asset.

### Features

- Split chat prompt into frozen block and live tail (GUZ-413)
- ralph wire: OpenAI Chat Completions and Responses providers (GUZ-773)
- chat: `!!<command>` runs a shell command locally without starting a turn (GUZ-783)
- Shell cells: separate stdout/stderr blocks and stream output live (GUZ-792)
- ralph: expose the inbox target to agents via an environment variable (GUZ-1142)
- chat: /hold progress line and stall auto-continue (GUZ-1169)
- ralph chat: startup recap of the previous session (chat.resume_summary, --skip-summary) (GUZ-1189)
- chat: /nudge <id> [text] asks a worker for progress without a model turn (GUZ-1191)
- Bare /nudge auto-selects the only running worker (GUZ-1196)
- `ralph worker verify` for all five harnesses (drift guard phase 1) (GUZ-1202)
- Add `assumptions:` line to WORKER_PROMPT worker reports (GUZ-1215)
- /view <file.md>: render a markdown file in chat with inline images and mermaid as pictures (GUZ-1221)
- /view and mermaid colours from ralph's own palette, plus a mermaid styling pass (GUZ-1225)
- Threads S1: fork, drop and ls with prefixed ids (GUZ-1230)
- Threads S2: squash merge into main via inbox (GUZ-1231)
- Threads S3: park, revive and pull from main (GUZ-1232)
- Threads S4: ownership guards (GUZ-1233)
- Threads S5: /fork opens a thread in a new Rex pane (GUZ-1234)
- Threads S6: rebase merge as labelled block append (GUZ-1235)
- send-it S1: run plan core types, parse, render, advance(); delete the reply classifier and countdown (GUZ-1249)
- send-it S2: propose_run tool, /send-it text|edit|go|status|off, run.toml store (GUZ-1250)
- send-it S3: driver loop, hold integration, measurable criteria, stops and alert (GUZ-1251)
- Telemetry T1: usage rows price every agent call at list rates by token kind, with 5m/1h cache-write tiers, rows for partial turns and subagent rows (GUZ-1310)

### Improvements

- ralph wire diff: servable tokens should use the writer's breakpoints (GUZ-803)
- claude-headless workers: pass --strict-mcp-config so user MCP servers don't load (GUZ-1227)
- worker: record usage rows for claude-headless workers; check cursor ACP for token data (GUZ-1258)
- worker: GUZ-1258 follow-ups — close cleanup honours inherited CLAUDE_CONFIG_DIR, relative path, turn-end test (GUZ-1302)

### Fixes

- Default model parity across harnesses (GUZ-736)
- Configurable default codex worker model ([codex] model) (GUZ-948)
- Worker usage rows record a canonical store path that differs from main and nap rows (GUZ-1042)
- upgrade: musl hosts download the glibc asset (GUZ-1184)
- Release-notes draft includes stray 'next: … Go?' chatter line (GUZ-1188)
- Release workflow uses Node 20 actions (upload-artifact@v4) that GitHub deprecated (GUZ-1190)
- Queued `!` cell merges with other queued lines, running them as shell (GUZ-1199)
- Worker snapshot fails forever after a stale index.lock in the side repo (GUZ-1216)
- `ralph worker verify claude-headless --live`: check the ralph-worker MCP connection (GUZ-1219)
- Harness drift detection: free verify on version change, inbox alert on failure (drift guard phase 2) (GUZ-1242)
- Drift guard follow-ups: surface lock errors, fix doc line, Safety wording, loser-run exit (GUZ-1242 review) (GUZ-1247)
- Flaky thread tests: 'thread auth is in use by pid N' under parallel cargo test (GUZ-1248)
- chat: turn snapshots include the store folder when it lives inside the worktree (snapshot repo snapshots itself) (GUZ-1259)
- Hidden tool output leaves pending tool calls and file snapshots in memory until the stream processor drops (GUZ-1348)

### Other

- fix(worker): accept SHA-256 ids in the diff range
- fix(worker): record the merge-base as base_sha on respawn
- fix(worker): guard the git diff range
- fix(worker): diff the close row from the spawn base_sha
- feat(worker): record the turn count of a worker on its close row
- feat(worker): record the diff size of a worker on its close row
- feat(worker): record the phase of a worker on its spawn row
- fix(worker): open the lifecycle log with O_NOFOLLOW
- fix(worker): record the close row right after the close steps
- fix(worker): log the spawn row only after the launch succeeds
- fix(worker): keep chat nudges out of the lifecycle log
- feat(worker): log replies and reports to analytics/workers.jsonl
- feat(worker): log spawn and close to analytics/workers.jsonl
- fix(worker): write the stop hook config store as an absolute path
- fix(worker): load the stop hook config by the written store path
- fix(chat): load the store config by its written path
- fix(snapshot): map a thread store to its main store by its written path only
- fix(snapshot): word the root-store warning for both store kinds
- fix(snapshot): map a dot-dotted thread store to its main store
- fix(snapshot): exclude the main store snapshot repo when the main store is the repo root
- fix(snapshot): map a thread store to its main store before resolving symlinks
- fix(snapshot): name the path that is not excludable in the UTF-8 warning
- fix(snapshot): exclude the main store from thread and thread-worker snapshots
- feat(snapshot): compute exclude pathspecs for the snapshot store
- feat(inbox): name the refused character in external report errors
- fix(inbox): allow U+200C and U+200D joiners in external reports
- fix(inbox): strip one leading BOM from external reports
- fix(inbox): refuse bidi and zero-width format characters
- fix(inbox): refuse U+2028 and U+2029 in external reports
- fix(inbox): refuse control characters in external reports
- fix(chat): mark every line of external report text as untrusted
- feat(cli): add ralph inbox post to deliver an outside report
- feat(chat): frame external reports as untrusted outside data
- feat(inbox): build an external report record in core
- plus 22 other commits

## v0.3.0 - 2026-11-02

Version 0.3.0 adds background watches, a `/diff` command, and new worker harnesses for Codex, opencode v2, and Cursor over ACP. Chat gains richer memory and recall, an opt-in vi edit mode, Kitty image rendering, and mermaid state diagrams. Workers now report token usage and diffstats, and the release adds `ralph wire`, `ralph config check`, and `ralph upgrade`.

### Features

- Watch runner core: spawn shell watches, post to inbox on exit (GUZ-482)
- Watch timeout config: [chat] key, default 1h (GUZ-483)
- Persistent watches: save in .memory/ and restart with remaining time (GUZ-484)
- watch MCP tool and approval rule in the chat system prompt (GUZ-485)
- /watch command (start, list, stop) and active watches in the status line (GUZ-486)
- ralph chat: index-first recall (ID + preview list, zoom for full text) (GUZ-559)
- Chat prompt: opt-in vi edit mode ([chat] edit_mode) (GUZ-575)
- opencode v2: core types and turn mapping for server events (GUZ-580)
- opencode v2: server host (start, health, reconnect, restart, stop) (GUZ-581)
- opencode v2: spawn, reply, nudge, permissions, close and resume over HTTP (GUZ-582)
- Diff core: pure change requests and capped text output (GUZ-595)
- Chat turn snapshots in the turn loop, with pruning (GUZ-596)
- changes MCP tool for the chat model (GUZ-597)
- Attach a diffstat to every worker report (Claude and Cursor) (GUZ-598)
- Spike: per-turn change tracking for opencode workers over the server API (GUZ-599)
- /diff command through the configured pager (GUZ-600)
- chat-mcp worker tools call into `ralph chat` over a Unix socket (GUZ-602)
- Cursor workers: log ACP traffic and agent acp stderr, surface pending permission requests (GUZ-606)
- Cursor workers: [cursor] permissions = "yolo" config to auto-answer permission requests (GUZ-607)
- Render mermaid stateDiagram / stateDiagram-v2 in chat (GUZ-612)
- Port, capabilities, reducer and capability-drift test (pure core) (GUZ-625)
- Epic: Claude headless adapter: stream-json over stdio (GUZ-632)
- Probe all Codex capabilities and safety assumptions (GUZ-643)
- Add HarnessId::Codex and spawn capability declaration (GUZ-644)
- Implement Codex app-server JSON-RPC over shared stdio (GUZ-645)
- Connect Codex activity and child exit to shared heartbeat (GUZ-648)
- Add Codex durable resume, safe close and model selection (GUZ-649)
- Configurable empty-submit behaviour in ralph chat (GUZ-652)
- Chat memory: preserve recent messages verbatim within a configurable token budget (GUZ-706)
- Chat memory: fall back to descendants when a selected summary is missing (GUZ-707)
- Chat memory: add paginated range reads for raw messages and leaf summaries (GUZ-708)
- Cursor adapter: Activity, ProcessGone and child-exit poll (GUZ-715)
- Cursor adapter: report Model capability as Unsupported (GUZ-717)
- Configurable default opencode worker model (GUZ-722)
- Configurable default claude worker model ([claude] model) (GUZ-738)
- nap: fall back to source text cut to 512 bytes when a summary fails (GUZ-740)
- Chat resilience: retry with backoff and zoom timestamps (GUZ-743)
- LLM call inspector: per-call wire log of prompts, tokens and cache (GUZ-765)
- ralph wire: core types, SSE decoder and response decoding (GUZ-766)
- ralph wire: Anthropic provider (GUZ-767)
- ralph wire: optional dollar price tables and `ls` dollar column (GUZ-770)
- ralph wire: `show N` (GUZ-771)
- ralph wire: `diff A [B]` with cache-miss explanation (GUZ-772)
- chat: stream-json session transport (GUZ-781)
- Spike: render images in chat replies via the Kitty graphics protocol (Ghostty) (GUZ-922)
- Layered config: global config.toml merged with an optional <store>/config.toml (GUZ-923)
- Configurable main-thread prompt: split SYSTEM_PROMPT, prompt_file, append files, CLAUDE.md/user-settings switches (GUZ-924)
- Kitty images under tmux (passthrough) (GUZ-925)
- Kitty images: JPEG, GIF and WebP support (GUZ-926)
- Kitty images: detect support with the graphics query instead of env vars (GUZ-927)
- Kitty images: draw pasted [Image #N: path] attachments (GUZ-928)
- chat: run deterministic slash commands immediately during a running turn (GUZ-929)
- /workers: config to choose table or list rendering (GUZ-950)
- chat: `help` MCP tool so the main thread can answer questions about ralph's own commands (GUZ-972)
- help tool: `config` topics so ralph chat can explain and edit its own config (GUZ-977)
- Add `ralph config check` to validate config.toml (GUZ-979)
- Chat: tell the main thread it can show images in replies (GUZ-989)
- chat: keep the 1h prompt cache alive overnight with cheap idle pings (GUZ-991)
- workers: `ralph worker verify <agent>` runs a local spec and silences the version warning on pass (GUZ-996)
- /workers: make list and table views prettier, starting with colour (GUZ-998)
- Worker usage record: per worker per model token counts, written every turn (GUZ-1001)
- Collect worker token usage from claude, codex, opencode and cursor (GUZ-1002)
- Price worker tokens with the ralph wire price table (GUZ-1003)
- /workers costs: totals by harness and model (GUZ-1004)
- workers: make the shell used to start claude workers configurable ([claude] shell) (GUZ-1007)
- Collect codex worker token usage (GUZ-1033)
- Collect opencode worker token usage (GUZ-1034)
- [claude] config_dir: choose the claude config dir (subscription) for chats and workers (GUZ-1037)
- Price codex worker rows: add OpenAI models to the wire price table (GUZ-1040)
- chat-mcp: give the main thread a tool to check its own workers' status (GUZ-1047)
- chat prompt: suggest /hold, watch or schedule instead of "check back later" (GUZ-1051)
- chat input: Tab completion for /hold arguments (GUZ-1052)
- chat: show a clickable full path under every drawn image (GUZ-1083)
- claude-headless S2: permission requests (can_use_tool) answered by request id (GUZ-1112)
- claude-headless S3: interrupt a running turn (GUZ-1113)
- chat: deterministic history commands for the user (/read, /zoom, /recall, /search) (GUZ-1159)
- chat: /send-it auto-accepts routine suggested replies with a countdown (GUZ-1162)
- release: generated release notes and Linux builds in the release pipeline (GUZ-1165)
- cli: ralph upgrade installs the latest GitHub release (GUZ-1166)
- chat: session name in the status bar and terminal title (GUZ-1170)
- chat: auto-hold on bare /hold and multi-target /hold (GUZ-1171)

### Improvements

- Render: pretty-print long Bash tool commands (GUZ-451)
- Guard: two ralph chat processes on one store can mix turns (GUZ-544)
- Inbox: /inbox next and /inbox N send a report to the main thread (GUZ-549)
- Docs: /inbox command reference in docs/context/ralph-chat.md (GUZ-550)
- Cursor ACP ~/.cursor leftover cleanup on close (model choice dropped) (GUZ-570)
- Cursor ACP cancel-and-resend: interrupt the current run with a new message (GUZ-571)
- CI: move runners from ubuntu-24.04 to Ubuntu 26.04 (GUZ-572)
- Chat status line: nvim-style powerline segments (GUZ-574)
- Chat status bar: state-aware mode block with a colour per mode (GUZ-576)
- opencode v2: delete the tmux opencode path and the TS hook plugin (GUZ-584)
- Docs: Cursor rewrites ~/.cursor/cli-config.json on every agent acp start (GUZ-585)
- Core: WorkerKind replaces the cursor bool (GUZ-588)
- Shell: HeadlessHost trait (Cursor + opencode) (GUZ-590)
- Docs: headless worker model and adding a harness (GUZ-591)
- docs: update ralph-chat.md for chat-mcp over the chat Unix socket (GUZ-608)
- Configurable Ctrl+G editor command: [chat] editor (GUZ-611)
- Update README and top-level CLI usage text to match what ralph does now (GUZ-615)
- Measure mutation cost and add cargo-mutants configuration (GUZ-617)
- Phase 1: establish local ralph_core baseline and triage survivors (GUZ-618)
- Phase 2: extend local mutation baseline to selected ralph pure modules (GUZ-619)
- Add advisory PR-diff mutation CI with a hard 45-second cap (GUZ-620)
- Document mutation testing and correct toolchain guidance (GUZ-621)
- Split core/worker.rs: move MCP schema and parsing to worker/mcp.rs (GUZ-623)
- Collapse Harness, WorkerKind and the opencode bool into HarnessId (GUZ-624)
- ACP protocol module not tied to Cursor (GUZ-628)
- Cursor adapter: ACP frames encode/decode (GUZ-629)
- opencode adapter: opencode REST over HTTP+SSE on the HeadlessWorker port (GUZ-630)
- Delete old headless paths (GUZ-631)
- Claude headless adapter (b): permissions and interrupt (GUZ-637)
- Claude headless: resume and close (GUZ-640)
- Codex app-server adapter (GUZ-642)
- Validate headless capability cells and the 300 s worker_quiet_secs default (GUZ-651)
- Chat memory: add ranked lexical search over original messages (GUZ-710)
- Chat memory: release the exclusive store lock during summarizer calls (GUZ-711)
- Cursor adapter: ACP HeadlessWorker implementation and interrupts (GUZ-714)
- nap: show the summariser where an over-long summary overflowed (GUZ-741)
- Restore the deleted opencode reply test (a_reply_to_an_opencode_worker_queues_a_prompt_entry) (GUZ-748)
- ralph wire: proxy and recorder (bare `ralph wire`) (GUZ-768)
- ralph wire: `ls` and `sessions` views (GUZ-769)
- chat: remove the per-turn timeout (GUZ-776)
- chat: replace per-turn prompt byte fields in usage.jsonl with status-line fields (GUZ-777)
- chat: remove /private (GUZ-778)
- chat: parse usage on assistant events (GUZ-779)
- chat: persistent chat turn + remove frozen_window (GUZ-782)
- Remove dead code in opencode server-record launch (GUZ-747 follow-up) (GUZ-797)
- Kill 26 surviving shell_format.rs mutants (missing assertions) (GUZ-811)
- Cursor capability matrix: close cell should be Full (GUZ-835)
- Split status_segments.rs before new status cells (GUZ-839)
- chat: show suggest_reply pre-fill in its own colour (GUZ-949)
- chat: log suggest_reply outcomes (accepted / extended / discarded) to suggestions.jsonl (GUZ-951)
- theme: make every hard-coded colour configurable through config (GUZ-952)
- /help: expand thin entries for /watch start, /diff last vs ago, and /inbox N (GUZ-976)
- Move chat_help.rs tests to chat_help/tests.rs (file at 1000-line lint limit) (GUZ-987)
- config: review follow-ups for layered config (GUZ-923) and prompt switches (GUZ-924) (GUZ-990)
- chat: review follow-ups for reply images prompt (GUZ-989) (GUZ-993)
- chat: review follow-ups for idle cache pings (GUZ-991) (GUZ-1005)
- worker: review follow-ups for ralph worker verify (GUZ-996) (GUZ-1006)
- chat: /config shows the running config with the full paths and env vars that produced it (GUZ-1009)
- usage: review follow-ups for the global usage record (GUZ-1001) (GUZ-1031)
- config: review follow-ups for the configurable claude worker shell (GUZ-1007) (GUZ-1032)
- workers: review follow-ups for claude worker usage rows (GUZ-1002) (GUZ-1039)
- workers: review follow-ups for codex worker usage rows (GUZ-1033) (GUZ-1041)
- workers: review follow-ups for codex OpenAI prices (GUZ-1040) (GUZ-1043)
- workers: check whether opencode input tokens include cache writes (GUZ-1043 follow-up) (GUZ-1045)
- workers: review follow-ups for opencode worker usage (GUZ-1034) (GUZ-1046)
- chat: review follow-ups for the frozen older-view cut (GUZ-1048) (GUZ-1053)
- chat: review follow-ups for the token reminder switch (GUZ-995) and one chat per store (GUZ-544) (GUZ-1063)
- chat: review follow-ups for the model's workers tool (GUZ-1047) (GUZ-1065)
- chat: review follow-ups for /workers costs pricing (GUZ-1003, GUZ-1004) (GUZ-1072)
- chat: allow Ctrl+G (external editor) in the queue editor during a turn (GUZ-1168)

### Fixes

- close_worker removes the worker's Claude transcript folder and trust entry (GUZ-520)
- Prefill the chat editor with the last reply and a separator (GUZ-524)
- ralph chat: /private one-shot turns kept out of log and memory (GUZ-558)
- ralph chat: worker check misfires while a worker waits on subagents (GUZ-561)
- Worker state: detect background-subagent footer and reset to working on new message (GUZ-578)
- Idle Cursor worker interrupt says 'running turn was cancelled' (GUZ-586)
- Close and cleanup dispatch on the harness (GUZ-589)
- Workers: failed spawn must not leave .worktrees/<ID> and worker/<ID> behind (GUZ-601)
- Opencode server record: check liveness before use and remove stale records (GUZ-603)
- close_worker breaks when the worker's recorded base branch is merged or deleted (GUZ-604)
- Opencode close can run before the restarted chat re-attaches the host (GUZ-605)
- Leftover-workers warning wrongly flags Cursor workers (no tmux session) (GUZ-609)
- Colour + and - in diff stats with a file count, like (+64/-8, 4 files) (GUZ-610)
- close_worker cleanup: long-path slugs, concurrent ~/.claude.json swaps, float drift (GUZ-614)
- Heartbeat: liveness rules, grouped alerts and worker_quiet_secs (GUZ-626)
- Claude headless: drift-test cells, capability-driven schema text, docs, opt-in harness (GUZ-641)
- Connect Codex queued turns and worker reports to port effects (GUZ-646)
- Implement Codex scoped ask/yolo and confirmed interrupts (GUZ-647)
- Verify Codex capability drift and lifecycle safety (GUZ-650)
- Chat memory: index known-ID reads instead of reloading the entire archive (GUZ-709)
- changes diffstat counts commits pulled in by a worker rebase (GUZ-716)
- /diff: say "no changes" on empty ranges; reserve last/ago/now as worker ids (GUZ-721)
- Model error messages say what to do (GUZ-737)
- Configurable default cursor worker model ([cursor] model) (GUZ-739)
- Diagnose the per-turn ~8k-token cache write (GUZ-744)
- opencode gone alert never fires: revive_all clears gone markers before the monitor sees them (GUZ-745)
- Reap orphaned opencode serve after the chat is SIGKILLed (GUZ-746)
- Write opencode server record before the health wait (GUZ-747)
- Chat memory: read cursor must record raw vs summary mode (GUZ-774)
- chat: reset policy and reset_turns/reset_tokens config (GUZ-780)
- Chat turn reported as failed (exit -1) when claude outlives the 3 s shutdown grace after its result (GUZ-785)
- Cancelling a turn leaves the cancelled message in the persistent claude process (GUZ-787)
- Persistent claude process that dies while idle is not respawned (GUZ-788)
- Output claude writes after its result spills into the next turn (GUZ-789)
- claude process group may survive chat exit via process::exit on lost input (GUZ-790)
- Chat session: detect turn end by parsing the event type, not a text match (GUZ-794)
- Chat session: wait for reader threads before finishing a turn when claude exits (GUZ-795)
- ralph wire: Ctrl-C drops in-flight calls; harden the store directory (GUZ-796)
- ralph wire ls/sessions: tolerate in-progress and damaged sessions (GUZ-799)
- wire pricing cleanup: partial-row marks, docs, override validation, dead code (GUZ-800)
- ralph wire show: four minor output and doc defects (GUZ-801)
- ralph wire diff: moved cache breakpoint reads as divergence, plus four edge-case defects (GUZ-802)
- Alert when a Claude (tmux) worker crashes (GUZ-804)
- ralph wire diff --json reports prefix_changed when nothing diverged (GUZ-805)
- Cursor worker resume fails after a clean chat exit ("Session not found") (GUZ-808)
- Show the leftover hint for a Cursor worker quit during its first turn (GUZ-810)
- Bare Dockerfile/Makefile get no language; truncate_string panics when max_len < 3 (GUZ-817)
- wire: proxy hardening follow-ups from GUZ-796 (GUZ-818)
- chat: tune reset turns and context threshold from measured cost (GUZ-819)
- Queue messages part 1: Ctrl-Q pause, queue entries, merged send at turn end (GUZ-833)
- Queue messages part 2: running/done status and Ctrl-Q back-out (GUZ-834)
- Cursor: kill the agent acp process group on agent death (GUZ-836)
- Thread cell: turn N/30, ctx %, cache TTL, reset mark, shift hint; session-total $ (GUZ-840)
- /help: deterministic list of commands, keybindings, and status bar legend (GUZ-841)
- /workers and /workers <id>: local deterministic view (GUZ-844)
- Worker protocol: set_status tool, ticket at spawn, PR fallback (GUZ-845)
- /workers remote status: Linear and Jira via mcptools, GitHub PRs via gh (GUZ-846)
- codex: remove the worktree trust entry from ~/.codex/config.toml on close (GUZ-847)
- Status bar: give the thread cell's shift count a unit (GUZ-856)
- Chat MCP calls route to another chat when two chats share a store (store/mcp.json) (GUZ-857)
- Worker protocol: ticket field at spawn and PR report fallback (GUZ-918)
- chat: continuation lines of a multi-line prompt render in a different (whiter) colour than the first line (GUZ-930)
- chat: suggest_reply tool pre-fills the next prompt (GUZ-933)
- Typing during a turn without Ctrl-Q silently drops input (GUZ-935)
- chat: /hold [source] one-shot with HOLD status and exit key (GUZ-947)
- Headless workers: a cancelled turn posts no report reminder, so the worker goes quiet (GUZ-953)
- chat: suggest_reply must not end the turn (call it first, no confirmation text) (GUZ-956)
- chat: scheduled tasks, command kind (GUZ-959)
- chat: scheduled tasks, worker kind with enforced no-push (GUZ-960)
- chat: report ralph state to Rex via OSC 7501 (Program Status Protocol) (GUZ-980)
- chat: claude's varying <total_tokens> line breaks the system-prompt cache across respawns (GUZ-995)
- chat: worker warnings print over the spinner line instead of through the output gate (GUZ-997)
- verify --live: permission check must not depend on the user's agent settings (GUZ-1036)
- chat: older-view changes break the system-prompt cache on respawn (GUZ-1048)
- chat: /workers table mode drops cell colours (+/-, STATE, BEHIND) (GUZ-1050)
- Server epic A: protocol contract (identity, fenced lease, journal, approval records, permission-request IDs) (GUZ-1054)
- Permission answers match the queue front, not a request id (GUZ-1060)
- workers tool: show pending permission request ids of blocked workers (GUZ-1064)
- workers: review follow-ups for permission request ids and Cursor sign-in (GUZ-1060, GUZ-1064) (GUZ-1080)
- chat: suggested reply stays in the input after a schedule's Arm it? [y/n] prompt (GUZ-1081)
- chat: worker resume warning box draws over the editor footer at startup (GUZ-1082)
- CI never runs the vendored reedline tests (GUZ-1084)
- claude-headless S4: resume a worker after chat restart (GUZ-1114)
- chat: pretty-print shell commands suggested in replies like the Bash tool call (GUZ-1115)
- workers: review follow-ups for claude-headless permission replies (GUZ-1112) (GUZ-1117)
- Warn when a store config sets chat.editor or chat.*_claude_md (GUZ-1118)
- reply tool: confirm a tmux worker picked up the message, not just "Sent" (GUZ-1120)
- chat: status bar breaks after terminal resize or Rex pane switch (GUZ-1121)
- claude-headless: interrupt outcome unknown after 30 s (GUZ-1124)
- claude-headless: resume loses the in-flight turn (GUZ-1125)
- usage.jsonl: chat turn rows never record the model (GUZ-1151)
- keep prompt text off argv (GUZ-1152)
- ralph chat: auto-hold when the suggested reply is /hold (GUZ-1157)
- Rex status: code cells don't set working (GUZ-1158)
- chat: on Rex, skip ralph's own inbox sound and notification (double alert) (GUZ-1172)
- chat prompt: suggest the pending user decision, not /hold, when one exists (GUZ-1174)
- chat: show "session resumed" as a green ✓ notice, not a yellow ⚠ warning (GUZ-1175)
- chat: /config shows wrong sources after a failed global load and for RALPH_THEME (GUZ-1176)

### Other

- feat(chat): clear the terminal status on exit
- feat(chat): report chat state to the terminal from the status watcher
- feat(config): add chat.terminal_status
- feat(core): map chat phase and status to a program status report
- feat(core): add OSC 7501 report builder with limits
- fix(workers): use as_chunks in decode_statuses for newer clippy
- fix(tests): use HandoffFiles::opencode in the restored opencode reply test
- fix(workers): warn when config load fails on opencode model path
- feat(render): colour git --stat summaries and bars
- fix(chat): strip controls from worker reports and prompts
- fix(snapshot): keep tracked but gitignored files in snapshots
- feat(render): colour lone parenthesized signed numbers like (+235) as diff stats
- fix(markdown): test skin colors without reading NO_COLOR
- fix(chat): pre-allow chat MCP servers via --allowedTools
- feat(chat): run typed /diff through the configured pager
- fix(chat): tell the main thread to answer a cursor permission itself
- fix(chat): let the main thread answer cursor permission requests
- fix(chat): restore default SIGTTOU in claude -p and cell children
- fix(chat): stop SIGTTOU suspend after spawn_worker and retry interrupted prompt reads
- fix(worker): spawn headless opencode directly with ralph's environment
- fix(worker): start opencode via non-interactive login shell and show server log on failure
- feat(chat): mail, cache and cost blocks follow the mode colours
- feat(render): always split ;-chained Bash commands onto separate lines
- feat(worker): cursor workers take replies as prompts and resume their session after a chat restart
- fix(render): wrap long Bash option groups on continuation lines
- fix(worker): match the cursor report tool call by its live ACP title
- fix(worker): an auto-allowed cursor report marks the turn reported
- fix(worker): drop reports from a closed cursor worker
- feat(worker): the periodic check covers cursor workers and nudges them with a prompt
- feat(worker): cursor workers get one report reminder and an unreported state from the ACP stream
- fix(render): colour diff-stat pairs that close an open parenthetical
- fix(chat): let a chat close its own cursor worker and auto-allow the report tool
- feat(worker): send the task prompt to the cursor agent
- fix(worker): cursor permission answers match exact option ids only
- feat(worker): wait for the person at a cursor permission request
- fix(worker): kill cursor children still starting when chat shuts down
- fix(worker): cursor child in its own process group with a stale-owner sweep
- feat(worker): cursor harness over ACP (agent acp child per worker)
- fix(chat): reject duplicate queued watch ids
- feat(chat): prefix watch ids with watch:
- feat(render): mermaid diagrams via guarded mermaid-text child
- fix: correct "unparsable" spelling flagged by typos
- plus 30 other commits
