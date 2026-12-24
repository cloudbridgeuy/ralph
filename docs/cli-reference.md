# CLI Reference

Complete reference for all ralph commands and options.

## Global Options

```
ralph [COMMAND]
```

The command is optional: bare `ralph` runs `ralph chat`.

| Option | Description |
|--------|-------------|
| `-V`, `--version` | Print version information |
| `-h`, `--help` | Print help (`-h` shows a summary) |

`ralph --help` prints:

<!-- capture: ralph-help -->
```text
Chat with Claude from the terminal: persistent memory, background workers, rich rendering.

Bare `ralph` runs `ralph chat`: one long-running chat whose memory is a compressed tree of summaries, kept small by a background nap pass. From chat, Claude can start workers (claude, cursor, codex, agy or opencode) in Git worktrees or shared folders and watch long-running commands. Their reports land in the chat inbox.

`ralph serve` keeps a chat store open on a Unix socket for `ralph chat --connect`, `ralph thread` manages side chats, `ralph wire` records harness traffic, `ralph worker verify` checks a worker agent, and `ralph upgrade` installs the latest release.

Usage: ralph [COMMAND]

Commands:
  themes    List available syntax highlighting themes
  open      Open a live worker checkout in your editor.
  licenses  Print the licence notices of the bundled syntax grammars
  chat      Chat with a persistent, compressed memory
  wire      Record the wire traffic of an LLM harness through a local proxy.
  web       Serve the local web API on 127.0.0.1 behind a per-run token.
  thread    Manage chat threads: ls, watch, drop, merge, park, revive, pull.
  inbox     Deliver a report from an outside program to a chat inbox.
  config    Inspect ralph's config file.
  mute      Mute chat alerts from outside a chat.
  worker    Check a worker agent against ralph's local spec.
  upgrade   Install the latest ralph release from GitHub.
  usage     Report what ralph spent: daily, by kind, store, harness, model, ticket, run, thread or send-it run, and cache hits.
  view      Show a markdown file with chat rendering, in a pager.
  serve     Keep one chat store open for `ralph chat --connect`, on a Unix socket or a tailnet URL.
  help      Print this message or the help of the given subcommand(s)

Options:
  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```
<!-- /capture -->

## Commands

