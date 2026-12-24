# Keys

Generated from the `/help` table by `cargo xtask docs`. Edit the table, not this page.

`/help keys` prints these tables in the chat.

## Keys at the prompt

| Key | What it does |
| --- | --- |
| Enter | send the message |
| Alt-Enter, Ctrl-J | insert a newline |
| Ctrl-G | edit the draft in [chat] editor, $VISUAL or $EDITOR ([chat] open_editor is for checkouts) |
| Ctrl-V | paste a clipboard image as [Image #N: path] |
| Ctrl-Q | stash the draft and clear the prompt; the draft comes back after the next submit |
| Esc Esc | clear the whole draft (emacs mode) |
| Suggested reply | the prompt can start filled with a reply the model suggests; Enter sends it; Ctrl-U clears it (Esc Esc too in emacs mode) |
| Ctrl-Z, Ctrl-O | undo, redo |
| Tab, Shift-Tab | complete / command names, subcommands, flags, fixed values, worker ids and thread names; after /hold , complete the word under the cursor from this chat's worker ids, watch:\<name> and schedule:\<id>; after /view , complete the path from directories and .md or .markdown files; on a word starting with ., .., /, \~ or $HOME, complete the path from the working dir, the root or the home dir; Tab opens the menu and moves on, Shift-Tab moves back, Enter takes the pick |
| Up, Down, Ctrl-R | browse and search the message history |
| Ctrl-C | quit ralph chat, also with text in the draft |
| Ctrl-D | quit ralph chat on an empty draft; else delete the character under the cursor |

## Keys with [chat] edit_mode = "vi"

| Key | What it does |
| --- | --- |
| Esc | leave insert mode; the footer shows NORMAL |
| Ctrl-U | clear the whole draft (insert and normal mode) |
| Alt-Enter, Ctrl-J, Ctrl-V, Ctrl-O, Ctrl-Q, Tab, Shift-Tab | insert mode only; normal mode adds just Ctrl-G and Ctrl-U |

## Keys during a turn

| Key | What it does |
| --- | --- |
| Ctrl-C | cancel the turn; the message comes back as the draft |
| Ctrl-Q | open the queue editor; the turn keeps running, its output is held |
| Any text | open the queue editor seeded with the text; other keys are dropped |

## Keys in the queue editor

| Key | What it does |
| --- | --- |
| Enter | add the text as a queue entry and close the editor |
| Ctrl-Q | back out: add the draft and hold the queue for the next prompt |
| Ctrl-D | on an empty draft close the editor and add nothing; else delete the character under the cursor |
| Ctrl-C | on a non-empty draft clear it, the turn keeps running; on an empty draft cancel the turn and hold the queue |
| Ctrl-G | edit the queue draft in [chat] editor, $VISUAL or $EDITOR ([chat] open_editor is for checkouts). The turn keeps running |
| Ctrl-V | off here: no image paste |

## Keys during /hold

| Key | What it does |
| --- | --- |
| Ctrl-Q, Ctrl-D, Ctrl-C | leave the hold and return to the prompt; Ctrl-C does not quit the chat |

## Tab completion

Tab on a line that starts with `/` completes command words.

| After | Tab offers |
| --- | --- |
| a first word that starts with `/` | command names |
| `/thread` | subcommands; `main` and `close` only inside a thread |
| `/thread ls` | `--merged` |
| `/thread close` | `--merge` or `--drop`, inside a thread only |
| `/thread switch` | open threads except the current one |
| `/thread pull`, `park`, `drop`, `merge` | open threads, in main only |
| `/thread open <name>` | `--auto-merge` or `--auto-drop`, and `--model`; also before the name once `-` is typed |
| `/thread open ... --model` | `sonnet`, `opus`, `haiku` |
| `/thread merge <name>` | `--view` |
| `/inbox`, `/watch`, `/schedule`, `/stage`, `/send-it` | their subcommands |
| `/inbox drop` | unread report position numbers from `/inbox list` and `--all` |
| `/watch start` | `--persistent` |
| `/stage add` | `decision`, `owed`, `followup` |
| `/diff` | `now`, `worker`, `last`, `ago` |
| `/diff worker` | worker ids, then `last` and `ago` |
| `/workers` | `costs` and worker ids |
| `/workers costs` | views and windows |
| `/answer`, `/open` | this thread's live worker ids, excluding malformed ids |
| `/read <id>` | `raw`, `summary`, `--cursor` |
| `/search <words>`, `/rules` | `--cursor` |
| `/hold`, for each argument | this chat's worker ids, `watch:<name>` for active watches and `schedule:<id>` for armed and running schedules, without the targets already on the line |
| `/nudge`, the id word | this chat's worker ids |
| `/view`, `/view --inline` | directories and `.md` or `.markdown` files; dot entries only after a typed `.` |

- Command names, subcommands, flags and fixed values get a trailing space, unless whitespace already follows the cursor. Worker ids and thread names get none.
- With no match, path completion applies. With nothing to complete, the menu reads `NO RECORDS FOUND`.
- Not completed: watch, schedule and stage item ids, send-it template names, names after `revive`, cursor values, `claude-*` model ids and the `--rebase` alias of `--view`.
- Tab completion works in local chat, in `ralph chat --connect` and in the `--prompt` pane. The queue editor has no completion.

## Path completion

Tab on a word starting with `.`, `..`, `/`, `~` or `$HOME` completes the path from the working dir, the root or the home dir. The home dir comes from the OS user database, never from the `HOME` variable. The typed prefix is kept. Hidden entries show only after a typed `.`. Directories end in `/`. Names with spaces insert as `\ `. Ralph reads up to 5000 entries and shows up to 200. A first word that starts with `/` and has no second `/` is a slash command, not a path. `~user` forms do not complete.
