# Keys

Generated from the `/help` table by `cargo xtask docs`. Edit the table, not this page.

`/help keys` prints these tables in the chat.

## Keys at the prompt

| Key | What it does |
| --- | --- |
| Enter | send the message |
| Alt-Enter, Ctrl-J | insert a newline |
| Ctrl-G | edit the draft in [chat] editor, $VISUAL, $EDITOR or vi |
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
| Ctrl-G | edit the queue draft in [chat] editor, $VISUAL, $EDITOR or vi; the turn keeps running |
| Ctrl-V | off here: no image paste |

## Keys during /hold

| Key | What it does |
| --- | --- |
| Ctrl-Q, Ctrl-D, Ctrl-C | leave the hold and return to the prompt; Ctrl-C does not quit the chat |
