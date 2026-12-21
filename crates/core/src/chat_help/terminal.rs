pub(super) const TERMINAL: &str = r"
## Terminal status

The chat reports its state to the terminal with OSC 7501 (Program Status Protocol), so Rex can show it. The first state that matches wins.

| State | When |
| --- | --- |
| working | `/hold` is active; the message reads `holding <filter>` |
| working | a chat turn is running |
| working | a cell (`!`, `!!` or a `!<runtime>` fence) is running |
| blocked | worker reports are unread at the prompt; Rex shows a question that reads `1 worker report` or `N worker reports` |
| done | the last turn replied and you submitted nothing since |
| idle | anything else, including a nap and background workers with no turn |

- A worker report that arrives during a turn or a cell does not change `working`. A very short cell may never show `working`.
- Reports go only to Rex: `[chat] terminal_status` is on, stdout is a terminal and `REX_BLOCK` is set. `NO_COLOR` does not affect them.
- In a split `--connect` chat only the prompt pane reports, for the turn and for the reports of its thread. The output pane never reports, so an output pane alone shows no state.
- A tmux server that you start from Rex keeps `REX_BLOCK`. A client that you attach to it later from another terminal still gets the reports, and loses the ralph alert at the prompt.
- Inside tmux, set `allow-passthrough on`.
- On exit the chat clears the state. A hard kill (SIGKILL) cannot clear it.

## Terminal title

At start the chat sets the terminal title to `ralph · <name>`. In a thread chat the name reads `<session name> · <thread>`. On exit the chat restores the old title.

- The title is off when stdout is not a terminal or `[chat] terminal_title = false`. `NO_COLOR` does not affect it.
- Inside tmux the title reaches the outer terminal only with `set-titles on`.
- A hard kill (SIGKILL) does not restore the old title, and neither does a crash of the status watcher.
";
