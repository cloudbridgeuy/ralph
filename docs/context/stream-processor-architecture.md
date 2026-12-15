# Stream Processor Architecture

The `stream_processor` module handles real-time parsing and rendering of Claude CLI's `--output-format stream-json` output. This document covers its internal architecture and patterns.

## Adding a New Tool

When adding support for a new tool:

1. Add a variant to `ToolResultVariant` in `output_block.rs` (core)
2. Fill it in `build_result_block` in `result_handlers.rs` (collect side: file reads go through `Files`)
3. Render it in `render_result` in `render_block.rs` (render side: no I/O)
4. Add a case to `tests/block_parity.rs`

## Chat Memory Tools

The `ralph-chat` tools recall, zoom, search and read print as a query line (`● Recall  /redial/`, `> Recall  /redial/` without a terminal), then a count and at most 3 rows. The pure layout is `crates/core/src/stream/blocks/memory_view.rs`; `crates/ralph/src/render/tool_renderers/memory.rs` paints it.

- The query line prints before the result is known, so the count is on the first result line.
- They use the `Default` variants, so the serve protocol does not change. The call's `key_argument` is the readable query. The result's `tool_name` is the tool name, one separator, then the query: a space, or a tab when the result is not directly below its call or other calls still run. The tab makes the count line repeat the query.
- Text that does not parse prints its first 3 lines.

## Worker views

`ralph-chat` `spawn_worker` and `close_worker` calls use typed worker blocks. They retain validated identity, safe previews and matched results. Invalid calls omit raw arguments. The renderer fits each header and up to four detail rows to the display width, preserving the first rows and a trailing suffix with an ellipsis when needed. Results keep the error flag and original text in the wire block. Pipes suppress tools.

## Catalog and shell views

`mcptools call_tool` keeps the validated target, permission flags, sanitized summary and matched result in typed blocks. Raw input arguments are omitted. Invalid targets use the default view without a key argument. Results retain their target and raw content. The terminal preview removes controls and clips output to three lines of 200 characters each. The agy `run_command` call uses the shell frame and Bash result view. Pipes suppress tools. `/rerender` stays text only.

## In-turn Subagents

Claude `Agent`/`Task` and Agy `invoke_subagent`/`send_message` invocations classify in `crates/core/src/stream/blocks/subagent.rs` into typed `ToolInvocationVariant::Subagent` and `ToolResultVariant::Subagent` blocks (`SubagentName`, `ModelName`, `LaunchMode`). Claude nested events with `parent_tool_use_id` parse into `StreamEvent::SubagentAssistant` and `StreamEvent::SubagentUser`, rolling nested tool calls into `Completed { nested_tools }` while suppressing nested prose from the main transcript and `log.jsonl`. `crates/ralph/src/render/tool_renderers/subagent.rs` paints them with `theme.tools.accent` (`◈ subagent ...`, `✓ subagent ... · done (N tools)`, `◈ subagent ... · launched`, `✗ subagent ... · failed`), keeping them distinct from `/workers`.

## find_tools View

`mcp__mcptools__find_tools` prints as its task or domain with `k:N` and `namesOnly` when set, then a count and at most 5 rows of name, score (ranked only) and the first sentence of the tool summary. A fallback detail prints as one dim line. Declarations never print. `crates/core/src/stream/blocks/find_tools.rs` parses the result into `ToolResultVariant::FindTools`; `crates/ralph/src/render/tool_renderers/results/find_tools.rs` paints it. An error, plain text or unknown shape keeps the default view.

Markdown links are scanned before fitting. Ordinary output shows `label ↗ url`. In Rex mode, checked `http://`, `https://`, `file://` destinations and absolute local paths show `label ↗`, with fragments kept. The destination takes no columns. After wrapping and table fitting, each linked row or cell gets a balanced OSC 8 opener and closer before padding and borders. Unsupported or unsafe destinations stay visible. The same scan handles plain prose and startup prompts. Images, escaped links, inline code and fenced code keep their existing behavior. The [client gate](ralph-chat.md) selects the mode before layout.

