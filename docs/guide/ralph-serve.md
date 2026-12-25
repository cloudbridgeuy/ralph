# ralph serve

Keep one chat store and its open threads running in a long-lived foreground process so workers, watches, schedules and chats survive terminals closing, with several `ralph chat --connect` clients attaching.

```bash
ralph serve
ralph serve --store /path/to/project/.ralph
ralph serve --print-socket
ralph chat --connect "$(ralph serve --print-socket)"
ralph serve --tailscale
ralph chat --connect "ralph://serve-host.tailnet.ts.net:7419/?token=<64hex>"
```

## Starting serve and finding the socket

`ralph serve [--store <DIR>]` claims the store's `CHAT` lock (only one `ralph chat` or `ralph serve` may own a store at a time), reopens every thread that is not closed, parked or merged, and listens on a private Unix socket in the foreground until `SIGINT` (Ctrl-C), `SIGTERM` or `SIGHUP`.

- `--store <DIR>` is optional and defaults to `./.ralph` in the working directory. Relative paths resolve from the working directory, and the directory is created if missing.
- Running without `--store` in your home directory is refused in every mode before creating anything; pass `--store <DIR>`.
- `RALPH_CHAT_STORE` never picks the store. `serve` refuses to start when it is set, and also refuses `--print-socket`, `--print-url` and `--rotate-token` when `--store` is omitted; with an explicit `--store`, those three ignore `RALPH_CHAT_STORE`.
- At the default log level, look for `serve     store <path>` and `serve     listening on <path>` in the timestamped startup rows on stderr.
- On signal shutdown `serve` cancels active turns and waits up to 5 s for sessions to close (longer only while a thread close is settling), then removes the socket directory and releases the `CHAT` lock.

The socket path is deterministic per canonical store path:

```text
<home>/.ralph/run/serve-<key12>/serve.sock
```

`<home>` comes from `getpwuid_r(geteuid())` (never `$HOME`), and `<key12>` is the first 12 lowercase hex characters of the SHA-256 of the canonical store path. The full path must stay within the 103-byte Unix socket limit.

Use `--print-socket` to print the exact socket path to stdout without starting `serve`, creating directories, or claiming locks:

```bash
ralph serve --store /path/to/project/.ralph --print-socket
```

## Reading the serve log

`--log events` is the default. Each stderr row identifies the time, the client or session, and what happened. Use `--log quiet` to see warnings, failures and worker permission requests. Use `--log frames` to add incoming request names such as `hello`, `send` and `replay`. Request rows omit payloads.

A local client gets one arrival row when it pairs or acts. For example, `●  client 2  joined · prompt` identifies the prompt pane. A returning pane shows `reconnected`. A local client that only says hello and leaves appears only with `--log frames`. Remote connections and refusals remain visible in the default log.

A dropped client gets one yellow warning, for example `!  client 1  cut · output calm-otter · client gone`. If a write hits the two-second deadline, the row says `took nothing for 2 seconds`. Further writes to that connection add no rows.

Look for `▶` when a turn starts and `✓` when it gets a reply. The `■` mark means the turn was cancelled, denied or otherwise ended without a reply or a failure. The thread comes first. If several prompts are connected when the turn starts, both rows also identify the sender. Durations round to the nearest second.

```text
14:19:10  ▶  main      Check the build
14:20:14  ✓  main      replied · 1m 04s
14:20:15  ☾  main      nap started
14:20:38  ☾  main      nap ended · 23s
14:20:40  ●  main      reported w1 done 1 unread
14:20:41  !  main      blocked w2 Bash
14:20:48  ●  main      settled w2
```

Only warnings (`!`, yellow) and failures (`×`, red) are bold. Times, routine client activity and naps are dim. Thread names use the title colour, the start mark uses the active colour and replies are green. The marks remain visible with `NO_COLOR`.

Reconnecting a client or requesting its current permissions does not repeat earlier activity in the serve log. Serve samples workers and naps in every open session about once a second, including when no client is attached. The first sample establishes a baseline. Later rows show workers appearing or disappearing and naps starting or ending. Nap duration is measured from the first observation, so activity entirely between samples can be missed.

A typed turn shows a clipped prompt preview when stderr is a terminal, including with `NO_COLOR` set. Redirect stderr to record only the prompt's character count:

