---
name: verify
description: Check a ralph development ticket across a native PTY reconnect with the local stub at $0.
---

# Verify a ralph change

Work from the root of your own worktree. Use the test below. Never start an
installed ralph, a real harness or another worker. The network is open. Stop at
the first FAIL, unexpected call, sign of real model use or cost above zero.
Preserve the failure and do cleanup only. Never retry to get a pass.

## Add the ticket steps

Map each acceptance criterion to an action and an observable result. In
[reconnect](../../crates/ralph/tests/serve_connect/verify.rs), add temporary
Rust steps before the cut, after reconnect or after the reply. Save the original
file first. Use synthetic inputs. Avoid COSTLY, shell cells and external tools.
Keep the base assertions and cost gates. Call `check_turn(&f)` after each
additional action. Mark criteria that need a real model or cannot fit this
one-turn check NOT-TESTED and explain why.
Naps and tagging are off, so tickets about either are NOT-TESTED here.

For example, check that /workers after reconnect shows no workers and starts
no extra turn. Insert this before the chat status check, after the reply.

```rust
f.enter(&pty, "/workers", "No live workers.");
assert_eq!(f.turn_count(), 1);
check_turn(&f);
```

## Run once

Set a 600 s limit in the command runner. Require exactly one test and one pass.

```sh
cargo test -p ralph --test serve_connect -- --exact typing::verify::reconnect --nocapture
```

[Fixture](../../crates/ralph/tests/serve_connect.rs) installs STUB as bin/claude
in a short temporary directory with its own home, config, repo and store. The test
checks the child search path before starting `serve --store`. It attaches
`chat --connect` in a PTY through the [relay](../../crates/ralph/tests/serve_connect/typing.rs).
HOLDTURN waits in the stub. The test cuts the streams, waits for a new link
and fresh `reconnected`, then releases the turn. Require one STUBREPLY-ZK9Q
since the cut and one HOLDTURN in turns.log.

## Return the evidence

Use the printed `evidence=` directory for this run. Save your temporary diff
there as ticket.patch, then remove only your additions even on failure. If the
test failed before printing a path, retain the diff and error in a fresh temp
directory. Preserve other edits. Never commit the temporary steps.

Require all four observations in cost.txt and the final PASS $0 together.

- The executable bin/claude matches STUB byte for byte.
- calls.log has one stream-json chat and only optional --version probes.
- The fixture bin, /usr/bin and /bin contain no other harness CLI.
- The fixture config/usage.jsonl is absent or empty. Any content fails.
  Never inspect the person's ledger. Missing usage alone proves nothing.

In steps.md list each base and ticket step, expected result, observation with
file or byte offset, and PASS, FAIL or NOT-TESTED. Mark later steps NOT-TESTED
after a failure. Return that file, screen.txt, raw screen.ansi, run.txt,
cost.txt, calls.log, turns.log, serve.err and ticket.patch before target cleanup.
Do not claim ticket success with missing coverage.

Drop normally cleans up. A killed run can leave sockets under the account home.
Match run.txt's store key, serve PID and listening path against serve.err and
`~/.ralph/run/serve-<key>/serve.sock`. A flat `<key>-<pid>.sock` can also remain.
Report leftovers. Never delete directories, sweep by prefix or kill by name.
