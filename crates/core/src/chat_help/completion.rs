pub(super) const COMPLETION: &str = r"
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
";