```bash
ralph serve --store /path/to/project/.ralph --log events 2>serve.log
```

## Attaching with `ralph chat --connect`

Attach locally from any terminal (several clients can attach to one `serve` at once):

```bash
ralph chat --connect "$(ralph serve --store /path/to/project/.ralph --print-socket)"
```

Each client tracks its own attached thread (starting on `main`), renders with its own global `config.toml` (theme, `edit_mode`, `editor`, `[chat] wrap_width`, `[chat] prompt_prefixes`, alert settings), and receives live inbox, worker-block and alert pushes. Press `Ctrl-D` to detach without stopping `serve`. `Ctrl-C` clears the draft at the prompt, cancels your own running turn, or stops watching someone else's turn without cancelling it.

Server-side startup flags (`--store`, `--thread`, `--name`, `--new`, `--model`, `--recent-history-tokens`, `--skill`, `--permission-mode`, `--worktree-dir`) are rejected with `--connect`. Client-side flags (`--wrap-width`, `--no-inbox-sound`, `--no-inbox-notification`, `--skip-summary`) apply as usual.

### Attaching across hosts over Tailscale

Start `serve` with `--tailscale` on the serve host. It keeps the Unix socket and also listens on the machine's Tailscale IPv4 address, port 7419:

```bash
ralph serve --store /path/to/project/.ralph --tailscale
ralph serve --store /path/to/project/.ralph --tailscale --print-url
```

At the default log level, `serve` prints each URL with the token masked, for example `serve     also on ralph://100.101.102.103:7419/?token=…`, plus the MagicDNS name when Tailscale has one. `--print-url` prints the full URLs and exits. Copy one to the client host and connect:

```bash
ralph chat --connect "ralph://serve-host.tailnet.ts.net:7419/?token=<64hex>"
```

- `--listen <ADDR:PORT>` picks the address and port instead. Only tailnet (100.64.0.0/10) and loopback addresses are accepted; `0.0.0.0`, `[::]` and LAN addresses are refused.
- The token is 32 random bytes in `~/.ralph/run/serve-<key12>.token` (mode `0600`). It stays the same across restarts, so the URL keeps working. `--rotate-token` writes a new one and exits; clients already connected stay connected, and new connections need the new URL.
- A wrong or missing token gets `ralph serve: token refused` and the client exits. The stderr log shows the peer address on admission and the peer address and reason on refusal.
- Bytes travel as plain TCP inside the Tailscale WireGuard tunnel; there is no TLS.
- Everything in the SSH section below (reconnects, replay, heartbeats) works the same over the URL.

### Attaching across hosts over SSH

Use this when Tailscale is not available.


Protocol v22 adds `/tour worker <id>`: serve picks the writer from its own config, pays for it once and sends the checked tour, and your machine plays it in Rex and Neovim. Ctrl-C or a lost connection stops the writer; a charge may apply, and the tour is never sent again. Protocol v21 lets the prompt pane switch thread during a turn. Protocol v20 names the target of a `send`. Protocol v19 adds creation flags on thread switch. Protocol v18 carries typed spawn targets in worker previews. It supports cross-host `--connect` parity (turns, threads, `/send-it` including `/send-it edit`, `/stage`, `/workers`, `/watch`, `/schedule`, memory lookups, `/config`, `/mute`, `/help`, `/view`, `/rerender`, `/diff`, `/tour`, inline reply images, Ctrl-V clipboard image uploads, Ctrl-G drafts, history and Tab completion), plus automatic boot/restart identity (`ServeId`), 5 s heartbeats with 15 s dead-tunnel detection, bounded missed-push replay across reconnects, and a running turn or `/hold` that continues after a short disconnect.

Forward the remote Unix socket with SSH keepalives enabled, then connect locally:

```bash
SOCK="$(ssh you@serve-host ralph serve --store /path/to/project/.ralph --print-socket)"
rm -f /tmp/ralph-remote.sock
ssh -N -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -o ExitOnForwardFailure=yes \
  -L /tmp/ralph-remote.sock:"$SOCK" you@serve-host &
ralph chat --connect /tmp/ralph-remote.sock
```

For multi-user client machines, place the forwarded local socket inside a `0700` directory (such as `~/.ralph/run/remote.sock`) rather than `/tmp`.

## Split panes

