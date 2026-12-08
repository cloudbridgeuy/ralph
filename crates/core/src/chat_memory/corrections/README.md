# Marked memory corrections

`corrections.jsonl` holds 30 past messages that looked like the person correcting ralph chat about something said earlier. It is ground truth for memory failures (GUZ-1641). It holds message ids and marks only, no chat text.

The ids come from one private chat store: main log entries 0-9313, up to 2026-12-08, and its thread logs. An id such as `rex-mobile:368` is entry 368 of that thread.

## Marks

| Mark | Meaning |
| --- | --- |
| O | Not opened: the fact was in the log, and the turn did not open it |
| S | Searched and missed: the turn looked for the fact and did not find it |
| L | Not in log: the fact was never logged |
| N | Not a memory failure |
| X | Not a correction |

## Fields

| Field | Meaning |
| --- | --- |
| `n` | Item number, oldest first |
| `correction` | Id of the correction |
| `earlier` | Id of the entry it refers to, or `not in log` |
| `wrong` | Id of the wrong reply; null if none was logged or located |
| `age_entries`, `age_days` | Distance from `earlier` to `correction`. If only `correction` is in a thread: main entries up to the fork, plus thread entries |
| `depth_entries` | Log entries covered by the memory line that held `earlier`; 0 is full text in the prompt, 1 is its own line |
| `depth_basis` | `measured` from the saved prompt, `estimated` by rebuilding the view with current code, `unknown`, or `n/a` |
| `in_view` | The rule was visible in the prompt but not followed, as judged when the list was made |
| `suggested`, `sure` | The model's first suggestion and its confidence; `mark` overrides it |
| `mark` | The final mark |
| `mark_source` | `person`: marked first-hand (items 1-11). `accepted`: suggested by a model and accepted without marking one by one (items 12-30) |

## Counts

| Age in entries | O | S | L | N | X | Total |
| --- | --- | --- | --- | --- | --- | --- |
| Under 50 | 2 | 0 | 0 | 10 | 0 | 12 |
| 50-499 | 5 | 0 | 0 | 4 | 0 | 9 |
| 500+ | 3 | 0 | 0 | 2 | 1 | 6 |
| Not in log | 0 | 0 | 2 | 1 | 0 | 3 |
| **All** | 10 | 0 | 2 | 17 | 1 | 30 |

"Not in log" in the first column means no earlier entry was found. It is not the L mark: one such item is marked N.

| Depth in entries | O | S | L | N | X | Total |
| --- | --- | --- | --- | --- | --- | --- |
| 0-1 | 2 | 0 | 0 | 11 | 0 | 13 |
| 4-16 | 3 | 0 | 0 | 3 | 0 | 6 |
| 32-128 | 3 | 0 | 0 | 1 | 1 | 5 |
| Unknown | 2 | 0 | 0 | 1 | 0 | 3 |
| Not in log | 0 | 0 | 2 | 1 | 0 | 3 |
| **All** | 10 | 0 | 2 | 17 | 1 | 30 |

## Limits

- **The counts are a floor and give no failure rate.** About half of the person's messages were only filtered by keyword, not read.
- **Only 11 of 30 marks are first-hand.**
- **The O count depends on one choice.** In 12 items (`in_view`) the rule was visible but not followed. Items 4, 6, 8, 9 are marked O and items 2, 3, 5, 17, 19, 23, 29, 30 are marked N. As marked, O is 10. With all 12 as N, O is 6. With all 12 as O, O is 18.
- **The set cannot show that deeper summaries fail more.** It is small and not a random sample, most depths are estimated, and a summary that lost the fact was itself a reason to suggest O.