| Command | Description |
|---------|-------------|
| `themes` | List available syntax highlighting themes |
| `open` | Open a live worker checkout in your editor ([details](#ralph-open)) |
| `licenses` | Print the licence notices of the bundled syntax grammars ([details](#ralph-licenses)) |
| `view` | Show a markdown file with chat rendering, in a pager ([details](#ralph-view)) |
| `chat` | Chat with a persistent, compressed memory; default when no command is given |
| `thread` | List, log, pull, merge, park, revive or drop chat threads ([threads guide](guide/threads.md)) |
| `wire` | Record harness-to-provider traffic through a local proxy ([details](guide/ralph-wire.md)) |
| `serve` | Keep one chat store open for `ralph chat --connect`, on a Unix socket or a tailnet URL ([details](guide/ralph-serve.md)) |
| `web` | Serve a local HTTP API on 127.0.0.1 behind a per-run token ([details](guide/ralph-web.md)) |
| `inbox` | Post a report from an outside program to a chat inbox |
| `mute` | Mute or unmute inbox alerts from outside a chat ([details](#ralph-mute)) |
| `config` | `check` finds errors and unknown keys in `config.toml`; `show` prints the merged config with the source of each value ([details](#ralph-config)) |
| `worker` | Verify an installed worker agent against ralph's local spec ([details](guide/headless-workers.md#verify-an-agent-version)) |
| `usage` | Cost reports from the usage ledger, as text or a PNG chart ([details](#ralph-usage)) |
| `upgrade` | Install the latest GitHub release over the running binary ([upgrade](introduction.md#upgrade)) |

`ralph chat --name <NAME>` sets the chat session name shown in the status bar and the terminal title. It overrides `[chat] name`; without both, the name is the git root or cwd folder name. The name is only a label: chats that share a store still share memory and workers, so use `--store` to separate them.

`ralph chat --thread <NAME>` creates or opens a thread: a side chat forked from the main chat, stored under `<store>/threads/<id>` (`t1`, `t2`, …; legacy folders keep their slug as both id and name). Names are free-form (1 to 80 characters, spaces and unicode allowed, `main` reserved) and reusable once a thread is merged or dropped; `--new` (needs `--thread`) creates a new thread even when an open thread already has that name. Commands take either an id or a name; an exact id wins, and an ambiguous name is refused with the matching ids listed. `--model <MODEL>` (`sonnet`, `opus`, `haiku`, `claude-*` or `gemini-*`) picks the model the chat runs on (and stores it on the thread when `--thread` is set). `ralph thread ls` lists active threads (open, parked, and closed awaiting a merge answer; merged threads omitted) as a table with their id (`*` on the current thread inside chat), name, live state (`busy`, `attached`, `open`, `parked`), fork point, last message age (`LAST`), message count, running workers and unread reports, and `--merged` lists the merged threads instead (`/thread ls [--merged]` does the same inside a chat), `ralph thread watch [--store <DIR> | --connect <SOCK|URL>]` opens a read-only full-screen threads pane against `ralph serve` showing live thread modes, folded/expanded workers (`Space` / arrow keys) and items waiting on you (opening in `serve down` and auto-redialing if `serve` is not running yet), `ralph thread log` draws main and its threads as a unicode graph with fork points, merge landings and each thread's state, with no model call ([guide](guide/threads.md#thread-log)), `ralph thread drop <NAME>` (`/thread drop <NAME>` in main's chat, after a y/n) deletes one, and `ralph thread merge <NAME>` (`/thread merge <NAME>` in main's chat, after a y/n) squashes one into a digest in main's log (one row the model sees on its next turn; no inbox report, no alert) and makes it read-only (`--view` posts its 100-line labelled memory view instead, with no model call; `/thread merge <NAME> --view` does it in main's chat; `--rebase` still works as an alias), and `ralph thread park <NAME>` (`/thread park <NAME>` in main's chat) / `revive <NAME>` (`/thread revive <NAME>`) stop and allow opening it, and `ralph thread pull <NAME>` (`/thread pull <NAME>` in main's chat) moves its fork point to main's end. Drop refuses while the thread lists any worker, exited ones included. Merge and park refuse while the thread has running workers, and merge also refuses its saved watches and schedules. `/thread open <NAME> [--new]` opens the thread in a new Rex block (from a thread's chat it forks a sibling from main), or prints the command to run outside Rex; quote names with spaces in `/thread` commands ([threads guide](guide/threads.md)).

`ralph chat history <read|zoom|recall|search> <WORDS>... [--cursor <C>] [--in <THREAD>]` prints the chat memory as the model's tools see it, with no model and no turn; tagged leaf entries show a mark such as `[rule]` after the role; it works while a chat runs on the store ([slash commands: memory](slash-commands.md#memory)). `ralph chat history stats [--gap <SECS>] [--few-hits <N>]` reports how the model used these tools, with no model and no cost. `ralph chat history decay [--max-anchors <N>]` tests whether compression makes old decisions harder to find.

`ralph chat --skip-summary` skips the startup recap of the previous session for one run; `[chat] resume_summary = false` turns it off for good.

`ralph chat --connect <SOCK|URL>` attaches to a running `ralph serve` on the Unix socket `<SOCK>` (locally or over SSH socket forwarding), or on a `ralph://HOST:PORT/?token=<64hex>` URL from `ralph serve --print-url`. Treat the URL like an SSH private key. Several clients may attach to one `serve`; `Ctrl-D` detaches without stopping `serve`. Conflicts with local store, thread, model and harness flags ([ralph serve guide](guide/ralph-serve.md)).

`ralph chat --connect <SOCK> --prompt` opens a prompt pane: it shows only the status line and the prompt, and never prints the transcript. On a terminal the status line does not show the pair ID; `/info` prints it with the output pane command, whether an output pane is attached and the thread; a toast says when the pane starts with no output pane and when the last one leaves. Without a terminal the status line starts with the pair ID, and says `no output pane` while no output pane follows that ID. `--pair <ID>` sets the ID (lowercase letters, digits and dashes); without it, ralph makes one from two words, such as `calm-otter`. A second prompt pane on an ID in use is refused, but a prompt pane that reconnects after a network drop gets its own ID back. While a turn runs, the status line shows `turn running` in the work state, keeps the bar facts current, and the prompt stays open: a line you send then waits and goes after the turn. While an output pane follows, the results of reading commands (`/workers`, `/stage`, `/help`, `/diff`, `/view`, `/config`, `/thread ls`, `/send-it status` and similar) show in the output pane. A question (a permission ask, `/send-it go`, the y/n merge or drop question) shows in full in the output pane, and the prompt pane shows a one-line hint such as `answer pending: y/n (? shows the question)` and takes your answer; type `?` to print the full question in the prompt pane. The output pane then shows `answered: <key>`. An output pane that opens or reconnects while a question waits shows that question once. Pickers, Tab completion, the draft editor and the results of commands that change state stay in the prompt pane. With no output pane following, all of it shows in the prompt pane.

`ralph chat --connect <SOCK> --output --follow <ID>` opens an output pane: it shows the messages sent from the prompt pane with pair ID `<ID>`, the replies, the tool calls and the turn results, and the inbox, alert and worker-block notices. When the prompt pane goes to another thread, the output pane goes there too and prints a rule that names the new place and the one it came from, for example `―― auth ← main ――― <ID> ――`. Several output panes can follow one ID. An output pane never reads chat input: Ctrl-C or Ctrl-D only detaches it, and the turn goes on. If no prompt pane has the ID yet, the output pane prints ``waiting for prompt `<ID>` `` and attaches when one claims it. When the prompt pane closes or crashes, the output pane stays, prints ``prompt `<ID>` left``, and attaches again when a prompt pane with the same `--pair <ID>` returns. When serve shuts down, it prints `ralph serve is shutting down` and exits. After a short network drop it reconnects and goes on from where it stopped. Without `--follow`, `--output` follows the only connected prompt pane; with none or several, it stops with an error that lists the IDs.

### Split pane flags

| Flag | Needs | Does |
|------|-------|------|
| `--prompt` | `--connect` | Prompt pane: status line and prompt only |
| `--pair <ID>` | `--prompt` | Pair ID to claim (1 to 32 lowercase letters, digits and dashes; default two generated words) |
| `--output` | `--connect`, not `--prompt` | Output pane: shows what the prompt pane does, never reads chat input |
| `--follow <ID>` | `--output` | Pair ID of the prompt pane to follow (default: the only connected prompt pane) |

Recipes for Rex and tmux: [ralph serve guide: split panes](guide/ralph-serve.md#split-panes).

---

## ralph open

`ralph open <ID> [--store <DIR>] [--thread <NAME>]` opens a live worker's recorded checkout. The store defaults to `./.ralph`, and the worker must be live in the selected store and thread. Without `--thread`, the command uses the main chat. Set `[chat] open_editor` in global or store config to a single executable such as `"nvim"` or an argument list such as `["code", "--wait"]`. Strings are not split into commands. Ralph appends literal `.`. It falls back to `[chat] editor`, then `$VISUAL`, then `$EDITOR`. Invalid or blank values warn and fall back. `ralph config check` reports invalid values. In Rex it opens a new tab. Elsewhere it waits for the editor to exit.

For opt-in completion in interactive Zsh, source the following after `compinit`:

```zsh
_ralph_open_completion() {
  local state output store
  local -i args_result
  local -A opt_args
  local -a values scope
  if (( CURRENT == 2 )); then
    values=("${(@f)$(ralph --help | awk '/^Commands:/{p=1;next} /^Options:/{p=0} p && /^  [[:alnum:]-]+ /{print $1}')}")
    compadd -a values
    return
  fi
  if [[ ${words[2]} != open ]]; then
    _default
    return
  fi
  words=("${words[@]:1}")
  (( CURRENT-- ))
  _arguments -0 -s \
    '--store=[chat store]:directory:_files -/' \
    '--thread=[open thread]:thread:->threads' \
    '1:live worker:->workers'
  args_result=$?
  case $state in
    threads|workers) ;;
    *) return $args_result ;;
  esac
  if [[ -n ${opt_args[--store]} ]]; then
    store=${opt_args[--store]}
    if [[ $store == '~/'* ]]; then
      store="$HOME/${(Q)store[3,-1]}"
    else
      store=${(Q)store}
    fi
    scope+=(--store "$store")
  fi
  if [[ $state == workers && -n ${opt_args[--thread]} ]]; then
    scope+=(--thread "${(Q)opt_args[--thread]}")
  fi
  output=$(ralph __complete-open "$state" "${scope[@]}" 2>/dev/null) || return 1
  [[ -n $output ]] || return 1
  values=("${(@f)output}")
  compadd -a values
}
compdef _ralph_open_completion ralph
```

## ralph themes

List available syntax highlighting themes.

### Usage

```
ralph themes
```

### Description

Displays all built-in themes that can be used with the `--theme` flag. Custom `.tmTheme` files can also be loaded by specifying a file path instead of a theme name.

### Built-in Themes

- `base16-eighties.dark`
- `base16-mocha.dark`
- `base16-ocean.dark` (default)
- `base16-ocean.light`
- `InspiredGitHub`
- `Monokai Extended`
- `Solarized (dark)`
- `Solarized (light)`

---

## ralph licenses

Print the licence notices of the bundled syntax grammars and fonts.

### Usage

```
ralph licenses
```

### Description

ralph bundles syntax grammars curated by the [bat](https://github.com/sharkdp/bat) project through the [two-face](https://github.com/CosmicHorrorDev/two-face) crate. Many of their licences (MIT, BSD, Apache-2.0) require the notice to ship with the binary. The command prints a short header, then one block per grammar: its licence path (for example `syntaxes/02_Extra/TypeScript/LICENSE`), a blank line and the licence text. The text comes from two-face at run time, so it always matches the grammars in the binary. After the grammars, the command prints the notice and the SIL Open Font License of the bundled Geist Mono font. Output is plain text with no colour and no pager.

---

## ralph view

Show a markdown file with the rendering of the chat `/view` command: highlighted code, tables (one `• Header: value` block per row when the columns cannot stay readable at the width), links and, in a terminal that draws them, images and mermaid pictures.

### Usage

```
ralph view [--store <DIR>] <FILE>
```

### Description

`<FILE>` is a `.md` or `.markdown` file of at most 2 MiB; a leading `~/` is the home folder. ralph removes control characters from the file text before it renders it. `--store <DIR>` adds that chat store's `config.toml` over the global file. The command reads `[chat] wrap_width`, `[chat] view`, `[chat] view_pager` and the theme settings. It starts no model and writes nothing to a store.

In a terminal the rendered text goes to the standard input of `[chat] view_pager`, default `less -r` (or `none` when `[chat] view` is `"rex-pane"` or `"rex-float"`). `-r` keeps images; `less -R` shows their data as text. The value is split on spaces and takes no quotes. `view_pager = "none"` prints the text and waits for `q` or Ctrl-C. `PAGER` is not read.

| Case | Result |
|------|--------|
| Output is not a terminal | Prints and exits |
| The pager cannot start | Prints, says why, and waits for `q` |
| The pager exits with an error | Says why, waits for `q`, exits with code 1 |
| The file or the config cannot be used | Says why, waits for `q` in a terminal, exits with code 1 |

---

## Environment Variables

Environment variables can be used instead of CLI flags. CLI flags take precedence over environment variables.

| Variable | Equivalent Flag | Description |
|----------|-----------------|-------------|
| `RALPH_CONFIG_DIR` | N/A | Override config directory location |
| `RALPH_THEME` | `--theme` | Set syntax highlighting theme |
| `RALPH_NO_BACKGROUND` | `--no-background` | Disable theme backgrounds (set to `1`) |
| `RALPH_CHAT_PERMISSION_MODE` | `chat --permission-mode` | Permission mode for chat turns |
| `RALPH_WORKTREE_DIR` | `chat --worktree-dir` | Directory for worker worktrees |
| `RALPH_CHAT_SKILLS` | `chat --skill` | `:`-separated skill directories for chat |
| `RALPH_WRAP_WIDTH` | `chat --wrap-width` | Column cap for chat replies and the prompt area (also `[chat] wrap_width`); `0` = terminal width |

### Examples

```bash
# Set theme via environment variable
export RALPH_THEME="Solarized (dark)"
ralph chat

# Use custom config directory
export RALPH_CONFIG_DIR=/custom/config
ralph chat

# One-off theme override
RALPH_THEME="Monokai Extended" ralph view README.md
```

---

## ralph wire

Run a local recording proxy, or inspect recorded sessions with `ls`, `show`, `diff`, and `sessions`. Details: [ralph wire](guide/ralph-wire.md).

```bash
ralph wire [--provider anthropic|openai] [--port N] [--upstream URL] [--dir PATH] [--responses]
```

| Flag | Default | Description |
|------|---------|-------------|
| `--provider` | `anthropic` | Provider to proxy: `anthropic` or `openai` |
| `--port` | `0` | Port on 127.0.0.1; `0` picks a free port |
| `--upstream` | provider default | Upstream base URL |
| `--dir` | `<tmp>/ralph-wire` | Directory holding session folders |
| `--responses` | off | Also store decoded SSE events per call |

```bash
ralph wire ls [--session ID] [--dir PATH] [--all] [--json]
ralph wire show N [--session ID] [--dir PATH] [--json]
ralph wire diff A [B] [--session ID] [--dir PATH] [--json]
ralph wire sessions [--dir PATH] [--json]
```

| Flag | Applies to | Description |
|------|------------|-------------|
| `--session` | `ls`, `show`, `diff` | Session id (default: the latest) |
| `--dir` | `ls`, `show`, `diff`, `sessions` | Directory holding session folders (default `<tmp>/ralph-wire`) |
| `--all` | `ls` | Also show non-inference calls |
| `N` | `show` | Call number (`seq`) from `ls` |
| `A`, `B` | `diff` | Call numbers (`seq`); with only `A`, diff `A` against the earlier call sharing its longest prompt prefix |
| `--json` | `ls`, `show`, `diff`, `sessions` | Print JSON instead of a table |

---

## ralph serve

Keep one chat store and its open threads alive in a long-lived foreground process for `ralph chat --connect`, on a private Unix socket and, with `--tailscale` or `--listen`, on a `ralph://` URL behind a bearer token. Runs in the foreground until Ctrl-C, SIGTERM or SIGHUP. Details: [ralph serve](guide/ralph-serve.md).

```bash
ralph serve [--store <DIR>] [--log quiet|events|frames] [--print-socket]
ralph serve [--store <DIR>] [--tailscale | --listen <ADDR:PORT>] [--print-url | --rotate-token]
```

| Flag | Description |
|------|-------------|
| `--store <DIR>` | Chat store directory to serve (default: `./.ralph` in cwd; relative to cwd; created if missing). Refused in the home directory without `--store`, and refused when `RALPH_CHAT_STORE` is set (except `--print-socket`, `--print-url` and `--rotate-token` with an explicit `--store`) |
| `--log <LEVEL>` | Stderr detail. `events` (default) shows session, client, turn, worker and nap activity. `quiet` shows warnings, failures and blocked permissions. `frames` adds the name of each incoming request. |
| `--print-socket` | Print `<home>/.ralph/run/serve-<key12>/serve.sock` to stdout and exit without starting `serve`, creating directories, or claiming locks |
| `--tailscale` | Also listen on this machine's Tailscale address, port 7419, behind a token. Conflicts with `--listen` |
| `--listen <ADDR:PORT>` | Also listen on this tailnet (100.64.0.0/10) or loopback address behind a token. Other addresses are refused |
| `--print-url` | Print the `ralph://HOST:PORT/?token=<64hex>` URLs and exit. Needs `--tailscale` or `--listen` |
| `--rotate-token` | Write a new token and exit. Clients already admitted stay connected |

---

## ralph web

In chat, `/web` prints a login link for a client-owned root store view. Use `/web --tailscale`, `/web --lan`, `/web --lan <IP>` or `/web stop` for network access and control. See the [chat web guide](guide/ralph-web.md#open-a-view-from-chat).

Serve a local HTTP API on 127.0.0.1, and on the Tailscale IP with `--tailscale`. It runs in the foreground until Ctrl-C. Details: [ralph web](guide/ralph-web.md).

```bash
ralph web [--store DIR] [--port N] [--tailscale]
```

| Flag | Default | Description |
|------|---------|-------------|
| `--store` | `RALPH_CHAT_STORE`, then `./.ralph` | Store directory; it must exist |
| `--port` | `[web] port`, then `0` | Port on 127.0.0.1; `0` picks a free port. It overrides `[web] port` |
| `--tailscale` | off | Also bind the Tailscale IPv4 address on the same port. Exits with 1 if Tailscale is missing, stopped or has no IPv4. Prints one URL for each name. |

If the port is in use, the command exits with 1 and names the port and its source.

The command prints `ralph web listening on http://127.0.0.1:<port>/?token=<token>`. Open the URL in a browser. Every request needs the token. The command serves the embedded shell and its assets, `GET /api/health` and `GET /tokens.css`. See [ralph web](guide/ralph-web.md) for the routes, the token and the cookie.

---

## ralph mute

```bash
ralph mute [on | off | status | <DURATION> | until HH:MM] [--sound] [--store DIR]
```

Writes or removes the root store's `mute.json`, the same file `/mute` and `/unmute` use. The main chat, its threads and `ralph chat --connect` chats on that store share it, and a running chat picks up a change on its next poll. No word or `on` mutes with no end; a duration such as `30m` or `2h`, or `until HH:MM` (local time), sets an end; `off` ends the mute; `status` prints it. `--sound` mutes the sound only and keeps notifications; it does not go with `off` or `status`. A mute never turns on an alert that a `[chat] inbox_alert_*` key turned off; the reply names such an alert as `off (config)`. The store is `--store`, else `RALPH_CHAT_STORE`, else `./.ralph`; a thread store uses its root store's file and config.

---

## ralph config

```bash
ralph config check [--path FILE] [--store DIR]
ralph config show [--store DIR]
```

Parses the config file and reports every problem on stderr. Without `--path` it checks the default `config.toml` (honours `RALPH_CONFIG_DIR`); a missing default file prints `no config at <path>; defaults apply` and exits 0. A missing `--path` file is an error.

With `--store DIR` it also checks `DIR/config.toml` on its own, then the merged result of both files for errors only the combination causes. Each line from a file is prefixed with that file's path. A missing store file is fine.

`config show` prints the merged config, one `key = value  [source]` line per value, where source is `default`, `global` or `store`. A store value that hides a global one adds it, as `key = value  [store; global = file value]`. When an environment variable for that key is set and not empty, the line shows its value instead, then every file value it hides, as `key = "value"  [env NAME; store = file value, global = file value]`, and such a key with no file value gets its own `[env NAME]` line. Flags do not apply to `config show`; in a chat, `/config` also shows the start flags and every source path (see [slash commands: /config](slash-commands.md#config)). After the values, `config show` prints the inbox alert mute of the store: `mute store: <dir>` (only without `--store`, when the store comes from `RALPH_CHAT_STORE` or `./.ralph`), then `mute: none` when sound and notification are both on and not muted, else `mute: sound <state> [source], notification <state> [source]`, where each part is `on [config]`, `off [config]` or `muted [runtime]` (`muted [runtime until HH:MM]` for a mute with an end). A store it cannot resolve prints `mute: unknown (<error>)`.

| Line | Meaning |
|------|---------|
| `unknown key: chat.wrap_widh` | Key that no setting uses; chat ignores it |
| `[chat] edit_mode = "nano" is not "emacs" or "vi"; using "emacs"` | Invalid value that chat warns about and replaces with a default |
| `watch_timeout_secs must be above 0.` | Value chat rejects at startup |
| `cannot read prompt file <path>: <error>` | A `[chat] prompt_file` or `append_prompt_files` path (after relative paths resolve against the file) that is missing or unreadable; chat skips it with a warning |
| `note: ...` | Deprecation; does not fail the check |
| `ok: <path>` | No errors |

Parse failures and invalid `[workers]` or `[wire.prices]` values also fail the check. Exit code is 1 when any error is found. Environment variables and `$EDITOR` are not consulted.

---

## ralph usage

```bash
ralph usage [daily] [FILTERS] [--text | --png PATH]
ralph usage by <kind|store|harness|model|ticket|run|thread|send-it> [FILTERS] [--text | --png PATH]
ralph usage cache [FILTERS] [--text]
ralph usage compare [--ledger FILE] [--against FILE] [FILTERS] [--text]
```

Prints cost reports from the usage ledger (`<config dir>/usage.jsonl`, or the file `[usage] ledger` names). It only reads, calls no model and costs $0. Dollars are list price times tokens (`est.`), never the cost a harness reports. `+ no price` and `$X*` mark a lower bound; `excluded` (old codex rows without the `per_thread_usage` marker), `no data` (a cursor spawn with no usage row) and `(model missing)` are states, not `$0`.

| Option | Meaning |
|--------|---------|
| `daily` (default) | One row per local day (date and weekday), a trend line and a total |
| `by <DIM>` | Group by kind, store, harness, model, ticket, run, thread or send-it run. `thread` takes the thread id from a `<store>/threads/<id>` store path, so old rows count too; other stores show as `main`. `send-it` groups by the `send_it_run` id (`<plan hash>@<approval time>`); rows without one show as `unknown` |
| `cache` | Cache hit rate per model; has no chart |
| `compare` | Compare chat turns and process phases. Has no chart |
| `--against FILE` | Compare a second ledger, resolved from the current directory |
| `--since`, `--until` | A local day (`YYYY-MM-DD`) or an RFC 3339 time. `--since` is inclusive, `--until` is exclusive |
| `--ledger FILE` | Read this ledger instead of `[usage] ledger` or `<config dir>/usage.jsonl`. A relative path is read from the current directory. It moves only this read; chats and workers keep writing where the config says |
| `--store DIR` | Only this store's rows, and only its workers log for tickets. Without it, tickets come from the log of every store in the ledger |
| `--harness`, `--model`, `--ticket`, `--kind` | Keep only matching rows |
| `--text` | Print text even on a terminal that can draw images. Conflicts with `--png` |
| `--png PATH` | Write the chart to a PNG file and print `Wrote PATH`. Conflicts with `--text` |

With neither `--text` nor `--png`, a terminal that can draw images shows the chart inline; otherwise (piped output, no image support) the command prints text. `ralph usage cache` prints the per-model hit table, then sections for cost per claude process, keepalive idle periods, the first turn after a reset, cache misses by cause and a labelled saving estimate. `ralph usage cache --png` exits 1 with `the cache view has no chart` and writes no file. A missing ledger prints `No usage ledger at <path>.` and exits 0.

`by harness` separates chat as `main/agy`, `main/fx`, and `main/claude` from workers.
`--harness main` selects all chat. `--harness main/agy` selects agy chat. With `--kind main` or `compare`, a
bare chat harness also matches chat. Bare names otherwise match workers.

`compare` includes named and legacy chat turns. It excludes workers and pings and does not read
worker logs. Ticket filters use only recorded ticket fields. Cold means `process_turn == 1`, which
marks a new process even with a cache hit. Warm means `process_turn > 1`. Missing or zero counters
have unknown phase. Unknown harnesses and missing models remain visible. The unknown phase panel
appears only when counters are missing or zero.

Input, writes, read percentage, output, thinking and estimated USD show means, medians and valid
sample counts `n/N`. Read percentage is `100 * reads / (input + reads + writes)`. Zero denominators
omit that metric. Thinking is a subset of output and is not charged twice. Missing thinking or
thinking above output is omitted. Historical agy rows without thinking stay missing. Incomplete or
excluded prices omit only USD metrics.

Process samples have equal weight. Each phase sums its tokens and uses the ratio of summed reads to
summed prompt tokens. USD shows both the phase total and USD per phase turn. A missing run, a start
above 1, a zero or missing counter, a gap, or a partly filtered process excludes that process from
process statistics. Its selected turns still count in turn statistics. Segmentation occurs before
time and model filters. A final contiguous prefix is observed usage, not proof that the process
ended.

For a two-file comparison, record the same prompts, model, effort and restart schedule in isolated
ledgers, then run `ralph usage compare --ledger a.jsonl --against b.jsonl`. Labeled sections A and B
are independent. Matching run IDs do not join processes. Compatible panels print in side-by-side
columns. Different layouts print as separate sections. Turns are not paired.

A missing single ledger prints `No usage ledger at <path>.` and exits 0. With `--against`, either
missing file fails with its path and prints no partial report. Other read errors fail with the
affected path. Compare refuses `--png` before reading inputs and writes no file.

Gemini rows use built-in list prices (standard paid tier, from https://ai.google.dev/gemini-api/docs/pricing, checked
2026-12-15) for `gemini-4-carbon`, `gemini-4-argon`, `gemini-4-neon`, `gemini-4-hydrogen` and
`gemini-3.8-flash`. The Flash rate change was checked on 2026-12-21. Flash costs $0.75 input,
$0.075 cached input, and $3.75 output per million tokens before 2027-01-01 UTC. From that date
the rates are $1.50, $0.15, and $7.50. Ralph uses the row's recorded UTC day and uses the earlier
rates when the date is missing or invalid.
Google charges for Gemini 4 cache writes from 2027-01-12, and ralph's Gemini costs can read low from then because harnesses may omit write counts.
Agy worker rows are priced too. An explicit `[wire.prices."gemini-4-neon"]`
override wins over the built-in rate. Set finite nonnegative `input`, `cache_read` and `output` in
USD per million tokens. Only explicit `cache_write_5m`, `cache_write_1h`, `cache_write_30m` and
`cache_write_12h` rates apply. No provider multipliers are assumed. The `-low`, `-medium` and
`-high` effort names use the base rate unless an exact effort override exists. An exact override
takes precedence over the base override. Unknown suffixes do not alias the base. Unknown models,
rows with no model, unknown cache-write tiers and missing reliable tier information remain
unpriced.

---

## ralph worker

```bash
ralph worker verify <agy|cursor|codex|claude|opencode> [--live [--yolo]]
```

Runs the installed worker agent in a fresh temporary directory and prints `PASS`, `FAIL` or `UNKNOWN` per check, then a summary line that says whether `--live` ran. For `claude` and `opencode` the summary also names the model, chosen from `[claude] model` or `[opencode] model` as `ralph worker spawn` does (claude's default model, or the opencode default, when unset). Exit code is 0 when every blocking check passes and 1 otherwise. A full pass records the agent version in `verified-agents.json` in the config directory (honours `RALPH_CONFIG_DIR`), which stops the "differs from the tested" warning for that version.

For agy, the free check uses Flash-low for settings readback and sends no prompt. An explicit `--live` sends Flash-low prompts, checks an actual worker MCP report and its matching usage tokens, then checks that `session/cancel` stops a running prompt, and can incur charges. `--yolo` (agy only, requires `--live`) starts agy with its yolo process flag, opens sessions in yolo mode, sends one shell prompt that writes the time to a file, and requires 0 permission requests and that file within the turn. Authorize a live check before running it.

Without `--live` no prompt is sent and no model is called. For the other agents, `--live` adds the agent-specific reply, permission or cancel checks, which use model calls. A failed or unknown cancel is printed but never fails the spec. See [Headless workers](guide/headless-workers.md#verify-an-agent-version) for the checks.

---

## ralph inbox

```bash
ralph inbox post --store <DIR> --from <SOURCE> <FILE|->
```

Delivers a text report to a chat inbox, so a script or CI job can reach the person. The report arrives as `external:<SOURCE>` with status `report`. Nothing is stored in the chat log and no model runs.

| Argument | Effect |
|----------|--------|
| `--store <DIR>` | Required. The chat store, relative to the current directory. It must exist and hold `log.jsonl`, `LOCK` or `CHAT`; ralph never creates a store |
| `--from <SOURCE>` | Required. 1 to 32 lowercase letters, digits or dashes, not starting with a dash. ralph adds `external:`; a value with `:` is refused |
| `<FILE\|->` | The report text: a file path, or `-` for stdin |

The text must be UTF-8, not empty (blank text counts as empty) and at most 65536 bytes. ralph turns `\r\n` into `\n`. ralph strips one leading byte order mark (U+FEFF); a U+FEFF anywhere else is refused. ralph refuses text that still has a refused character. The refused characters are the C0 controls except newline and tab, so a lone `\r` or ESC. They are also DEL, the C1 controls, and the line separators U+2028 and U+2029. They are also the Unicode format characters, including U+00AD, the bidi controls such as U+202E and U+2066 to U+2069, and U+200B. The tag characters U+E0020 to U+E007F are refused too, so subdivision flag emoji are refused. U+200C and U+200D, the joiners, are allowed. The error names the first refused character, for example `The report contains the refused character U+001B.` Larger input is refused, never truncated. ralph reads at most 65537 bytes. On success it prints `Posted a report from external:<SOURCE> to <store>`. Exit code is 2 when clap refuses the arguments: a missing `--store`, `--from` or input, or a bad `--from` value. Exit code is 1 for a bad store, unreadable, non-UTF-8, empty, oversized or refused-character input, or a failed write; ralph prints `Error: <message>` for these.

---

## ralph upgrade

```bash
ralph upgrade [--check] [--force]
```

Installs the latest published GitHub release of ralph over the running binary. It calls the GitHub API without authentication.

| Flag | Effect |
|------|--------|
| `--check` | Print the installed and latest versions and what `ralph upgrade` would do; download nothing |
| `--force` | Replace a dev build (`-dev` in `ralph --version`), even with an older release |

Exit code is 1 when GitHub is unreachable, the directory of the binary is not writable, the checksum does not match, or a dev build is refused. Already on the latest release exits 0. See [Upgrade](introduction.md#upgrade) for the steps.

---

## Exit Codes

| Code | Meaning |
|------|---------|
| `0` | Success - all operations completed successfully |
| `1` | Error - operation failed (see error message for details) |

---

## See Also

- [Configuration](configuration.md) - Detailed configuration file documentation
- [ralph themes](#ralph-themes) - List available syntax highlighting themes
