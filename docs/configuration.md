# Configuration

Ralph uses a TOML configuration file for persistent settings. This document covers file locations, available options, and configuration precedence.

## Configuration File Location

Ralph stores its configuration in platform-specific directories:

| Platform | Config Directory | Config File |
|----------|------------------|-------------|
| **Linux** | `~/.config/ralph/` | `~/.config/ralph/config.toml` |
| **macOS** | `~/Library/Application Support/ralph/` | `~/Library/Application Support/ralph/config.toml` |
| **Windows** | `%APPDATA%\ralph\` | `%APPDATA%\ralph\config.toml` |

### Environment Variable Overrides

You can override the config directory with an environment variable:

| Variable | Purpose |
|----------|---------|
| `RALPH_CONFIG_DIR` | Override config directory (where `config.toml` is stored) |

Example:
```bash
# Use a custom config directory
export RALPH_CONFIG_DIR=/path/to/custom/config
ralph chat
```

Run `ralph config check` to find unknown keys and invalid values in this file (see [CLI reference](cli-reference.md#ralph-config)). The `[ask]` and `[ask.claude]` tables and the `[theme.ui] ask_path` key are no longer used: ralph still starts, and `config check` prints a `no longer used` note.

## Configuration Precedence

Settings are resolved in this order (highest priority first):

1. **CLI flags** (e.g., `--theme "Solarized (dark)"`)
2. **Environment variables** (e.g., `RALPH_THEME=Solarized (dark)`)
3. **Store config file** (`<store>/config.toml`, chat commands only)
4. **Global config file** (`config.toml` in config directory)
5. **Default values**

This means CLI flags always win, allowing you to override config file settings for specific invocations.

The two files merge per key: a key in the store file replaces the same key in the global file, and every other global key stays. Tables merge recursively. Arrays replace, they never append. Either file may be missing.

Chat commands (`ralph chat` and its helper processes) and `ralph thread merge` read the invoking store file. `ralph wire` and other commands read only the global file.

Relative entries in `[chat] skills`, `prompt_file` and `append_prompt_files` resolve from the directory of the file that lists them; `~` and absolute entries stay as written, and `--skill` and `RALPH_CHAT_SKILLS` keep their own rules. `worktree_dir` stays relative to the repo root in both files.

What a store file can change: it can override any key. If either the global or store file fails to parse or validate, ralph names the offending file and error and refuses to start instead of falling back to defaults or dropping the store layer. `ralph config show` and `ralph config check --store DIR` report the same failure as an error. A removed `permission_mode` key in `[chat]` names the file and the new table, then stops.

`ralph config show [--store DIR]` prints the merged config and the source of each value (default, global or store); a store value that hides a global one also shows the global value, as `[store; global = 80]`, and a value whose environment variable is set shows the variable's value, tagged `env NAME`, then every file value it hides. Flags do not apply to it. In a running chat, `/config` prints what that chat resolved at start: the start warnings, the config files, store and other paths in full (a file that does not exist is marked `(missing)`), the set variables, the start flags, and every value tagged default, global, store, env or flag, with each layer it overrides (see [slash commands: /config](slash-commands.md#config)). `ralph config check --store DIR` checks both files and the merged result (see [CLI reference](cli-reference.md#ralph-config)).

## Configuration File Format

The config file uses TOML format. All sections and fields are optional - only include what you want to customize.

### Complete Example

```toml
# Ralph Configuration File
# Location: ~/.config/ralph/config.toml (Linux)
#           ~/Library/Application Support/ralph/config.toml (macOS)
#           %APPDATA%\ralph\config.toml (Windows)

[theme]
# Syntax highlighting theme for code blocks and diffs
# Can be a built-in theme name or path to a .tmTheme file
name = "base16-ocean.dark"

# When true, don't apply theme background colors
# Useful if you want your terminal's background to show through
no_background = false
```

### Minimal Example

```toml
# Just set the theme, everything else uses defaults
[theme]
name = "Solarized (dark)"
```

## Configuration Sections

### `[nap]` and `[tag]` - Memory models

Serve prints startup warnings once per opened session to its stderr. These warnings do not appear in `chat --connect`.

`[nap]` controls nap summaries and thread merge digests. `[tag]` controls entry tagging. `[nap]` and `[tag]` accept `harness` `"claude"`, `"codex"`, `"agy"` (Google Gemini through `agy acp`, tools blocked), `"cursor"` (`agent -p` in an empty temporary workspace, read-only `--mode ask`, without `--force`; a tool call fails the pass, and the workspace's own `~/.cursor/projects` entry is removed after it) or `"fx"` (`fx ask --no-save --json` in an empty temporary directory with no environment overrides, `--no-additional-dirs`, `--permission-mode ask`, all 6 skill/MCP `--context-limit` budgets at `0`, all 13 movable built-in tools moved to `toolbox`, `--config` disabling context/hooks/monitor/titles/history/upgrades/sounds and capping `max_agent_steps=1`, and a neutral `--system` on thread merges; `fx v0.0.20` still exposes the `toolbox` meta-tool, settings-only `first_call_tool_choice`, global `~/.fx/mcp.json` discovery, minimal runtime context and OAuth lockfile checks, and any tool or subagent call fails the pass). Unset, both follow `chat.harness`; set `harness = "claude"` to keep claude. A worker harness with no one-shot pass (`"opencode"`) turns that pass off: `ralph config check` and chat start print one note, and untagged entries wait for a supported harness. Any other name is an error. Each accepts `model` (default `"haiku"` for nap and `"claude-haiku-5-5"` for tag), plus optional `provider` and `effort` (used only with `harness = "fx"`; `ralph config check` notes them on other harnesses). Model names must be nonempty and cannot start with an option; `provider`, `effort` and `fx` models also reject whitespace and control characters. On codex, agy, cursor and fx, an unset or bare claude model (such as the inherited Haiku default) uses that harness's own default model (on `fx`, gateway-prefixed IDs such as `"anthropic/claude-haiku-4.5"` are kept). Models do not need an entry in the price table. Settings merge per key between global and invoking store config. Invalid config prevents model calls.

### `[schedule]` - Scheduled Workers

```toml
[schedule]
harness = "codex"
model = "gpt-5.6-luna"
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `harness` | string | `"claude"` | Harness of scheduled workers: `"claude"`, `"codex"` or `"agy"`. Containment is partial for each: `"claude"` can still create new files in the root of the shared `.git`, `"codex"` can still write its own `config.worktree`, where the push-guard settings live, and `"agy"` needs `enableTerminalSandbox` in its own settings, and no live run proves that it blocks writes outside the worktree. `"cursor"` is refused at the start: cursor print workers need `--force`, and `--force` disables Cursor's OS sandbox, so shell commands could write outside the worktree. `"opencode"` is refused at the start: it has no OS sandbox and runs shell writes outside the worktree without asking |
| `model` | string | unset | Model of scheduled workers. Unset uses the `[<harness>] model` setting, then the harness default |

Settings merge per key between the global and the store config. If a store changes only `harness`, a global `model` still applies. ralph reads them when a task is due, so a change needs no restart. A harness that is not supported yet, or a config that does not load, stops the start: you get an alert with the reason, and the schedule is removed, also for a repeating task. `ralph config check` reports a config that does not load before that, but not a refused harness.

### `[theme]` - Syntax Highlighting

Controls how code blocks and diffs are displayed in the terminal.

Code fences use syntect's default syntaxes plus the extra set from `two-face` (bat's syntaxes, for example TypeScript, TSX, TOML, Dockerfile, Kotlin and Terraform). The fence tags `shell`, `jsx` and `jsonc` are read as `sh`, `tsx` and `json`. A fence with an unknown tag prints as plain text. A terminal shows each block as a code frame, shaded from the theme colours.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `name` | string | `"base16-ocean.dark"` | Theme name or path to `.tmTheme` file |
| `no_background` | bool | `false` | Disable theme background colors; code frames use rules instead of a fill |

#### Per-role themes: `[theme.assistant]` and `[theme.agent]`

Each role has its own markdown theme. `assistant` styles the replies of `ralph chat`. `agent` styles worker messages that `ralph chat` shows from `/inbox`, including the worker header box.

```toml
[theme.assistant]
code = "Monokai Extended"   # code-block theme; overrides [theme] name
heading1 = "cyan"

[theme.agent]
code = "Solarized (dark)"   # default: the assistant code theme
heading1 = "#ff6ac1"
inline_code = "dark_cyan"
border = "magenta"
```