## Code Frames

On a terminal, code fences, diff fences, `Edit` and `NotebookEdit` result diffs, multi-line Bash calls and `mcptools execute` scripts of any length print as frames, not as fence lines. Pipes and chat with `NO_COLOR` keep the raw ```` ``` ```` text, and the stored text never changes.

- Look: a rule that carries the language (`── rust ───`) or the file path, one blank row above and below the body, and a 2 column left margin. Tabs print as 4 spaces. A fence or diff frame has at least one blank row above it when text or another frame comes first in the same reply, and none when it opens the reply; a turn rule starts a new reply. `Spacing` adds the row for printed replies, reprints and `/view`. Tool call frames get no added row.
- Shading: the fill is the syntax theme background moved 8% toward the theme foreground, and the rule colour is 40%. The fill is painted behind every character (highlighting sets the foreground only) and `ESC[K` fills the rest of the row. With `[theme] no_background` or a theme without both colours, there is no fill: a dim rule or the file ink, the margin, and a closing rule.
- Width: the rule spans the terminal width. `render_markdown_with` measures it again at each call, so `/view`, `/rerender` and the resize redraw use the current width. Shell layout and mermaid diagrams get the width minus the margin.
- Limits: a long line soft wraps and its next row has no margin; mouse selection includes the margin and the expanded tabs. The rule ignores `wrap_width`, and the resize redraw compares against the capped width, so with a cap a frame can wrap without a redraw.
- Pure layout is `ralph_core::code_frame`; the shell is `crates/ralph/src/render/code_frame.rs`.

## Turn Events

`Pump` (`crates/ralph_server/src/subprocess/spinner.rs`) collects with a `StreamCollector` and does not render or print. The client sets `SpinnerSubprocessConfig::show_tools` and `terminated`; `DiskFiles` (`crates/ralph_server/src/disk_files.rs`) is the `Files` impl backed by the filesystem. It emits `ralph_core::turn_event::TurnEvent`s to the `TurnSink` in `SpinnerSubprocessConfig::sink`; `ralph_server::chat::turn::Turn` emits to the same sink.

| Event | Sent when | `TerminalSink` does |
| --- | --- | --- |
| `Busy(Wait)` | a shown pump starts; Turn waits for the session lock or a nap | starts a spinner on a fresh clock |
| `Resume(Wait)` | a subagent spawns, or output stops for `DEFAULT_GAP_THRESHOLD_MS` (`Wait::after_gap`: `Subagent` with an active subagent, `Tool` with a pending tool, else `Thinking`; ticked in both Claude `Pump::step` and `AgySession::drive`) | restarts the spinner on the same clock |
| `Idle` | before output, on pause, at finish, on drop | stops the spinner and clears its line |
| `Blocks(Vec<OutputBlock>)` | the collector yields blocks (also at finish) | its `BlockRenderer` renders them; writes the text to stdout through the gate |
| `Stderr(String)` | a shown pump reads a child stderr line | writes it to stderr through the gate |
| `Rule`, `Warning(String)` | Turn draws a rule or warns | writes the themed rule at the chat width, or a warning line on stderr |

### Partial Messages

The Claude chat slot always passes `--include-partial-messages`; `ralph ask` passes it only when stdout is a terminal (`with_partial_messages` in `crates/ralph_server/src/invoke.rs`). Workers and the nap, tag and memory commands do not.

- The first main-agent `stream_event` line turns on partial mode in `StreamCollector` (`crates/core/src/stream/blocks/collector/partial.rs`). From then on, reply text on screen comes from the deltas, cut by `BlockCutter` at block ends. A long list or paragraph stays whole.
- The stored output still comes only from `assistant` lines, so it is the same with and without deltas. An `assistant` line confirms the text: only pieces not yet on screen print.
- A dropped connection starts the reply again under a new message id. Equal pieces do not print again. At the first different piece, or when the reply is shorter, the collector yields `LiveOutput::Restarted`, `Pump` sends a `Warning`, and the new reply prints from its start.
- At the end of a run, held text prints. Text on screen that no `assistant` line confirmed goes into the stored output only when the exit code is not 0, and `retry_on_outage` then reads it for outage words.
- Known limit: two lone backticks in separate paragraphs no longer hide a link between them.

A silent pump (pings, the memory curator) emits nothing. The spinner thread still writes stdout directly, past the gate. Pump keeps the `OutputGate` only for the hold-panel pause and settle handshake: it emits `Idle`, then settles. `Blocks` carries data; only the sink renders it.

## Pills and marks

With `[chat] emphasis = true`, the model's `[[Word]]` or `[[Word detail]]` (any length inside) draws as a coloured pill. `render/pill.rs` holds the word table (`PILL_WORDS`, with word, synonyms and tone) and the pure `mark_pills`. `render/marker.rs` holds link markers and pill and mark markers, which are private use code points so that real bidi controls in text survive. Markers take no columns when wrapping. The order in prose is `scan_links`, then `mark_pills`, then fit visible text. `paint_links` swaps the markers for ANSI afterwards, using the five `pill_*` palette keys ([Palette](../configuration.md)). Code spans, tables, headings, escaped brackets and link labels are skipped and stay literal. A pill detail may hold a diffstat or a memory ref, but not `*`, `_` or a backtick.

With `emphasis_round` on (and emphasis active), `mark_pills` takes a `PillStyle` and writes the round sequence: tone marker, left cap U+E0B6, `PILL_BODY`, the padded text, `PILL_END`, right cap U+E0B4, `MARK_END`. The caps are real visible characters, so wrap counts each as one column, and no break can fall inside the pill. `paint_links` tracks the last tone in its single pass. A tone marker followed by the left cap paints only the foreground, in the pill background colour, so the cap sits on the default background. `PILL_BODY` paints the usual bold, background and contrast foreground. `PILL_END` resets, then paints the right cap in the tone colour, and `MARK_END` resets it. Square pills (the default) write the same bytes as before. Pills in blockquotes stay round: the quote style sets no background, so the caps match.

With `emphasis_icons` on (and emphasis active), `push_pill` writes a Nerd Font icon in the pill body: NBSP, icon, NBSP, the words, NBSP. `render/pill_glyph.rs` holds the table, keyed by the canonical `PILL_WORDS` word: Done U+F00C, Failed U+F00D, Warning U+F071, Note U+F05A, Question U+F059, Decision U+F0E3, Next U+F061. All are Font Awesome codepoints (U+F000 to U+F2FF). The icon is a visible character of width 1, so wrap counts it as one column; the second NBSP guards fonts that draw it two cells wide. The pill stays unbreakable (NBSP only). The icon takes the body style. Icons work with round on or off. In a non-Mono Nerd Font the icon may overflow its cell and clip the next column. Icons off writes the same bytes as before.

`ThemeConfig::from_config_and_env` sets the flag through `emphasis_active`, which sees the config flag and `NO_COLOR` only, and builds the `PillStyle` with `PillStyle::resolve`, which clears `round` and `icons` when emphasis is inactive. With emphasis inactive no pill is marked, so the raw `[[Word]]` bytes pass through unchanged whatever the two flags say. The terminal check is `ctx.terminal` at render time. Pills apply to chat live turns only; `ralph ask` never draws pills. Saved text and `ralph chat history` keep the raw `[[Word]]`. `/rerender`, `/view`, inbox reports and thread views do not draw pills today. The pill rule is added by `load_custom_prompt` with a separate gate: the flag, stdout is a terminal and `NO_COLOR` is unset. It appends the rule built from `PILL_WORDS` by `pill_prompt_rule` to the system prompt.