Split one chat into two terminal panes: a prompt pane where you type, and an output pane that shows what the chat does. Both are `ralph chat --connect` clients of the same `serve`.

```bash
ralph chat --connect <SOCK> --prompt [--pair <ID>]
ralph chat --connect <SOCK> --output [--follow <ID>]
```

| Flag | Needs | Does |
|------|-------|------|
| `--prompt` | `--connect` | Opens a prompt pane |
| `--pair <ID>` | `--prompt` | Sets the pair ID the prompt pane claims |
| `--output` | `--connect`, not `--prompt` | Opens an output pane |
| `--follow <ID>` | `--output` | Sets the pair ID of the prompt pane to follow |

### What each pane shows

The **prompt pane** shows only the status line and the prompt. It never prints the transcript, the turn output or the replies. On a terminal the status line is the local chat bar; it does not show the pair ID; type `/info` to print the pair ID, the command that opens an output pane on it, whether an output pane is attached and the thread. A toast says `no output pane` when the prompt pane starts with none, and `output pane left` when the last one leaves. Without a terminal the status line starts with `pair <ID>`, and adds `no output pane` while no output pane follows it. While a turn runs, the prompt stays open and the status line shows `turn running`; a line you send then goes after the turn. Pickers and the results of commands that change state stay in the prompt pane. While a confirmed thread merge runs, the prompt pane shows the thread being merged and a WORK timer, followed by the result.

On a terminal the prompt pane is a full-screen pane in the alternate screen: the status line at the top and bottom, a draft box, and one-line toasts for notices and command results. Without a terminal it is the plain inline prompt.

| Key | Action |
| --- | --- |
| Enter | Send |
| Alt-Enter | Add a newline |
| Ctrl-G | Edit the draft in `$EDITOR` |
| Up on the first row, Down on the last | Recall sent drafts |
| Ctrl-V | Paste a clipboard image as `[Image #N: path]`; a failure shows a toast and keeps the draft |

While a turn runs, reading commands (`/workers`, `/diff` and similar) run at once. Other commands and messages wait for the end of the turn, and go to the thread you typed them in. Tab completion and Vi mode are not in the pane yet.

The **output pane** shows the messages sent from the prompt pane, the replies, the tool calls, the turn results, and the inbox, alert and worker-block notices. It also shows the results of reading commands that the prompt pane runs (`/workers`, `/stage`, `/help`, `/diff`, `/view`, `/config`, `/thread ls`, `/send-it status` and similar). The output pane never reads chat input: Ctrl-C or Ctrl-D only detaches it, and the turn goes on.

A **question** (a permission ask, `/send-it go`, the y/n merge or drop question) shows in full in the output pane. The prompt pane shows a one-line hint, such as `answer pending: y/n (? shows the question)`, and takes your answer. Type `?` to print the full question in the prompt pane. The output pane then shows `answered: <key>`.

With no output pane following, the prompt pane shows all of it, as a plain `--connect` client does.

### Pairing

A pair ID joins one prompt pane to its output panes. It is 1 to 32 lowercase letters, digits and dashes, with no dash at either end. Without `--pair`, ralph makes one from two words, such as `calm-otter`; read it from the status line.

- One pair ID takes one prompt pane. A second prompt pane on an ID in use is refused.
- Several output panes can follow one ID. Each gets the same output.
- Without `--follow`, `--output` follows the only connected prompt pane. With none or several, it stops with an error that lists the IDs.
- When the prompt pane goes to another thread, the output pane goes with it and prints a rule that names where it is now and where it came from, for example `―― auth ← main ――― <ID> ――`.

Use `--pair` in scripts and recipes, so that the output pane knows the ID before the prompt pane starts.

### Lifecycle

- **Start in either order.** An output pane that starts first prints ``waiting for prompt `<ID>` `` and attaches when a prompt pane claims the ID. It then prints a rule such as `―― main ――― following <ID> ――`.
- **Prompt pane leaves.** When the prompt pane closes or crashes, the output pane stays and prints ``prompt `<ID>` left``. It attaches again when a prompt pane with the same `--pair <ID>` returns.
- **Network drop.** A prompt pane that reconnects gets its own pair ID back. An output pane that reconnects goes on from where it stopped. An output pane that opens or reconnects while a question waits shows that question once.
- **Detach.** Ctrl-D in the prompt pane detaches it, as for any `--connect` client. Ctrl-C or Ctrl-D in the output pane detaches it; the turn goes on.
- **Serve stops.** The output pane prints `ralph serve is shutting down` and exits.