| Key | Assistant default | Agent default | Styles |
|-----|-------------------|---------------|--------|
| `code` | `[theme] name` | assistant code theme | Syntax theme for fenced code blocks |
| `heading1`, `heading2`, `heading3` | `cyan`, `blue`, `magenta` | `green`, `dark_green`, `dark_yellow` | Headings (always bold) |
| `bold`, `italic` | terminal default | terminal default | Emphasis color |
| `inline_code` | `yellow` | `dark_cyan` | Inline code text; no effect on `ralph web` |
| `inline_code_bg` | ANSI `235` (dark gray) | ANSI `235` (dark gray) | Inline code background; no effect on `ralph web` |
| `bullet` | `dark_grey` | `dark_green` | List bullets; no effect on `ralph web` |
| `quote`, `table` | termimad default | termimad default | Quote mark, table borders |
| `link`, `url` | `blue`, `cyan` | `blue`, `cyan` | Link label (underlined), link URL; no effect on `ralph web` |
| `memory_ref` | `magenta` | `magenta` | `#N` memory references; no effect on `ralph web` |
| `border` | `dark_blue` | `dark_blue` | Worker header box border; no effect on `ralph web` |
| `done`, `blocked`, `waiting` | `dark_green`, `dark_red`, `dark_yellow` | same | Worker status (`failed` uses `blocked`, `check` uses `waiting`) |
| `pill_ok`, `pill_bad`, `pill_warn`, `pill_info`, `pill_accent` | `dark_green`, `dark_red`, `dark_yellow`, `blue`, `blue` | same | Emphasis pill colours (follow `done`, `blocked`, `waiting`, `link` by default) |

A color is a name (`black`, `red`, `green`, `yellow`, `blue`, `magenta`, `cyan`, `white`, `grey`, their `dark_` forms, `dark_grey`, `reset`), `#rrggbb`, or an ANSI 256 number from `0` to `255` (for example `236`). `ralph chat` warns at start for an unknown key or a bad color and keeps the default for it. Plain output stays plain when stdout is not a TTY or `NO_COLOR` is set.

#### Status line colors: `[theme.status]`

`ralph chat` paints its status line from this table. Every key is optional and takes the same color values as the role themes. Keys that are missing keep the defaults below, so an empty or missing table draws the same bar as before. The removed `memory_fg` key is an unknown key now: it is ignored with a warning. `ralph chat` warns at start for an unknown key or a bad color and keeps the default for it.

```toml
[theme.status]
mode_idle_fg = "black"    # IDLE block text
mode_idle_bg = "green"    # IDLE block background
mode_hold_fg = "black"    # HOLD block text
mode_hold_bg = "cyan"     # HOLD block background
mode_nap_fg = "black"     # NAP block text
mode_nap_bg = "magenta"   # NAP block background
mode_inbox_fg = "black"   # INBOX block text
mode_inbox_bg = "yellow"  # INBOX block background
mode_work_fg = "white"    # WORK block text
mode_work_bg = "blue"     # WORK block background
store_fg = "reset"        # session name text
workers_fg = "reset"      # workers text
watches_fg = "reset"      # watches and scheduled-task text
base_bg = "#303030"       # bar background: filler, name, workers, watches
```

The default `base_bg` is ANSI color 236, written `#303030` above. `reset` is the terminal's own text color. Powerline glyphs take their colors from the neighbouring blocks, so they have no keys.

#### Input colors: `[theme.input]`

`ralph chat` draws the Next step pre-fill in its own color, so you can tell it from your own draft. The text goes back to the normal color on the first edit and stays normal, even if you retype the same words. Held and queued text keeps the normal color. The key is optional and takes the same color values as the role themes. `ralph chat` warns at start for an unknown key or a bad color and keeps the default for it.

```toml
[theme.input]
suggestion = "cyan"  # Next step pre-fill text
```

#### Diff colors: `[theme.diff]`

ralph paints diffs and Edit, Write and NotebookEdit results with this table. Every key is optional and takes the same color values as the role themes. Keys that are missing keep the defaults below, so an empty or missing table paints the same bytes as before. File and diff headers stay bold and have no keys. `ralph chat` warns at start for an unknown key or a bad color and keeps the default for it. Plain output stays plain when stdout is not a TTY or `NO_COLOR` is set.

| Key | Default | Paints |
|-----|---------|--------|
| `add_fg` | `dark_green` | Added diff lines (`+`) |
| `del_fg` | `dark_red` | Removed diff lines (`-`) |
| `hunk_fg` | `dark_cyan` | Hunk headers (`@@`) |
| `add_bg` | `#2d822d` | Line-number background of added and "After" blocks |
| `del_bg` | `#8c2d2d` | Line-number background of "Before" blocks |

```toml
[theme.diff]
add_fg = "dark_green"
del_fg = "dark_red"
hunk_fg = "dark_cyan"
add_bg = "#2d822d"
del_bg = "#8c2d2d"
```

#### Tool colors: `[theme.tools]`

ralph paints tool calls and tool results with this table. It covers the invocation line (`▶ Name args`, or `● Recall args` for the chat memory tools), the result marks, and the labels of Edit, Write and NotebookEdit results. Every key is optional and takes the same color values as the role themes. Keys that are missing keep the defaults below, so an empty or missing table paints the same bytes as before. Bold and dim text stay hard-coded and have no keys. `ralph chat` warns at start for an unknown key or a bad color and keeps the default for it. Plain output stays plain when stdout is not a TTY or `NO_COLOR` is set.

| Key | Default | Paints |
|-----|---------|--------|
| `name` | `dark_cyan` | Tool name and result headers |
| `args` | `dark_grey` | Invocation arguments |
| `label` | `dark_grey` | Secondary labels and dimmed result output |
| `ok` | `dark_green` | Success marks (`✓`) |
| `error` | `dark_red` | Error marks and messages (`✗`) |
| `accent` | `dark_yellow` | Pending marks (`⋯`) and inline indicators such as `(new file)` |
| `match_path` | `dark_grey` | Grep `file:line:` prefix |
| `match_text` | `yellow` | Grep match text |

```toml
[theme.tools]
name = "dark_cyan"
args = "dark_grey"
label = "dark_grey"
ok = "dark_green"
error = "dark_red"
accent = "dark_yellow"
match_path = "dark_grey"
match_text = "yellow"
```

#### UI colors: `[theme.ui]`

ralph paints the spinner, the chat sent prompt, warnings, success notices, and the rule between chat turns with this table. Every key is optional and takes the same color values as the role themes. Keys that are missing keep the defaults below, so an empty or missing table paints the same bytes as before. Bold, dim, and underline stay hard-coded and have no keys. `ralph chat` warns at start for an unknown key or a bad color and keeps the default for it. Warnings printed before the config loads use the default `warning` color. Plain output stays plain when stdout is not a TTY or `NO_COLOR` is set.

| Key | Default | Paints |
|-----|---------|--------|
| `spinner` | `dark_cyan` | Spinner frame |
| `ask_header` | `dark_magenta` | Sent prompt in `ralph chat` |
| `ask_ok` | `dark_green` | The `✓` symbol and box border of `ralph chat` success notices such as `codex session <id> resumed` |
| `ask_error` | `dark_red` | Critical colour in rendered diagrams |
| `warning` | `dark_yellow` | Warning symbol and box border |
| `rule` | ANSI `238` | Rule printed between chat turns |

```toml
[theme.ui]
spinner = "dark_cyan"
ask_header = "dark_magenta"
ask_ok = "dark_green"
ask_error = "dark_red"
warning = "dark_yellow"
rule = "238"
```

