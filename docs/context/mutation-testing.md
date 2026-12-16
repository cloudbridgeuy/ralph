# Mutation testing

ralph uses [cargo-mutants](https://mutants.rs/) to check that the unit tests of pure logic actually assert behaviour. Phase 1 covers pure `ralph_core` modules; phase 2 adds selected pure `ralph` modules. Full runs are local and manual; no CI job runs mutation tests (see [CI status](#ci-status)).

## Setup

```sh
cargo install cargo-mutants --version 27.1.0 --locked
```

The version is pinned. cargo-mutants 27.1.0 requires Rust 1.88, below the workspace toolchain 1.95.0. Output goes to `mutants.out/` and `mutants.out.old/`, both ignored by git.

## Commands

Plain `cargo mutants` is the entry point. There is no xtask wrapper, and lint and hooks do not run it.

```sh
# Full runs (local/manual only)
cargo mutants -p ralph_core -j 2 --build-timeout 300
cargo mutants -p ralph -j 2 --build-timeout 300
```

`-j 2` means two mutation workers, each with its own scratch copy, not two test threads.

Extras:

```sh
cargo mutants --list-files                  # files in scope
cargo mutants --list                        # every mutant, no build
cargo mutants --in-diff changes.diff -p ralph_core -j 2 --build-timeout 300
cargo mutants --shard 1/10 -p ralph_core -j 2 --build-timeout 300
```

`-f <file>` does not narrow the run when the config sets `examine_globs`: with cargo-mutants 27.1.0 it ran all 1,638 core mutants. Use `-F '^<path>:'` for a targeted file run.

`--in-diff` mutates only lines touched by a diff, intersected with the configured scope. `--shard k/n` runs a deterministic slice, which is useful to sample timings or split a full run across sessions.

## Scope

`.cargo/mutants.toml` is an allow-list. New files stay out until someone adds them, so shell code is never mutated by accident.

`render/wrap.rs` is pure except `cap_wrap_width` and `wrap_width`, which read and write a global `OnceLock`. Their three mutants are excluded by name. `render/text.rs`, `diff_highlight.rs` and the rest of the stream processor stay out because they read the terminal, spawn tools or touch the filesystem.

`wire/**` is not in the design's list. It was added in GUZ-617 because a grep found no filesystem, process, environment or clock calls in it.

Open: the `worker.rs` children `kind`, `markers`, `ownership` and `files` have not been judged pure or impure. The ACP and HTTP children stay out on purpose.

`additional_cargo_test_args = ["--all-targets"]` runs library and binary unit tests and skips doctests; normal test CI still runs doctests. `ralph_core` does not depend on the patched `vendor/reedline`; `ralph` does. `vendor/**` is only kept out of mutation, so scratch builds still contain it and build.

## Timeouts and baseline

Local runs always run the baseline (unmutated build and tests) first. The config sets no fixed seconds:

- Test limit: `max(30 s, 5 × baseline test time)` (`minimum_test_timeout = 30.0`, `timeout_multiplier = 5.0`).
- Build limit: 300 s, passed as `--build-timeout 300`.

A hung baseline test is not covered by these limits; interrupt it by hand. Never combine `--baseline skip` with the multiplier, since the multiplier then has no baseline to scale.

## CI status

There are no CI mutation runs. GUZ-620 (advisory PR-diff mutation CI with a hard 45-second cap) was cancelled. Mutation runs stay local and manual, run from time to time with the commands above. The GUZ-617 measurements below showed that useful feedback did not fit the 45-second budget.

## Results

Evidence: [GUZ-617 measurements](https://linear.app/guzmonne/issue/GUZ-617/measure-mutation-cost-and-add-cargo-mutants-configuration#comment-db49f189) and the [GUZ-620 hold](https://linear.app/guzmonne/issue/GUZ-620/add-advisory-pr-diff-mutation-ci-with-a-hard-45-second-cap#comment-92ea2e13), before GUZ-620 was cancelled.

Measured, Apple M2 Pro (12 cores, 32 GiB), Rust 1.95.0, cargo-mutants 27.1.0, warm `~/.cargo` registry; "cold" means an empty target dir:

| Item | Value | Notes |
| --- | --- | --- |
| Scope at d3bfae5 | 41 files, 1,642 mutants | `--list-files`, `--list` |
| Enumeration | 0.35–0.39 s | SHA 3f2a4e5 |
| Per mutant (n=110, `--shard 1/10`) | median 5.69 s, p95 6.85 s, max 32.2 s | build 2.30/3.09 s, test 3.39/3.65 s |
| Sample outcomes | 92 caught, 7 missed, 9 unviable, 2 timeouts | 6 min wall |
| 6-mutant diff, cold, with baseline, `-j 2` | 42.5 s | baseline 11.6 s build + 3.5 s test |
| 6-mutant diff, warm, `--copy-target --baseline skip`, `-j 2` | 27.1 s | first build per worker 11 s |
| 6-mutant diff, warm, `--in-place --baseline skip`, `-j 1` | 32.1 s | |
| Cold `cargo test -p ralph_core --no-run` | 10.1 s | target 243 MB |

The per-mutant and diff rows were measured at SHA 3f2a4e5, before `wire/**` joined the scope (24 files, 1,100 mutants then).

Estimates, not measured:

| Item | Value |
| --- | --- |
| CI setup + first build (ubuntu-24.04, 4 vCPU) | 30–45 s before the first mutant |
| CI cost per mutant per worker | 8–12 s |

First full local core run (GUZ-618):

| Item | Value |
| --- | --- |
| SHA | 0c0085b |
| Command | `cargo mutants -p ralph_core -j 2 --build-timeout 300`, with baseline |
| Machine | Apple M2 Pro, 12 cores, 32 GiB; Rust 1.95.0; cargo-mutants 27.1.0 |
| Baseline build / test | 10.95 s / 3.29 s (test limit is the 30 s minimum) |
| Wall time | 83 min (4,951 s) |
| Per mutant (n=1,642) | median 5.59 s, p95 6.53 s, max 36.1 s |
| Caught / missed / unviable / timeouts | 1,357 / 90 / 152 / 43 |

After GUZ-618:

| Item | Value |
| --- | --- |
| Killed by new unit tests | 58 missed mutants |
| Targeted rerun, wire lines | 68 mutants: 67 caught, 1 equivalent |
| Targeted rerun, other lines | 70 mutants: 67 caught, 1 unviable, 2 timeouts |
| Deleted condition | `shell_format.rs:234` `\|\| open_group` was redundant |
| Rerun `-F 'shell_format\.rs:234:'` | 18 mutants: 18 caught |
| Excluded equivalents | 5 |
| Deferred | 26 `shell_format.rs` survivors, killed in [GUZ-811](https://linear.app/guzmonne/issue/GUZ-811) |
| Targeted rerun, cache tier `Display` and call sites | 32 mutants: 32 caught |
| Scope after | 1,623 mutants |

At a49420f the core scope is 1,627 mutants.

After GUZ-811:

| Item | Value |
| --- | --- |
| SHA | fd69fb5 |
| Command | `cargo mutants -p ralph_core -j 2 --build-timeout 300 -F '^crates/core/src/shell_format\.rs:'` |
| Before | 285 mutants listed (271 `shell_format.rs` + 14 struct "delete field" mutants from other files the regex does not filter), 16 min |
| Before, results | 26 missed / 246 caught / 3 unviable / 10 timeouts |
| Killed by new unit tests | 26 missed mutants |
| Deleted condition | `shell_format.rs` `prev != Sep::Semi` in the Do/Then and Else arms was always false |
| After, results | 281 mutants, 16 min: 268 caught / 0 missed / 3 unviable / 10 timeouts |

First full local ralph run (GUZ-619):

| Item | Value |
| --- | --- |
| SHA | a49420f, with the phase-2 scope |
| Command | `cargo mutants -p ralph -j 2 --build-timeout 300`, with baseline |
| Machine | Apple M2 Pro, 12 cores, 32 GiB; Rust 1.95.0; cargo-mutants 27.1.0 |
| Scope | 11 files, 339 mutants (3 global-state mutants excluded) |
| Baseline build / test | 20 s / 2 s (test limit is the 30 s minimum) |
| Wall time | 15 min (920 s) |
| Per mutant (n=339) | median 4.91 s, p95 6.19 s, max 33.1 s |
| Caught / missed / unviable / timeouts | 227 / 74 / 31 / 7 |

After GUZ-619:

| Item | Value |
| --- | --- |
| Killed by new unit tests | 74 missed mutants |
| Targeted rerun, survivor lines (`-F`) | 82 mutants: 75 caught, 7 timeouts |
| Excluded equivalents | 0 |
| Scope after | 339 ralph mutants; 1,966 in total |

After GUZ-1006:

| Item | Value |
| --- | --- |
| SHA | 4ef1e8f (eb786fd before the rebase), with `worker/verify.rs` added |
| Command | `cargo mutants -p ralph_core -F '^crates/core/src/worker/verify\.rs:' -j 2 --build-timeout 300` |
| Listed | 70 mutants: 49 in `worker/verify.rs` + 21 struct "delete field" mutants from other files the regex does not filter, 4 min |
| `worker/verify.rs` results | 39 caught / 0 missed / 10 unviable / 0 timeouts |
| Other 21 | 21 caught |
| Excluded equivalents | 0 |

Full runs for GUZ-1374 (Apple M1 Max, cargo-mutants 27.1.0):

| SHA | Package | Mutants | Caught / missed / unviable / timeouts | Wall time |
| --- | --- | --- | --- | --- |
| 434c8e07 | `ralph_core` | 2,864 | 2,417 / 53 / 330 / 64 | 3 h 01 min |
| 434c8e07 | `ralph` | 390 | 348 / 0 / 35 / 7 | 22 min |
| 9311432e | `ralph_core` | 2,874 | 2,429 / 49 / 332 / 64 | 10,545 s |
| 9311432e | `ralph` | 390 | 348 / 0 / 35 / 7 | 1,329 s |

After GUZ-1376:

| Item | Value |
| --- | --- |
| SHA | before 6653e9b7, after 48799c73, rerun c8ccfe6e |
| Command | `cargo mutants -p ralph_core -j 2 --build-timeout 300 -F '<survivor lines>'` |
| Open survivors | 37 of 53: 9 were gone after rewrites, 7 were already settled |
| Before | 84 mutants (37 survivors + 47 "delete field"), 17 min: 40 missed / 44 caught; all 37 survivors missed |
| After | 110 mutants (35 + 28 `kitty/grid.rs` + 47), 30 min: 90 caught / 9 missed / 10 unviable / 1 timeout |
| After, full disk | 7 survivor rows got no valid result: 6 builds failed and 1 test run timed out |
| Rerun | 82 mutants (those 7 + 28 `kitty/grid.rs` + 47), 18 min: 78 caught / 3 missed / 1 unviable / 0 timeouts |
| Killed by new unit tests | 35 survivors and 6 `kitty/grid.rs` mutants |
| Deleted condition | `mermaid_fit.rs` `cell_h > 0.0` was redundant |
| Excluded equivalents | 1, `schedule.rs:114:60` |
| Still missed | 3 "delete field" mutants: `late` in `begin_run`, `ticket` in `LedgerRow::with_ticket`, `per_thread_usage` in `LedgerRow::with_per_thread_usage` |
| Scope after | 4,275 mutants in total |

## Survivors

After a run, review `mutants.out/missed.txt` with the diffs and logs. Classify each survivor as a missing assertion, an equivalent mutant, dead code, or a scope/infrastructure error:

- Missing assertion: add a pure unit test.
- Dead code: delete it.
- Equivalent: add an exact `exclude_re` pattern, confirm with `cargo mutants --list` that it removes only that mutant, and add a ledger entry.
- Unresolved: link a follow-up issue.

Do not use `#[mutants::skip]`, broad trait or default skips, or a score threshold. Timeouts and unviable mutants are tracked apart from survivors; they say nothing about test strength.

### Ledger

| Mutant | Reason | Owner | Review trigger |
| --- | --- | --- | --- |
| `sse.rs:23:34` `<` to `<=` in `SseDecoder::push` | A 3-byte BOM-only buffer waits for the next push. No other method reads the buffer, so events are identical. | GUZ-618 | Line moves, or the BOM check or a flush/finish method changes. |
| `sse.rs:23:46` `&&` to `\|\|` in `SseDecoder::push` | Same reason. A short non-BOM buffer yields no events either way. | GUZ-618 | Same as above. |
| `tree.rs:17:28` `>` to `>=` in `cover_at` | When `hi == t`, size > 1 >= alpha, so both forms split. | GUZ-618 | Line moves, or `cover_at` accepts alpha > 1. |
| `shell_format.rs:368:25` `>` to `>=` in `Layout::statement` | A one-stage loop makes the same `push_stage` call as the single-stage branch. | GUZ-618 | Line moves, or the two branches diverge. |
| `schedule.rs:114:60` `>` to `>=` in `parse_at` | They differ only when `wanted == local_now` and the zone has no such local time. `local_now` comes from a real instant, so the zone always maps it back. | GUZ-1376 | Line moves, or `local_now` no longer comes from `now`. |
| `anthropic.rs` and `openai/mod.rs` `secret_headers` to `Vec::leak(Vec::new())` (one pattern, two mutants) | Both originals return `&[]`. | GUZ-618, GUZ-1376 | Either provider gets its own secret headers, or the pattern matches a third provider. |
| `render/wrap.rs` `cap_wrap_width` to `()`, `wrap_width` to 0 and 1 | Not equivalent: global `OnceLock` state, out of scope by design §8. Pinned by function name, not line. | GUZ-619 | The functions are renamed, or the cap stops being global. |

The equivalent regexes are pinned to file:line:col. Any edit that moves a line drops the exclusion and the mutant reappears as missed. Re-pin it after checking `cargo mutants --list`.

Deferred: 26 `shell_format.rs` missing assertions in `scan`, `Layout::push_stage`, `Layout::statement` and `Layout::segment` were killed in [GUZ-811](https://linear.app/guzmonne/issue/GUZ-811).

### Timeouts and unviable

Phase 1 had 43 timeouts, all mutations that stop a loop advancing (`+=` to `*=`/`-=`, `next_line`/`next` returning `Some(..)`, and similar). They hit the 30 s limit and are expected.

| File | Timeouts |
| --- | --- |
| `chat_memory/tree.rs` | 15 |
| `shell_format.rs` | 10 |
| `wire/sse.rs` | 8 |
| `chat_cell.rs` | 4 |
| `chunk/streaming.rs` | 3 |
| `wire/diff.rs` | 1 |
| `watch.rs` | 1 |
| `status_segments/layout.rs` | 1 |

9 in `tree.rs` (`block_line`, `node_line`, `split_target`, `mergeable_pair`) are judged infinite loops from the code. The logs do not name the hung test.

Phase 2 had 7 timeouts, all in `render/wrap.rs` (`break_lines` `+=` to `*=`, and six `hard_cut` mutants). Each stops the cut moving past `start`, so `break_lines` loops forever.

Unviable mutants (152 core, 31 ralph) do not compile. They are counted only.

## Rollout

**Phase 1** is done only after a full local core run with a healthy baseline, real counts and timing in [Results](#results), classified survivors and timeouts, linked follow-ups, and unit tests for the prioritised real gaps. GUZ-618 met these criteria; the remaining gaps were killed in [GUZ-811](https://linear.app/guzmonne/issue/GUZ-811).

**Phase 2** adds the `crates/ralph/src` files listed in `.cargo/mutants.toml` and excludes the global-state `cap_wrap_width` and `wrap_width` with list-verified regexes. It has the same completion standard. GUZ-619 met it: a full local run with a healthy baseline, all 74 survivors killed by unit tests, and the 7 timeouts classified.