### Rex recipe

Run this in a Rex block. It opens the output pane above the current block and keeps the focus here, then makes this block the prompt pane:

```bash
SOCK="$(ralph serve --store /path/to/project/.ralph --print-socket)"
rex split --split=above --ratio 70 --focus=false --label "ralph output" --interactive \
  -- ralph chat --connect "$SOCK" --output --follow calm-otter
ralph chat --connect "$SOCK" --prompt --pair calm-otter
```

`--interactive` makes the new block read your shell rc, such as `~/.zshrc`, so that `ralph` is on its `PATH`.

### tmux recipe

Run this in a tmux pane. It opens the output pane above the current pane and keeps the focus here, then makes this pane the prompt pane:

```bash
SOCK="$(ralph serve --store /path/to/project/.ralph --print-socket)"
tmux split-window -v -b -d -l 70% "ralph chat --connect '$SOCK' --output --follow calm-otter"
ralph chat --connect "$SOCK" --prompt --pair calm-otter
```

### Split pane limits

- A result screen that the prompt pane sends while the output pane reconnects is lost. It shows in no pane.
- If the prompt pane reconnects while a question waits, serve drops the question. The output panes do not show it again; type `?` in the prompt pane to see it.
- `/diff` in the output pane is plain text, with no pager.

Flag summary: [CLI Reference: split pane flags](../cli-reference.md#split-pane-flags).

## Running at login

Because `ralph serve` stays in the foreground and exits cleanly on `SIGTERM`, `launchd` and `systemd` supervise it directly. Set `WorkingDirectory` to your repository root so relative `--store` paths, git worktrees, `/diff`, `/view` and startup recap unpushed-commit counts resolve against the right repo.

### macOS (`launchd` LaunchAgent)

Save `~/Library/LaunchAgents/com.ralph.serve.project.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
  "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.ralph.serve.project</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/you/.local/bin/ralph</string>
    <string>serve</string>
    <string>--store</string>
    <string>/Users/you/Projects/project/.ralph</string>
  </array>
  <key>WorkingDirectory</key>
  <string>/Users/you/Projects/project</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>/Users/you/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>StandardOutPath</key>
  <string>/Users/you/Library/Logs/ralph-serve-project.out.log</string>
  <key>StandardErrorPath</key>
  <string>/Users/you/Library/Logs/ralph-serve-project.err.log</string>
</dict>
</plist>
```

Load, check and unload:

```bash
launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/com.ralph.serve.project.plist
launchctl print "gui/$(id -u)/com.ralph.serve.project"
launchctl bootout "gui/$(id -u)/com.ralph.serve.project"
```

### Linux (`systemd` user unit)

Save `~/.config/systemd/user/ralph-serve-project.service`:

```ini
[Unit]
Description=ralph serve for project
After=network-online.target

[Service]
Type=simple
WorkingDirectory=%h/projects/project
Environment=PATH=%h/.local/bin:/usr/local/bin:/usr/bin:/bin
EnvironmentFile=-%h/.config/ralph/serve.env
ExecStart=%h/.local/bin/ralph serve --store %h/projects/project/.ralph
Restart=on-failure
RestartSec=5
TimeoutStopSec=15

[Install]
WantedBy=default.target
```

Enable, start and inspect logs:

```bash
systemctl --user daemon-reload
systemctl --user enable --now ralph-serve-project.service
journalctl --user -u ralph-serve-project.service -f
```

To keep `serve` running after you log out (or after reboot before first login), enable lingering once: `loginctl enable-linger "$USER"`.

## Environment and `PATH`

Login managers launch with a minimal `PATH` and do not source `.zshrc` or `.bashrc`:

- Include directories for `ralph`, `git`, and every harness binary you use (`claude`, and for workers: `agy`, `agent` for Cursor, `codex`, `opencode`) — for example `~/.local/bin`, `/opt/homebrew/bin`, and any Node/version-manager shim bin directory.
- Provide API keys (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, etc.) or OAuth credentials expected by your harnesses. On Linux, store secrets in a `0600` file referenced by `EnvironmentFile=`. On macOS, a `gui/$(id -u)` LaunchAgent can read your unlocked login keychain, whereas an SSH-only session with a locked keychain cannot.
- Set `RALPH_CONFIG_DIR` only if you use a non-default config directory.
- Never set `RALPH_CHAT_STORE` in the service environment; `ralph serve` refuses to start when it is set (and refuses `--print-socket`, `--print-url` and `--rotate-token` when `--store` is omitted).

## Running alongside `ralph web`

- **Standalone `ralph web --store <DIR>`** takes no lock and writes nothing, so it runs safely alongside `ralph serve --store <DIR>` on the same store (including with `--tailscale` or over an SSH port forward for remote browsers).
- **In-chat `/web` over `--connect`** runs inside the client process and only works on the host where the store directory lives: bearer tokens never enter socket frames. From a remote host where the store path is absent, `/web` prints a refusal explaining that `/web` must run on the host running `ralph serve`.

## Security

- The runtime directory (`~/.ralph/run/serve-<key12>`) is mode `0700` under a verified `0700` non-symlink `~/.ralph/run` owned by your UID; `serve.sock` is mode `0600`.
- `serve` checks the connecting peer's effective UID on every `accept()` (`getpeereid` / `LOCAL_PEERCRED` on macOS and BSDs, `SO_PEERCRED` on Linux) and drops non-matching UIDs before reading any frame.
- Any process running as your UID can connect, send turns, approve `/send-it go` after viewing the plan, or answer `@chat` permission asks.
- With `--tailscale` or `--listen`, anyone with the URL can do the same. A turn runs tools as you, so the URL is equal to a login shell on the serve host: treat it like an SSH private key, and run `--rotate-token` if it leaks. Approvals made over the URL are signed with the UID of `serve`.
- The token is in the client's process arguments, so other users on the client host can read it with `ps`. Use a single-user client host.
- `/web` bearer tokens never traverse the serve socket.

## Current limits

- **Protocol version parity**: client and server must speak the same protocol version (v22). A mismatch fails fast on `hello` with a version mismatch error; restart `ralph serve` after `ralph upgrade`.
- **Dead-tunnel detection and push replay**: `ralph serve` emits a `heartbeat` every 5 s and enforces a ~15 s liveness deadline across idle prompts, active turns, `/watch`, `/hold`, and server `WireAsk` prompts (including long `$EDITOR` sessions via background `ping`/`pong` keepalives), so silently dropped tunnels redial or reclaim busy slots automatically. On same-boot reconnects, clients replay missed `inbox`, `alert`, and worker `blocked` pushes from a bounded 256-frame / 2 MiB log (`earlier push events were not kept; current blocks synced` if older events were evicted); on a `serve` restart (`ServeId` change), clients reset their replay cursor and sync standing blocks.
- **`/web` is same-host-only**: remote clients must use standalone `ralph web --store <DIR>` on the serve host.
- **Shell cells run on the client host**: `!cmd`, `!!cmd` and ```` ```!sh ```` fences execute locally on the `--connect` client host rather than the `serve` host.
- **`/nudge` is not served over `--connect`**: prints `<line> is not served over --connect`.
- **A lost connection during a turn**: the turn runs on. The client reconnects, prints only the output it does not have, and gets the suggested reply, the auto-hold and the schedule question as if the connection had never dropped. Ctrl-C still cancels the turn.
- **A lost connection during `/hold`**: `serve` keeps the hold for 30 s and the session stays busy for that time. A client that returns within 30 s continues the hold. After 30 s the hold ends, no turn runs and the reports stay unread; the client then prints `hold ended while disconnected; reports are kept` and does not start a new hold. If the report turn ran and another turn came after it, the client prints `reply lost, not sent again`. If the report arrives in those 30 s, it stays unread until the client is back.
- **A closed terminal during `/hold`**: the hold ends at once and the session is free. A report turn that has already started runs to its end. After a hard kill or a power loss, the 30 s above apply.

## See also

- [CLI Reference: `ralph serve`](../cli-reference.md#ralph-serve)
- [ralph web](ralph-web.md)
- [Threads](threads.md)
- [Workers](workers.md)
- [Slash commands](../slash-commands.md)
- [Configuration](../configuration.md)