Mermaid pictures in replies and `/view` take their colors from this table too; see [`[mermaid.style]`](#mermaidstyle---diagram-pictures) `palette`.

Code theme precedence for the assistant: `--theme` > `RALPH_THEME` > `[theme.assistant] code` > `[theme] name` > default.

The old `[theme] agent = "<theme>"` string still works as `[theme.agent] code = "<theme>"`; `ralph chat` prints a deprecation warning for it.

#### Built-in Themes

Run `ralph themes` to see all available themes:

```
Available syntax highlighting themes:

  InspiredGitHub
  Solarized (dark)
  Solarized (light)
  base16-eighties.dark
  base16-mocha.dark
  base16-ocean.dark (default)
  base16-ocean.light
```

#### Using a Custom Theme

You can use any TextMate-compatible `.tmTheme` file:

```toml
[theme]
name = "/path/to/my-custom-theme.tmTheme"
```

#### Theme Environment Variable

The `RALPH_THEME` environment variable can be used instead of the config file:

```bash
# Set theme via environment variable
export RALPH_THEME="Solarized (dark)"
ralph chat

# Or for a single command
RALPH_THEME="Monokai Extended" ralph view README.md
```

#### Disabling Background Colors

If your terminal has a specific background color you want to preserve:

```toml
[theme]
name = "base16-ocean.dark"
no_background = true
```

Or via environment variable:
```bash
export RALPH_NO_BACKGROUND=1
```

### `[chat]` - Persistent Chat

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `mcp_servers` | list of strings | `["mcptools"]` | Servers from `~/.claude.json` to load in chat turns and in claude workers |
| `permissions` | `"ask"` or `"yolo"` | `"ask"` | Approval for elevated mcptools `execute`/`call_tool` calls (`allowWrites` or `allowSpend` true) and, on `harness = "agy"`, plain `agy` ACP tools (such as `run_command`). `"ask"` waits for `y`, `n`, `a` or `/answer @chat <token> allow_once\|deny\|allow_always`; `"yolo"` runs them with no prompt (on `agy`, passes `--dangerously-skip-permissions`, skips `session/set_mode`, and auto-accepts protocol asks offering `allow_once` unless overridden by `chat --permission-mode` or `RALPH_CHAT_PERMISSION_MODE`). Reads are unchanged; malformed mcptools flags are always denied. Claude chat keeps mode `auto` unless `[chat.claude] permission_mode`, the flag or the environment sets one. `a` saves mcptools grants to `mcptools-grants.json` in the main store. Over `--connect` and serve, asks in `"ask"` push to attached clients and deny at once when no client is attached. A wrong value warns and uses `"ask"` |
| `harness` | `"claude"`, `"agy"` or `"fx"` | `"claude"` | Agent CLI chat runs on. Unset `[chat.agy] model` uses agy's own default. A wrong value is a config error. Change it and restart chat; the memory store carries over and no harness session is resumed |
| `skills` | list of paths | `[]` | Skill directories exposed to chat |
| `prompt_file` | path | unset | Text file of reply and behaviour rules for the chat system prompt, such as reply format, ask-first, verify and development roles. Unset adds no such rules; [`docs/examples/chat-behaviour.md`](examples/chat-behaviour.md) holds the rules earlier versions built in. The file cannot remove ralph's own rules: memory and recall, the Next step line, the tool contract (`help`, `config`), the worker, watch, inbox and stage rules, and the forget and logging rules. A file that is empty or only whitespace prints a warning and counts as unset |
| `append_prompt_files` | list of paths | `[]` | Text files appended, in order, after the system prompt and before the older chat lines |
| `project_claude_md` | bool | `true` | `false` adds `CLAUDE.md`, `CLAUDE.local.md` and `.claude/CLAUDE.md` of the directory where chat runs to `claudeMdExcludes`; ancestors are not excluded |
| `user_settings` | bool | `false` | `true` loads user settings too (`--setting-sources user,project,local`); it does not change `claudeMdExcludes` |
| `user_claude_md` | bool | `false` | `true` stops excluding `~/.claude/CLAUDE.md` |
| `recent_history_tokens` | integer | `8192` | Token budget for the newest chat messages shown verbatim in the memory view; `0` turns it off |
| `worker_check_secs` | integer | `60` | Seconds between worker checks while chat is open; `0` turns the check off |
| `keepalive_hours` | integer | `4` | Hours after the last real turn during which an idle chat pings claude every 50 min to keep the 1 h prompt cache warm; `0` turns it off |
| `worker_quiet_secs` | integer | `300` | Seconds a running Cursor, opencode or Codex worker may send no activity (ACP traffic, session SSE events or Codex app-server frames) before one inbox alert; must be above 0, else a warning and `300`. The 300 s default is measured for Cursor and opencode, not for Codex: silences outside tool calls reached 132 s, and a tool call is silent for its whole run, so a tool call over 300 s alerts once ([Quiet periods](guide/headless-workers.md#quiet-periods-2026-10-22)). With a tool open, the alert reads `tool <name> running N s` ([Tool in flight](guide/headless-workers.md#tool-in-flight-guz-2047)). An idle worker that reported `working` is also watched: `said it is working; no activity for N s`. Runs on the worker check, so `worker_check_secs = 0` turns it off too |
| `reset_turns` | integer | `30` | Turns one `claude` process serves before chat drops it and respawns from the store; must be above 0, else a warning and `30` |
| `reset_tokens` | integer | `140000` | Context tokens of the last assistant message at which chat drops the process and respawns from the store; must be above 0, else a warning and `140000` |
| `watch_timeout_secs` | integer | `3600` | Seconds before a watch is killed and reports that it timed out; applies to every watch without its own `timeout_secs`; `0` is an error |
| `tag_entries` | bool | `true` | `false` turns off the background pass that tags new chat messages `rule`, `decision` or `approval` with `[tag].model` after each reply; while it is off, messages written are never tagged later |
| `wrap_width` | integer | unset | Column cap for chat replies and the prompt area; `0` or unset wraps at the terminal width |
| `thinking` | `"off"`, `"preview"` or `"full"` | `"preview"` | Live thinking display in chat: hide it, show up to six lines per turn, or show all lines. The displaying client uses its own setting. Thinking is not saved with replies |
| `emphasis` | bool | `false` | Draw status words in live chat replies as coloured pills (`[[Done]]`, `[[Failed]]`, and the other pill words). Off when `NO_COLOR` is set or output is not a terminal; the raw `[[Word]]` text then stays visible. Also adds a short pill rule to the system prompt |
| `emphasis_round` | bool | `false` | Draw pills with rounded caps (U+E0B6 and U+E0B4, each one column wide). Needs `emphasis = true`, colour on, and a Nerd Font in the terminal. With `emphasis` off or `NO_COLOR` set, it is ignored and the raw `[[Word]]` shows; with `emphasis` on and both keys off, pills are square. No environment variable. |
| `emphasis_icons` | bool | `false` | Draw a Nerd Font icon before each pill word: Done check, Failed cross, Warning triangle, Note info, Question help, Decision gavel, Next arrow. Needs `emphasis = true`, colour on, and a Nerd Font in the terminal; the Mono variant is recommended, because other variants can draw icons two cells wide. Works with `emphasis_round` on or off. With `emphasis` off or `NO_COLOR` set, it is ignored and the raw `[[Word]]` shows. No environment variable. |
| `cell_output_limit` | integer | `200` | Lines of cell output sent to Claude, per stream (stdout, stderr): first half and last half kept; `0` sends all |
| `cell_output_bytes` | integer | `65536` | Bytes of cell output sent to Claude, per stream (stdout, stderr): head and tail kept; `0` sends all |
| `worker_base` | string | unset | Base branch that `close_worker` checks for unmerged commits and scheduled workers branch from on `origin` |
| `worktree_dir` | string | `.worktrees` | Directory that holds worker worktrees; a leading `~` expands to home, relative paths resolve against the repo root |
| `inbox_alert_sound` | bool | `true` | Play a sound when a worker report arrives. Skipped, with the notification, when Rex shows the report as a question through `terminal_status` |
| `inbox_alert_notification` | bool | `false` | Also send a system notification (`<id> <status>`) |
| `inbox_alert_unknown_focus` | `"alert"` or `"silent"` | `"alert"` | ralph never detects focus, so this key decides for every worker report: `"alert"` alerts, `"silent"` plays no sound and sends no notification |
| `prompt_prefixes` | bool | `false` | Show the first and continuation markers in local, queued and connected chat input and queued echoes |
| `status_powerline` | bool | `false` | Use powerline glyphs (`\ue0b0`, `\ue0b2`) between status line segments; needs a patched font. Off draws plain colour blocks |
| `auto_hold` | bool | `true` | When a turn ends with a suggested reply of exactly `/hold <target>` for a listed worker, watch, or schedule, enter that hold at once instead of pre-filling the prompt; `false` always pre-fills |
| `hold_progress` | bool | `true` | During `/hold`, show one dim progress line per held worker above the status bar (id, `held <time>`, activity, rebase step, commits), with a second line for its latest status sentence and that sentence's age, refreshed every 30 seconds; `false` shows only the bar. See [slash commands: /hold](slash-commands.md#hold) |
| `resume_summary` | bool | `true` | Print a short recap of where the chat log ended before the first prompt (last message, Next step, live workers and unpushed commits); no model call. `false` turns it off; `chat --skip-summary` skips it for one run. |
| `send_it_max_turns` | integer | `15` | Default turn cap of a `/send-it` run plan that sets none; the run stops when it reaches the cap. `0` becomes `15` with a warning. See [send-it](guide/send-it.md) |
| `send_it_max_usd` | float | `5.0` | Default cost cap in USD of a `/send-it` run plan that sets none, summed from the cost of each run turn; the run stops when it reaches the cap. A value that is not finite or is `0` or less becomes `5.0` with a warning |
| `terminal_status` | bool | `true` | See [Terminal status](status-bar.md#terminal-status). |
| `name` | string | unset | Session name shown in the status bar and the terminal title; `--name` overrides it. Unset uses the git root folder name, then the cwd folder name, then `ralph`. At most 32 characters, control characters removed. A label only: it does not separate stores. |
| `terminal_title` | bool | `true` | See [Terminal title](status-bar.md#terminal-title). |
| `program_resume` | bool | `true` | Report the command that resumes this `ralph chat` to the terminal with OSC 7577 (Program Resume Protocol). Sent only when stdout is a terminal and `OSC7577_TOKEN` holds a valid token. |
| `editor` | list of strings | unset | Ctrl-G editor argv, draft path appended, e.g. `["nvim", "-c", "normal! Go", "-c", "startinsert"]`; unset uses `$VISUAL`, then `$EDITOR`; with none set, Ctrl-G reports an error naming this key and the variables; empty or wrong type warns and falls back |
| `open_editor` | string or list of strings | unset | Editor for worker checkouts. Set `"nvim"` or `["code", "--wait"]` in global or store config. A string names one executable and is not split. Appends literal `.`. Falls back to `editor`, then `$VISUAL`, then `$EDITOR`. Invalid or blank values warn and fall back. `ralph config check` reports invalid values. |
| `send_it_verify` | `"off"`, `"observe"` or `"enforce"` | `"observe"` | How a `/send-it` run treats the optional `verify` command of a `worker_done` step: `"off"` ignores it, `"observe"` runs it and logs a `would block` line on failure, `"enforce"` stops the run on failure. The command runs in the worktree of the worker. The mode is never stored in `run.toml`. Another value is an error in `ralph config check` and uses `"observe"`. See [send-it](guide/send-it.md) |
| `edit_mode` | `"emacs"` or `"vi"` | `"emacs"` | Key bindings of the chat prompt; another value prints a warning and uses `"emacs"`. |
| `empty_submit` | `"inbox"`, `"inbox-first"` or `"phrase"` | `"inbox"` | What Enter on an empty prompt does. `inbox`: open the inbox when reports are unread, else nothing. `inbox-first`: open the inbox when reports are unread, else send `empty_prompt`. `phrase`: always send `empty_prompt`, even with unread reports; use `/inbox` to read them. An unknown value warns and uses `inbox` |
| `empty_prompt` | string | unset | Phrase sent by `inbox-first` and `phrase`, e.g. `"continue"`. Unset, empty or whitespace-only warns and the mode behaves like `inbox` |
| `view` | `"inline"`, `"rex-pane"` or `"rex-float"` | `"inline"` | Where `/view` shows a file. `rex-pane` opens [`ralph view`](cli-reference.md#ralph-view) in a new Rex block, and `rex-float` in a floating Rex panel over 90% of the window, when the chat runs in a Rex pane, else it stays inline; `/view --inline` always stays inline; another value warns and uses `"inline"`. See [slash commands: /view](slash-commands.md#view) |
| `view_pager` | string | `"less -r"` (`"none"` for Rex views) | Pager of [`ralph view`](cli-reference.md#ralph-view): a program and its arguments, split on spaces, no quotes. `"none"` prints the text and waits for `q`. Unset defaults to `"none"` when `[chat] view` is `"rex-pane"` or `"rex-float"`, else `"less -r"`; an explicit value always wins, and an empty value warns and uses that default. It runs as a command, so a store `config.toml` that sets it chooses what `ralph view --store` runs |

`--skill` and `RALPH_CHAT_SKILLS` replace `skills`. `prompt_file` and `append_prompt_files` resolve a relative path against the directory of the config file that sets it (absolute paths and a leading `~` are kept; `~` expands to home), and a store value replaces the global one (a list replaces, it does not merge). Chat reads the files once at start, so a change needs a chat restart. A file that is missing or unreadable prints a warning and is skipped; if `prompt_file` fails, the prompt has no behaviour rules. A store that does not set `prompt_file` keeps the global one; a store `append_prompt_files` replaces the whole global list. `ralph config check` reports each missing or unreadable file as an error. The five keys can be set in the global or the store file. For `[chat.claude] permission_mode` and `[chat.agy] permission_mode`, the precedence is `chat --permission-mode`, then `RALPH_CHAT_PERMISSION_MODE`, then the active harness's key, then `auto` (on `agy`, `[chat] permissions = "yolo"` skips `session/set_mode` unless the flag or environment overrides it). `--recent-history-tokens <TOKENS>` overrides `recent_history_tokens`. Without `worker_base`, `close_worker` uses `origin/HEAD`, then `main`; scheduled workers use `refs/remotes/origin/HEAD` (running `git remote set-head origin --auto` once if unset). For `worktree_dir` the precedence is `chat --worktree-dir`, then `RALPH_WORKTREE_DIR`, then this key, then `.worktrees`. A worker that already has a worktree keeps it: spawn and close look up `worker/<ID>` in `git worktree list` first, so changing the key does not lose running workers. A directory inside the repo is added to `.git/info/exclude`. A config that fails to read or parse skips `worktree_dir`, and the spawn or close result ends with a warning. For `wrap_width` the precedence is `chat --wrap-width <N>`, then `RALPH_WRAP_WIDTH`, then this key; a value that is not a whole number stops chat start with an error. The width used is the smaller of this cap and the terminal width, read at each render, so a narrower terminal still wins. The cap is read once at chat start: a change to this key or `RALPH_WRAP_WIDTH` needs a chat restart; a terminal resize does not. It applies to rendered prose (chat turns and drained worker reports) and to the reedline prompt area: the status line, the draft, and the footer. Code blocks are not wrapped. For `cell_output_limit` and `cell_output_bytes` the precedence is `RALPH_CELL_OUTPUT_LIMIT` / `RALPH_CELL_OUTPUT_BYTES`, then the key, then the default; a value that is not a whole number stops chat start with an error. The caps shape only what Claude receives; the terminal shows all output in `result` fences. `worker_check_secs` has no flag or env var. `chat --no-inbox-sound` and `--no-inbox-notification` turn off the matching alert for one run. `/mute` and `ralph mute` silence alerts further for a while and never turn one on ([Workers: inbox alerts](guide/workers.md#inbox-alerts)).

How inbox alerts and the worker check behave is on [Workers: inbox alerts](guide/workers.md#inbox-alerts) and [Workers: worker check](guide/workers.md#worker-check).

`prompt_prefixes = false` starts connected drafts at column zero without the working directory or input markers. `true` restores the stock working directory, `> ` and `::: ` markers. Both settings keep the same draft wrap breaks and submitted text. `ralph chat --connect` reads this setting from the client's global config; the served store's value does not control the client.

### `[chat.claude]` - Claude Chat Settings

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `model` | string | unset | Model for claude chat when `--model` is not given. Must be nonempty and must not start with an option |
| `permission_mode` | `acceptEdits`, `auto`, `bypassPermissions`, `default`, `dontAsk`, `manual` or `plan` | unset (`auto`) | `claude --permission-mode` for chat turns. Precedence: `chat --permission-mode`, then `RALPH_CHAT_PERMISSION_MODE`, then this key, then `auto` |

An unknown `permission_mode`, from this key, the flag or the environment variable, stops the command before claude starts. The old `[chat] permission_mode` key is removed: a file that has one does not load.

### `[chat.agy]` - Google Antigravity Chat Settings

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `model` | string | unset | Gemini model for agy chat. Unset uses agy's own default; `--model` overrides it |
| `effort` | string | unset | Effort level sent to agy with the model |
| `permission_mode` | `default`, `accept-edits`, `auto` or `plan` | unset (`auto`) | ACP session mode for agy chat turns when `[chat] permissions = "ask"`, or when explicitly overridden by `chat --permission-mode` or `RALPH_CHAT_PERMISSION_MODE`. When `[chat] permissions = "yolo"` and neither the flag nor environment is set, agy chat runs with `--dangerously-skip-permissions`, skips `session/set_mode` (noting this key as skipped), and auto-accepts protocol asks offering `allow_once`. An unknown value stops chat start |

On agy, a claude model (an alias such as `haiku`, or a claude model ID) is refused, from `--model` or from the key.

### `[chat.fx]` - fx Chat Settings

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `provider` | token | `"google"` | Provider passed to fx |
| `model` | token | `"gemini-4-hydrogen"` | Model or alias passed to fx. `chat --model` overrides it |
| `effort` | token | `"low"` | Effort passed to fx |

Each token must be nonempty, contain no whitespace or control characters, and not
start with `-`. Any provider, model or effort token is accepted. fx decides support.
Claude chat accepts Claude model aliases or `claude-*` IDs for `--model`. agy
accepts `gemini-*` IDs. Thread model overrides are stored with the thread.

fx starts with `--ask`. Ralph applies `[chat] permissions` locally to ACP asks and
gates elevated mcptools `execute` and `call_tool` calls. An explicit
`chat --permission-mode` or `RALPH_CHAT_PERMISSION_MODE` must be `ask` and overrides
`yolo`. Ralph imports configured stdio MCP servers and adds the store-bound chat
server. Configured mcptools must use `mcptools mcp stdio --code-mode`. Chat memory
and serve use the same backend. fx must advertise native `systemPrompt` support.
Without it, the session fails before opening. Native instructions, including
configured CLAUDE.md files, must fit within 64 KiB. Memory enters the first turn
before the new message. Ralph does not truncate it or fall back to another
instruction location. Each encoded ACP JSON line has a separate 8 MiB limit.

fx sends no keepalive ping and reports no price, so a dollar cap cannot enforce
unknown spend. Cache token semantics for non-Google providers are unverified. Text
and markdown images remain available. Binary image input is not supported.

### `[chat.capabilities]` - Chat Tools and Reply Capabilities

Enable or disable `ralph-chat` internal MCP tool groups and built-in chat reply capabilities. Keys merge recursively per field between global `config.toml` and `<store>/config.toml`. Disabled tool groups are omitted from MCP `tools/list`, refused if called, and omitted from the chat system prompt (0 prompt tokens). Core memory tools (`zoom`, `recall`, `read`, `search`) and `help` stay always enabled.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `workers` | bool | `true` | Expose `workers`, `spawn_worker`, `reply`, `close_worker` and worker rules in the system prompt. `/workers` remains available locally |
| `watches` | bool | `true` | Expose `watch`, `watch_list`, `watch_stop` and watch rules in the system prompt. `/watch` remains available locally |
| `schedule` | bool | `true` | Expose `schedule` and schedule wait guidance in the system prompt. `/schedule` remains available locally |
| `send_it` | bool | `true` | Expose `propose_run` and `step_result`. When `false`, `/send-it` refuses new runs (`/send-it <goal>`, `/send-it go`, `/send-it edit`) |
| `stage` | bool | `true` | Expose `stage_add` and `stage_done`, and inject the stage block into chat turns. `/stage` remains available locally |
| `changes` | bool | `true` | Expose the `changes` MCP tool. `/diff` and snapshot recording remain controlled locally by `[changes]` |
| `images` | bool | `true` | Allow inline image rendering in chat replies and include the `Images:` prompt paragraph. When `false`, inline images and the `Images:` prompt rule are omitted |
| `spec_ui` | bool | `false` | Opt in to rendering fenced `spec` blocks as ANSI cards in chat replies and add a 1-line prompt hint pointing to `help` topic `spec`. Standalone `ralph view`, `/view`, `ralph web`, and `help` topic `spec` always work regardless of this key |

Status pills remain controlled by `[chat] emphasis` (alongside `emphasis_round` and `emphasis_icons`).

### `[agy]` - Google Antigravity workers

| Field | Type | Default | Description |
| --- | --- | --- | --- |
| `permissions` | `"ask"` or `"yolo"` | `"ask"` | Ask handles permission requests raised by ACP and restores the session's `default` mode. Yolo adds `--dangerously-skip-permissions` to that worker's agy process and automatically accepts offered per-request permissions. The process flag is not yet independently verified in a live worker. An invalid value warns and uses ask. |
| `model` | string | unset (agy's own selection) | An advertised agy model ID. A model in `spawn_worker` takes precedence. A family with several IDs requires an effort that identifies one advertised ID; no implicit fallback. |
| `effort` | string | unset (agy's selection) | A `thought_level` offered by the selected model. There is no spawn effort argument. It must agree with an explicit model's effort suffix. |

The host first selects an advertised model ID with `session/set_model`, waits for its session-specific config update, then validates and sets an explicit effort. It checks the returned model and effort. Invalid, ambiguous, unavailable or unconfirmed settings fail the worker start. Empty or whitespace-containing values fail `ralph config check`; the worker does not silently fall back. Resume uses the saved model, effort and permission mode. Ralph does not write agy's global model defaults. `agy --version` must be at least 1.5.12. Newer versions warn until that exact version passes `ralph worker verify agy`; daily drift checks use the free spec. Sign in yourself using agy's account flow before starting a worker or verifying it; ralph does not manage the login.

### `[cursor]` - Cursor Workers

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `permissions` | `"ask"` or `"yolo"` | `"ask"` | Both run `agent -p --force` per turn. `"ask"` asks the person before each shell command through the hook bridge; `"yolo"` asks nothing |
| `model` | string | unset (cursor's own default) | Model id for Cursor workers that `spawn_worker` starts without a `model`. Passed as `agent -p --model`; unset passes `auto` |

`ask` gates only shell commands. MCP tools run without asking in both modes (`--approve-mcps`). A shell ask with no answer in 120 s is denied. Cursor's own rules (deny lists, sandbox) still apply. Risk under `yolo`: shell commands run without asking. A wrong value or type, or a config that fails to read, warns and uses `"ask"`. The key is read when a Cursor worker starts.

A `model` passed to `spawn_worker` wins over this key. A value that is empty or has whitespace warns in the spawn result and uses cursor's default. A config that fails to load warns and uses cursor's default. The key is read at each spawn. A new worker runs `agent -p --model <value>`, so the user's Cursor default is not changed. A worker resumed from an old ACP session record (no `permissions`) still runs `agent acp`: after `session/load` ralph sets the session `model` option from the value Cursor advertises (`worker::select_cursor_model`), snapshots the user's model keys to `cursor-model-default.json` next to `config.toml` and restores them in `~/.cursor/cli-config.json` and `~/.cursor/acp-config.json` after the set. The next `ralph chat` start puts a leftover snapshot back.

### `[codex]` - Codex Workers

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `permissions` | `"ask"` or `"yolo"` | `"ask"` | `"yolo"` answers `accept` at once to Codex command, file-change and MCP tool-call approvals when `accept` is offered; `"ask"` waits for the person. Session or persistent grants, amendments and permission-grant requests are never auto-answered. Read when a worker starts; a wrong value warns and uses `"ask"` |
| `sandbox` | `"read-only"`, `"workspace-write"` or `"danger-full-access"` | unset (Codex's own `config.toml` decides) | Sandbox for Codex workers, sent as `sandbox` on `thread/start` and `thread/resume`. Unset sends no `sandbox`. Any other value, or a value that is not a string, fails worker startup with a `[codex]` message. Read at each start and each resume. Under `workspace-write` ralph also adds the git common directory of the worker's folder to the writable roots, so `git commit` works in a worktree; if git fails, no root is added. A scheduled worker gets only the git paths a commit needs, with `/tmp` and `TMPDIR` excluded. `writable_roots` and `network_access` stay in `~/.codex/config.toml`. Independent of `permissions`. Setting it can widen access where `~/.codex/config.toml` says `danger-full-access`; that is intended |
| `model` | string | unset (Codex's own default) | Model for Codex workers that `spawn_worker` starts without a `model`. A `model` passed to `spawn_worker` wins. Checked against `model/list` at spawn; an unknown model fails the spawn. A blank value or a value with whitespace warns in the spawn result and uses Codex's default. A config that fails to load adds a warning to the spawn result and codex uses its own defaults |
| `effort` | string | unset (Codex's own setting) | Reasoning effort for Codex workers. Checked against the effective model's `supportedReasoningEfforts` at spawn; an unsupported value fails the spawn and lists the supported ones. There is no `spawn_worker` effort parameter. Read when a worker starts |

Codex setup and limits:

- Version: codex CLI 0.162 or newer, probed with 0.164.0. Older fails the spawn. From 0.165 on, the spawn result warns `codex X is newer than the probed 0.164.0; the app-server protocol may differ.` and goes on.
- Login: ralph never manages Codex keys or env. Run `codex login` yourself. A spawn without login fails with `codex is not logged in; run `codex login``.
- Interrupt: `reply` with `interrupt` is partial. If chat gets no confirmation within 30 s, the outcome is unknown.
- Permissions: only requests that Codex raises are handled (`ask`), and `yolo` accepts one request at a time. Nothing is granted for a session.
- Resume: needs the saved Codex history, the worktree and a Codex login.
- Trust: ralph passes an in-memory `projects."<cwd>".trust_level = "trusted"` override on `thread/start` and `thread/resume`, so Codex writes no trust entry to `~/.codex/config.toml` (GUZ-847).
- Quiet: Codex frames count as activity, not progress. A tool that is silent for longer than `worker_quiet_secs` gives one `tool <name> running N s` alert, not a false Quiet alert.
- Resume failure: a worker that cannot resume (for example, its history is gone) is not resumed. Chat warns `codex session <id> not resumed: ` followed by the start error, writes `codex-error/<id>` and keeps the session record.

### `[claude]` - Claude Workers

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `model` | string | unset (claude's own default) | Model name or alias passed as `--model` to Claude workers that `spawn_worker` starts without a `model` |
| `config_dir` | path | unset (claude uses `~/.claude`) | Folder ralph passes as `CLAUDE_CONFIG_DIR` to every `claude` it starts: chat turns, the memory nap and Claude workers. Relative paths are read from the config file's folder; `~` expands to the home directory. A store config can set it per store. `ralph config check` notes a folder that does not exist |
| `permissions` | `"ask"` or `"yolo"` | `"ask"` | `claude` workers only. `"ask"` spawns claude with `--permission-mode default`, `"yolo"` with `auto`; the worker's own `report` and `set_status` tools never ask. `"yolo"` allows every `can_use_tool` request at once, for that request only (no `updatedPermissions`), including mcptools calls with `allowWrites` or `allowSpend`; `"ask"` waits for the person, but allow rules in the project or user `.claude/settings.json` (under `config_dir` when set) still skip the prompt, because claude sends no `can_use_tool` for them. Read when a worker spawns; a resumed worker keeps the mode it spawned with; a wrong value warns and uses `"ask"` |

`config_dir` picks which Claude login and subscription ralph's `claude` processes use. It also moves the files ralph touches in that folder: the `CLAUDE.md` chat excludes, the `projects/` transcripts and `.claude.json` trust entry that closing a worker removes, and the `.claude.json` that `[chat] mcp_servers` imports from, for chat and for claude workers. With `config_dir` unset, a `CLAUDE_CONFIG_DIR` in ralph's own environment reaches the `claude` it starts, so claude usage rows and worker close follow that folder instead of `~/.claude`. claude does not resolve the value or expand `~`, so ralph reads a relative value from the worktree, claude's cwd. An empty value puts the transcripts in the worktree and keeps `~/.claude.json`. Changing the key in the middle of a chat means `--resume` cannot find the old session. Cursor, codex and opencode workers are not affected.

A `model` passed to `spawn_worker` wins over this key. A value that is empty or has whitespace warns in the spawn result and uses claude's default. A config that fails to load warns and uses claude's default. The key is read at each spawn.

`claude` workers: `reply` with `interrupt` is full. It denies pending permission requests, then sends a `control_request` interrupt. The reply says the turn was cancelled, that nothing was running, or that the worker exited. If claude ignores the interrupt for 10 s, ralph stops the worker, resumes its session and runs the interrupt text first; the reply says the worker was stopped. Resume is partial: a restarted chat resumes each worker with `claude --resume` in its worktree, but a turn running when the chat exited is lost and reported as `blocked`; a moved or deleted worktree is not resumed.

### `[opencode]` - opencode Workers

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `model` | string | `"openai/gpt-6.1-sol"` | `provider/model` for opencode workers that `spawn_worker` starts without a `model` |
| `permissions` | `"ask"` or `"yolo"` | `"ask"` | Session rules of each new opencode worker. `"ask"` asks before `edit`, `shell` and `external_directory`, denies `subagent` and allows the rest; `"yolo"` allows all. Both deny `question` |

A `model` passed to `spawn_worker` wins over this key. A value that is not `provider/model` warns in the spawn result and uses the built-in default. A config that fails to load warns in the spawn result and uses the built-in default. The key is read at each spawn.

`permissions` is read at each spawn. The session keeps its rules, so a resumed worker keeps the mode it spawned with. A wrong value warns, also in `ralph config check`, and uses `"ask"`. The prompt offers only "Allow once" and "Reject": an opencode "always" grant is saved for the project and skips the ask for later workers, and grants saved before still skip it. `"ask"` denies `subagent` because the asks of a child session do not reach ralph. The rules do not gate every shell write outside the worktree, so scheduled opencode workers stay refused.

### `[tickets]` - Ticket Keys

| Key | Default | Meaning |
| --- | --- | --- |
| `linear` | `[]` | Team keys of Linear tickets, such as `["GUZ"]` |
| `jira` | `[]` | Project keys of Jira tickets, such as `["VP20", "KODA"]` |

```toml
[tickets]
linear = ["GUZ"]
jira = ["VP20", "KODA"]
```

`spawn_worker` records a ticket for each worker. The `ticket` argument wins. Without it, a worker id that is exactly `<KEY>-<digits>` for a key above (case-sensitive) is the ticket, and any other id has none. The tracker is the list that holds the key, Linear first. A `ticket` argument that matches no key is kept with no tracker. `/workers <id>` shows it as `ticket  GUZ-918 (linear)`. The key is read at each spawn. A config that fails to load gives no keys, so only an explicit ticket is recorded, with no tracker.

### `[workers]` - `/workers` remote lookups

`/workers` shows each worker's ticket state and PR from background lookups.

Cell values and lookup behaviour: [Inspecting: ticket and PR lookups](guide/inspecting.md#ticket-and-pr-lookups). Commands: Linear `mcptools linear issue get <KEY> --history-limit 0 --json` (reads `state`), Jira `mcptools atlassian jira get <KEY> --json` (reads `status`), GitHub `gh pr list --head worker/<id> --state all` in the chat's directory.

| Key | Default | Meaning |
| --- | --- | --- |
| `view` | `"table"` | `table` shows a table when it fits and worker blocks otherwise. `list` always shows worker blocks |
| `report_changes` | `"summary"` | What each worker report says about the worktree's changes. `summary` adds one line, for example `worker/GUZ-2194: 2 ahead of main, 0 behind · 14 files +274/-6 · worktree clean · merges clean`; a dirty worktree shows `worktree dirty: N files` and merge conflicts show `conflicts: a.rs, b.rs`. `full` adds the diffstats since spawn and since the last turn, once when they list the same changes. `off` adds nothing. The "Test edits after red" warning shows in every mode. See [Inspecting](guide/inspecting.md) |
| `pr_provider` | `"github"` | `github` looks up the PR with `gh`. `none` turns PR lookups off and the PR cell shows `-` |
| `lookup_timeout_ms` | `5000` | Kill one lookup, with its child processes, after this many milliseconds. The cell shows `?`. Minimum `1` |
| `cache_secs` | `60` | Show a result for this many seconds, failures too. After that the cell shows `…` until a new lookup ends. Minimum `1` |
| `verify_on_drift` | `true` | When a spawn sees an installed harness version that is newer than the probed one and not verified, run the free `ralph worker verify <harness>` in a background process (90 s verify budget, ended after 120 s at most, never `--live`). A pass is recorded quietly. A fail posts one inbox alert per harness and version. While `ralph chat` runs, the same run also starts from a once-per-24-h check of the installed claude, opencode, cursor and agy versions (codex is skipped). `false` turns the background run and the daily check off. See [Version drift](guide/headless-workers.md#version-drift) |
| `shell` | passwd login shell | Shell that starts every headless worker, so rc-file setup reaches it: `"zsh"`, `"bash"` or `"none"` (start the worker directly). Unset uses the passwd login shell, never `$SHELL`; a login shell that is not zsh or bash starts workers directly with a warning. A bad value warns and uses the default. rc output cannot reach the worker pipes. |

```toml
[workers]
pr_provider = "none"
lookup_timeout_ms = 3000
```

A `0` for `cache_secs` or `lookup_timeout_ms`, or an unknown `pr_provider`, `view` or `report_changes`, fails config load. An unknown key is ignored. `/workers` reloads the file on each call, so an edit applies to the next `/workers`; a file that fails to load uses the defaults there. Ticket lookups need a tracker, so they follow `[tickets]`.

### `[mermaid]` - Diagram Rendering

In a terminal that draws images, a fenced `mermaid` code block in replies, worker reports, and `/view` draws as a picture first (`ralph __mermaid --picture`) and falls back to a Unicode text diagram when images are unavailable, rendering fails, or text would shrink below `min_text_ratio`. Text diagrams support flowchart/graph, sequenceDiagram, erDiagram, classDiagram, stateDiagram, stateDiagram-v2, gitGraph, pie, journey, sankey/sankey-beta, packet/packet-beta, timeline, mindmap, quadrantChart, xychart/xychart-beta, gantt, and requirementDiagram. A block or architecture diagram falls back to the source when no picture draws. Rendering runs in a child process (`ralph __mermaid`) that ralph kills on timeout or memory overrun. Any refusal, kill, error, output over 4 MiB, or output wider than the terminal shows the highlighted source (with a full-size PNG link in chat and `ralph view --store`). Piped output keeps the raw source.

mermaid-text can drop a transition label on an edge into a composite state. In a gitGraph it refuses `merge` with `id:`, `tag:` or `type:` and a later `checkout` of a branch declared with `order:`, and it never truncates the branch-name row, so long names make the output too wide; each case shows the source. mermaid-text ignores `switch` and would draw later commits on the wrong branch, so ralph also shows the source for a gitGraph that uses it; `checkout` draws.

For pie, journey, sankey, packet, timeline, mindmap, quadrantChart, xychart, gantt, and requirementDiagram, ralph shows the source when it meets a line it does not know. A pie body holds only quoted slices, so put the title on the `pie` line. A sankey with a doubled quote (`""`) shows the source, because mermaid-text draws the escape as written. mermaid-text drops some lines without an error, so these also show the source: a packet `+N` field, a timeline period without `:` or a continuation line that starts with `:`, and a second mindmap root. A mindmap with `:::` classes or an `::icon(` after node text shows the source too; an `::icon(` line of its own draws without the icon. A quadrantChart point needs a space after the colon (`name: [x, y]`) and takes no `:::` class or `classDef` line. An xychart shows the source unless it has a numeric `y-axis` range that holds every value, at most one `bar` and one `line`, and no `horizontal` header. A gantt shows the source if it uses `excludes` or `includes`, or if the first task of the chart or of a section has no date or `after` start, because mermaid-text ignores calendars and starts such a task today. A requirementDiagram shows the source for an unclosed block or an attribute that mermaid-text drops: attribute names are `id`, `text`, `risk`, and `verifymethod` in a requirement and `type` and `docref` in an element, in lower case.

| Key | Default | Meaning |
| --- | --- | --- |
| `timeout_ms` | `500` | Kill the render child after this many milliseconds |
| `max_rss_mb` | `256` | Kill the child above this resident size (macOS and Linux only; elsewhere only the timeout applies) |
| `max_input_bytes` | `1048576` | Refuse a block with more source bytes, as text and as a picture |
| `max_flowchart_edges` | `50` | Refuse a flowchart/graph, stateDiagram, or stateDiagram-v2 with more arrow tokens |
| `max_class_relations` | `400` | Refuse a classDiagram with more relation tokens (provisional: dense graphs among few classes can exceed the timeout well below 400; the timeout still bounds them) |
| `picture_timeout_ms` | `3000` | Kill a picture child after this many milliseconds; the block then draws as text |

Fixed limits: flowchart, stateDiagram, and stateDiagram-v2 source up to 16 KB; sequenceDiagram up to 20 participants, 64 KB, and 2000 statements; erDiagram up to 64 KB and 2000 statements; gitGraph up to 16 KB, 200 commits (`commit`, `merge` and `cherry-pick` lines), and 20 branches including `main`; pie, journey, sankey, packet, timeline, mindmap, quadrantChart, xychart, gantt, and requirementDiagram up to 16 KB with 512 bytes per line (after trailing `%%` comments are removed); pie up to 30 slices; journey up to 100 tasks; sankey up to 100 flows; packet up to bit 1023 as text and bit 4095 as a `/view` picture; timeline up to 100 periods and 300 events; mindmap up to 200 nodes and 12 levels; quadrantChart up to 20 points; xychart up to 40 values in each series; gantt up to 100 tasks of 3650 days each; requirementDiagram up to 30 blocks and 60 relations. A config that fails to load prints a warning and uses these defaults.

### `[mermaid.style]` - Diagram pictures

Replies, worker reports, `/rerender`, and `/view` draw mermaid blocks as pictures where the terminal shows images (see [viewing: diagrams](guide/viewing.md#diagrams)). This table styles them. Every key is optional; the store `config.toml` overrides the global one per key. A bad value warns at chat start and in `ralph config check`, and uses the default.

| Key | Default | Meaning |
| --- | --- | --- |
| `palette` | `"ui"` | `ui` takes colors from `[theme.ui]` on a fixed dark ground (`#1e2127`, text `#abb2bf`), with node fills and borders tinted by `spinner`; `code` takes them from the agent code theme (background, foreground, scope colors; a theme with no colors uses `dark`); `light` and `dark` are fixed. Any other value warns and uses `ui` |
| `background` | `"theme"` | `theme` fills with the palette `bg`, `transparent` fills nothing, or a `#rrggbb` color |
| `series` | palette | Up to 8 `#rrggbb` colors for chart series and pie slices, in order; missing ones keep the palette |
| `font_family` | `["Arial", "Liberation Sans", "Helvetica Neue", "Helvetica"]` | Label fonts; the first installed one draws. Layout always uses Arial metrics, so Arial-metric fonts come first |
| `font_family_mono` | `["SF Mono", "Menlo", "DejaVu Sans Mono"]` | Monospace fonts |
| `font_size` | `16.0` | Layout font size in pixels; above 0 |
| `padding` | `24.0` | Padding around the diagram in pixels; 0 or more |
| `curve` | `"rounded"` | Flowchart edges: `rounded`, `linear` or `step` |
| `auto_direction` | `true` | Let a wide top-down flowchart switch to left-right |
| `min_text_ratio` | `0.6` | Draw text instead when picture text would be smaller than this share of the cell height; 0 to 1 |

`[mermaid.style.colors]` overrides single palette colors with `#rrggbb`: `bg`, `fg`, `muted`, `line`, `surface`, `surface_alt`, `border`, `accent`, `critical`. An unknown key warns.

`[mermaid.style.config]` passes a bezel-mermaid site config (mermaid config keys, such as `[mermaid.style.config.flowchart] nodeSpacing = 30`). It wins over `curve`; a diagram's own init block or frontmatter wins over both.

```toml
[mermaid.style]
palette = "code"
curve = "linear"

[mermaid.style.colors]
accent = "#d08770"
```

### `[changes]` - `/diff` pager and turn snapshots

`/diff` in chat runs `git diff`. See [slash commands: /diff](slash-commands.md#diff). Chat also snapshots the repo around each turn.

| Key | Default | Meaning |
| --- | --- | --- |
| `pager` | `"git"` | `git`, `delta`, or `hunk`. An unknown string warns once at chat start and uses `git`; the config still loads |
| `diff_args` | `[]` | `git diff` arguments placed before the ones typed after `/diff` |
| `enabled` | `true` | Snapshot the chat's repo at the start and end of each turn. `false` turns it off |

`delta` and `hunk` are one-off `git -c core.pager=...` (`hunk` passes `core.pager=hunk pager` as one argument). ralph sets no environment variables and does not change `core.pager` in git config. With `pager = "git"`, git uses the user's pager.

### `[tour]` - `/tour` writer

Picks the harness and model that write the story for `/tour worker <id>`. See [inspecting: play a tour](guide/inspecting.md#play-a-tour). Every key is an optional string.

| Key | Default | Meaning |
| --- | --- | --- |
| `harness` | `[chat] harness` | Harness that writes the tour: `claude`, `codex`, `agy`, `cursor` or `fx`. Any other harness is refused, `opencode` included |
| `model` | the harness's own setting, below | Model for the writer call |
| `provider` | `[chat.fx] provider` | fx only. Provider for the writer call |
| `effort` | `[chat.fx] effort` | fx only. Effort for the writer call |

With `model` unset, the writer uses the first of these that is set:

| Harness | Model |
| --- | --- |
| `claude` | `[chat.claude] model`, then `[claude] model` |
| `agy` | `[chat.agy] model`, then `[agy] model` |
| `codex` | `[codex] model` |
| `cursor` | `[cursor] model`, then `auto` |
| `fx` | `[chat.fx] model` |

If none is set for `claude`, `agy` or `codex`, ralph passes no model and the harness uses its own default.

`provider` or `effort` with a harness other than `fx` is an error. The `claude` writer is refused when `[claude] config_dir` is set; pick another harness here.

ralph reads this section at each `/tour`, from the global and the store config, so an edit needs no restart. A bad value stops that `/tour` with a message and the chat goes on. `ralph config check` reports unknown keys and bad values here. With `--store`, it checks tour values only after merging the global and store settings. Over `ralph chat --connect`, serve reads its own config, so the `[tour]` section on your machine has no effect.

```toml
[tour]
harness = "claude"
model = "sonnet"
```

### `[usage]` - Usage ledger location

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `ledger` | absolute path | unset (`<config dir>/usage.jsonl`) | File that every usage row is appended to and that `/workers costs`, the chat status bar and `ralph usage` read. A relative path is an error: `ralph config check` reports it and config load fails. A store config can set it per store, and ralph warns once when it does. Chat, the memory nap and workers all follow it; `ralph usage --ledger FILE` wins over it for that one read |

The key is read once per process, so a change needs a restart of a running chat. `RALPH_CONFIG_DIR` still moves `config.toml` and the default ledger together; `ledger` moves only the ledger.

### `[wire.prices]` - `ralph wire ls` price overrides

`ralph wire ls` prices calls from a built-in dated table. The same overrides also drive `/workers costs` in `ralph chat`, where `gpt` and `gemini` model keys are allowed and win over the built-in OpenAI and Gemini rows. A `gemini` override needs `input`, `cache_read` and `output`. A partial `gpt` override fills its missing prices from Anthropic ratios. An override can set `cache_write_30m` and `cache_write_12h`. Without it, the 30m price comes from the provider multiplier when the provider has one. Worker costs use Anthropic ratios, which have no 30m multiplier, so a `gpt` override without `cache_write_30m` leaves codex cache writes out and the USD ends in `+`. See [slash commands: /workers](slash-commands.md#workers). A `[wire.prices."<model prefix>"]` table overrides it for that exact model id, or the same id plus an 8-digit date (`-20261021`). Longest prefix wins. Any `[...]` suffix on the recorded model is ignored. An override applies at every prompt size. A negative price fails config load, so `ralph wire ls` fails. A config that fails to parse fails the same way. See [ralph wire](guide/ralph-wire.md#prices).

```toml
[wire.prices."claude-haiku-5-5"]
input = 0.1
output = 0.5
```

| Key | Default | Meaning |
| --- | --- | --- |
| `input` | required | USD per million uncached input tokens |
| `cache_read` | `input` x provider multiplier | USD per million cache-read tokens |
| `cache_write_5m` | `input` x provider multiplier | USD per million 5-minute cache-write tokens |
| `cache_write_1h` | `input` x provider multiplier | USD per million 1-hour cache-write tokens |
| `cache_write_30m` | `input` x provider multiplier, when the provider has a 30-minute tier | USD per million 30-minute cache-write tokens |
| `cache_write_12h` | `input` x provider multiplier, when the provider has a 12-hour tier | USD per million 12-hour cache-write tokens |
| `output` | `input` x provider multiplier | USD per million output tokens |

Unknown keys are an error. Speed and geography factors from the recorded usage still apply on top.

### `[web]` - `ralph web` fonts and ANSI colours

`ralph web` builds `/tokens.css` from `[theme]` and `[web]`. See [ralph web](guide/ralph-web.md#tokenscss).

```toml
[web]
font = "JetBrains Mono, ui-monospace, monospace"
ansi_dark = [
  "#0c0c0c", "#c50f1f", "#13a10e", "#c19c00", "#0037da", "#881798", "#3a96dd", "#cccccc",
  "#767676", "#e74856", "#16c60c", "#f9f1a5", "#3b78ff", "#b4009e", "#61d6d6", "#f2f2f2",
]
```

| Key | Default | Meaning |
| --- | --- | --- |
| `font` | `"Geist Mono", ui-monospace, Menlo, monospace` | CSS `font-family` list |
| `port` | unset (`0`) | Port for `ralph web` on 127.0.0.1; `0` or unset picks a free port. `--port` overrides it |
| `ansi_dark` | Windows Terminal Campbell | 16 `#rrggbb` entries in ANSI order 0-15, used with a dark colour scheme |
| `ansi_light` | Campbell with slots 0 and 7 swapped, and 8 and 15 swapped | 16 `#rrggbb` entries in ANSI order 0-15, used with a light colour scheme |

Set both tables to match your terminal. Then named colours look the same in the terminal and on the web.

Rules:

- `font` must not be empty.
- `font` may use only letters, digits, space, `,`, `-`, `_` and `.`, plus quoted names with balanced `"` or `'` quotes. For example `"Fira Code", monospace`. Any other character is an error.
- `port` must be an integer from 0 to 65535.
- Each table must have 16 entries.
- Each entry must be `#rrggbb`.

`ralph config check` reports a bad value. `ralph config show` prints each key with its source. A whole array is one row.

### `[serve]` - Serve connection liveness

```toml
[serve]
liveness_timeout_ms = 15000
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `liveness_timeout_ms` | integer | unset (15000) | Milliseconds of silence after which `ralph serve` drops a client, and a `--connect` client drops serve. Pings and heartbeats go every third of it (5 s for the default). Must be above 0 |

`ralph serve` and every `ralph chat --connect` client read this value from their own config. Give them the same value. A shorter value on serve alone drops clients that still ping on the 15 s/5 s default. A change needs a restart of serve and of each client.

## Chat Store

`ralph chat` keeps its store at `./.ralph` in the cwd. The precedence is `chat --store <DIR>`, then `RALPH_CHAT_STORE`, then `./.ralph`; the old default `~/.ralph/chat` is not read unless you pass it; a relative path resolves against the cwd at startup. Parallel chats need separate stores.

## Environment Variables Reference

| Variable | Purpose | Example |
|----------|---------|---------|
| `RALPH_CONFIG_DIR` | Override config directory | `/custom/config` |
| `RALPH_THEME` | Set syntax highlighting theme | `Solarized (dark)` |
| `RALPH_NO_BACKGROUND` | Disable theme backgrounds | `1` |
| `RALPH_CHAT_PERMISSION_MODE` | Permission mode for chat turns | `auto` |
| `RALPH_WORKTREE_DIR` | Directory for worker worktrees; `~` expands, relative paths resolve against the repo root | `.worktrees` |
| `RALPH_CHAT_STORE` | Chat store directory; relative paths resolve against the cwd | `~/chats/a` |
| `RALPH_CHAT_SKILLS` | `:`-separated skill directories for chat | `~/skills/a:~/skills/b` |
| `RALPH_WRAP_WIDTH` | Column cap for chat replies and the prompt area; `0` = terminal width | `80` |

## Troubleshooting

### Finding Your Config Location

If you're unsure where ralph is looking for configuration:

```bash
# Check what paths ralph uses
ralph --version
# Then check the platform-specific path for your OS
```

### Config File Not Loading

1. Verify the file exists at the correct path
2. Check file permissions (must be readable)
3. Validate TOML syntax - even small errors prevent loading:
   ```bash
   # Test TOML validity
   cat ~/.config/ralph/config.toml | python3 -c "import sys, tomllib; tomllib.loads(sys.stdin.read())"
   ```

### Theme Not Applying

1. Verify the theme name matches exactly (run `ralph themes` for the list)
2. For custom themes, ensure the file path is absolute and the file exists
3. Check if a CLI flag or environment variable is overriding your config
