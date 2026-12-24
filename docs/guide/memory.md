# Memory

Remember agreeing on a timeout, but not the value? Try `/search timeout` in
the chat. Take the message number from a match and use `/read` to see exactly
what you agreed to.

## What ralph saves

After a completed exchange, ralph appends your message and the reply to
`log.jsonl`. Each entry has a number, a role and a timestamp. Worker reports
sent to the model and [some local commands](session.md#local-command-records)
also become part of the history.

The log and the summaries live in separate files. You can still read the
original words after ralph has summarized them.

## How a nap builds the tree

After a reply, ralph starts a background pass called a **nap**. A model
summarizes long messages first. Short messages can stand on their own.
The nap then combines neighbors in pairs. Two messages get one summary,
two pairs get a summary covering four messages, and so on.

ralph saves these summaries in `tree.jsonl`. Each one covers a range of
message numbers. You can follow a range down through its two halves until
you reach the original messages.

## What Claude sees

When a new Claude process starts, ralph builds a view of the conversation.
Older history fits into summaries. The newest messages that fit the recent
history budget appear word for word.

A running process keeps the conversation. With your next prompt, ralph sends
only the log entries the process has yet to see. A [process reset](session.md#process-reset)
loads a fresh view on the next turn.

## Look up the original

These commands read the store without starting a model turn. The numbers
below are examples. Use the ones from your own chat.

| In the chat | What you get |
| --- | --- |
| `/search timeout` | Messages ranked by how well they match the words. Use quotes for a phrase. |
| `/read 16-40` | The original messages in order. Use a single number for one message. |
| `/zoom 4-7` | The two halves of a block. Zoom in on a single number to see the original text. |
| `/recall timeout` | Matches for a case-insensitive regular expression, newest first. |
| `/rules` | Messages tagged as rules, newest first. Untagged messages do not appear. |

Claude can use the `search`, `read`, `zoom` and `recall` tools. For rules it
can use `search` with the `rule` tag. See [memory commands](../slash-commands.md#memory)
for more examples and [`/read`](../slash-commands.md#read) for paging through a long result.

## What a thread shares

A [thread](threads.md) starts with a view of main up to its **fork point**.
It keeps its own log after that. New messages in main do not automatically
move the fork point.

- [Pull](threads.md#pull-mains-new-messages) moves the fork point to the end of main. The thread keeps its own messages.
- [Merge](threads.md#finish-a-thread-merge) writes the thread’s result to main as one entry and makes the thread read-only.

## Where the store lives

By default, `ralph chat` uses `./.ralph` in the directory where you start it.
Run it there again to continue. To open the same store from a different
directory, pass its path with `--store`. That flag takes precedence over
`RALPH_CHAT_STORE`. In your home directory, you must choose a store explicitly.

## Limits

- A message is not saved if you cancel its turn or the turn fails.
- Summaries lose detail and can be wrong.
- When exact wording matters, the model has to look up the original message. You can check it yourself with `/read`.
- Naps cost tokens. The model uses them to read the input and write each summary.
- Separate stores do not share memory.
- There is no erase command for an individual message in the chat log.
