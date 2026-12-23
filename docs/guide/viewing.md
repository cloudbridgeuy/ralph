# Viewing

Show a markdown file, print a reply again, and see images and diagrams in the chat.

```text
/view plan.md
/view --inline plan.md
/rerender 2
```

```bash
ralph view plan.md
```

## View a file

`/view [--inline] <file.md>` renders a local markdown file. It starts no turn and calls no
model; during a turn it waits in the queue. The path can hold spaces, and can be absolute,
`~/` or relative to the working directory. Tab completes directories and `.md` files.

- With `[chat] view = "rex-pane"` and the chat in a Rex pane, ralph prints
  `opened <path> in a new Rex block` and shows the file there with `ralph view`.
- With `"rex-float"`, ralph prints `opened <path> in a floating Rex panel` over 90% of the
  window.
- Outside Rex, or with `--inline` (before or after the path), the file renders in the chat. If
  Rex cannot open the pane, ralph says so and renders inline.
- ralph refuses a missing file, a directory (`/view: <path> is a directory`), a file that is
  not `.md` or `.markdown`, a file over 2 MiB, and a file that is not UTF-8.
- Control characters in the file are removed, so a file cannot change the title or move the
  cursor.
- Relative image paths resolve from the file's own directory.

`ralph view <file.md>` shows a file in a pager, outside the chat; see
[CLI reference: ralph view](../cli-reference.md#ralph-view).

## Print a reply again

`/rerender [N]` prints the Nth-last reply again at the current width, after a dim
`reprint of reply N` line. N is 1 by default, the last reply. It starts no turn and adds
nothing to the chat log. With no reply yet you see `/rerender: no assistant reply yet.`

When the terminal gets narrower than the last reply, ralph prints that reply again at the
new width, after a dim `re-rendered at N cols` line. This happens only at the prompt.
Nothing is erased, and a wider terminal never redraws.

## Paste an image

On macOS, Ctrl-V at the prompt pastes a clipboard image as `[Image #N: <path>]`. The image is
drawn under your message when you send it. The model reads the file from that path.

- With no image on the clipboard you see `No image on the clipboard.`
- An image can be up to 10 MiB: PNG, JPEG, GIF or WebP. On Linux and Windows, type the path
  by hand.
- Workers get the same placeholders and can read the same files.

## Images in replies

Where the terminal shows images (Kitty graphics, also through tmux with
`allow-passthrough on`), a markdown image `![alt](path)` in a reply or in `!` cell output
draws inline. A dim line with the file path follows each image; in a terminal with link
support, a click opens the file.

- URLs stay text. Paths can be absolute, `~/` or relative to the working directory.
- A missing or unsupported file prints `[image: alt (path)]` instead.
- With `NO_COLOR`, or with stdout not a terminal, images print as markdown text.
- Ctrl-L or any clear-screen erases drawn images; they are not drawn again.

## Diagrams

In replies, worker reports, `/rerender`, and `/view`, where the terminal shows images, a
mermaid block draws as a picture first, and falls back to a text diagram when the
terminal has no image support, the picture fails, or the diagram would shrink below
`min_text_ratio`.

When the text diagram does not fit the pane, ralph saves a full-size picture under the
store (or client cache over `--connect`) and prints a dim note with a link, then the
source:
`mermaid: too big for this pane (needs 114 columns, has 46); full size:`

Colors and limits are on [Configuration: `[mermaid]`](../configuration.md#mermaid---diagram-rendering).

## See also

- [Slash commands: /view](../slash-commands.md#view)
- [Slash commands: /rerender](../slash-commands.md#rerender)
- [CLI reference: ralph view](../cli-reference.md#ralph-view)
- [Keys](../keys.md)
- [Configuration: `[chat]`](../configuration.md#chat---persistent-chat)
