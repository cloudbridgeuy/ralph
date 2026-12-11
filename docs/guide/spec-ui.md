# Spec UI

Render structured `json-render` cards, metrics, tables, progress bars, sparklines and callouts
from fenced `spec` blocks in the terminal and via `ralph web`.

```bash
ralph view report.md
```

## How it works

A fenced `spec` block accepts either a single flat JSON object (`{root, elements, state}`) or
an RFC 6902 JSONL patch stream (`add`, `replace`, `remove`). `ralph` parses and resolves the
tree with strict bounds (256 KiB input, 128 elements, depth 12, 200 repeat items, 512 resolved
nodes) into a closed 10-component catalog and a closed 6-tone palette (`ok`, `bad`, `warn`,
`info`, `accent`, `neutral`).

- In the terminal (`ralph chat`, `/view`, `ralph view`), valid `spec` blocks draw rounded ANSI
  cards clamped to the pane width. Wide tables shrink via `table_fit` or switch to stacked
  records. Invalid specs fall back to a syntax-highlighted code frame.
- In `ralph web`, `POST /api/render` accepts `{"spec": "..."}` alongside `{"markdown": "..."}`
  under the 256 KiB body cap, returning escaped, token-styled HTML (`var(--r-*)` only; no inline
  styles or raw hex colours). Invalid specs return `400 {"error":"bad request"}`.

## Enabling in chat

By default `ralph chat` adds zero `spec` prompt tokens and leaves `spec` fences as code frames in chat replies (while standalone `ralph view`, `/view`, and `ralph web` always render them). To opt in for chat sessions—globally or per store—set:

```toml
[chat.capabilities]
spec_ui = true
```

When enabled, `ralph` renders `spec` blocks in chat replies and adds a 1-line hint to the chat system prompt directing the model to call `help` with topic `spec` for the closed catalog and schema.

## Opt-in catalog skill

`ralph` bundles zero skills by default. To teach a chat session how to emit `spec` blocks, drop
the snippet below into a skill directory as `SKILL.md` and enable it with `--skill` or
`[chat] skills` in [Configuration](../configuration.md).

```markdown
---
name: ralph-spec-ui
description: Emit structured terminal and web UI cards inside fenced spec blocks.
---
Emit a fenced `spec` block containing flat JSON `{root, elements, state}` or RFC 6902 JSONL
patches (`add`, `replace`, `remove`).

Caps: 256 KiB input, 128 elements, depth 12, repeat 200, 512 resolved nodes.
Tones (closed set; never raw hex): `ok`, `bad`, `warn`, `info`, `accent`, `neutral`.
Expressions: `{"$state":"/p"}`, `{"$item":"/p"}`, `{"$index":true}`, `{"$template":"${/p}"}`.
Element fields: `type`, `props`, `children: []`, optional `visible` (`eq`/`neq`/`not`/`$and`/`$or`),
optional `repeat: {"statePath":"/arr"}`.

Components (strict props; unknown fields fail):
- `Card`: `{title, subtitle?, tone?}` (container)
- `Stack`: `{gap?}` (vertical container)
- `Row`: `{gap?, justify?: "start"|"between"|"end"}` (horizontal container)
- `KeyValue`: `{label, value, tone?}`
- `Pill`: `{label, tone?}`
- `Table`: `{columns: string[], rows: (string|{text, tone?})[][], alignRight?: number[], colWeights?: number[]}`
- `ProgressBar`: `{label, value, max?: 100, detail?, tone?}`
- `Spark`: `{label, values: number[], unit?, tone?}`
- `Callout`: `{title, body, tone?}`
- `Prose`: `{text, muted?}`

Example:
{"op":"add","path":"/root","value":"c"}
{"op":"add","path":"/state","value":{"n":"3 / 4"}}
{"op":"add","path":"/elements/c","value":{"type":"Card","props":{"title":"Status","tone":"ok"},"children":["r"]}}
{"op":"add","path":"/elements/r","value":{"type":"Row","props":{},"children":["k","p"]}}
{"op":"add","path":"/elements/k","value":{"type":"KeyValue","props":{"label":"Done","value":{"$state":"/n"},"tone":"ok"},"children":[]}}
{"op":"add","path":"/elements/p","value":{"type":"Pill","props":{"label":"CI green","tone":"ok"},"children":[]}}
```

## See also

- [Viewing](viewing.md)
- [ralph web](ralph-web.md)
- [Configuration](../configuration.md)
