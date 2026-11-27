# ralph web audit

Audit of the `ralph web` shell against the Vercel web interface guidelines. It lists the rule map, the measured causes, and the fixed, deferred and not-applicable findings. For the shell itself, read [ralph web](ralph-web.md).

## Source and method

- Source: github.com/vercel-labs/web-interface-guidelines, file `command.md` (191 lines). Repo HEAD was `434b7f91364665f2f733b310ec54809bf8f37937`. The last commit of the file was `4ecfb9fb8d1d3b7009674869b3aaee2f904042e1` (2026-10-05).
- The file has 91 rules and 14 anti-patterns. Rule numbers below follow the order in that file.
- Audited code: ralph web at `1b41299c`, the `origin/main` commit when the audit started.
- The file was fetched into `/tmp`. It was not kept and is not in the repo.
- Code read: each rule was checked in the code, with file and line.
- Measures: Marionette scripts in `/tmp`, not in the repo. They used a seeded neutral store and an isolated environment.
- Shot recheck: `cargo xtask shots` against throwaway review shots, which were not kept. Nothing was approved.

## Counts

| Class                 | Count                          |
| --------------------- | ------------------------------ |
| Fixed in this ticket  | 10 rules, 1 product bug        |
| Deferred              | 3 rules, plus the copy issues  |
| Not applicable        | 43 rules                       |

Rules 3 to 8 and 84 to 90 also have PASS or PARTIAL notes below. Some rules in the "fixed" row were PASS in part before the fix.

## Measured causes

The minimum Firefox window here is 500 px. A request for 390 gives `innerWidth` 500 and a layout of 485 px, because a classic scrollbar takes 15 px. A true 390 px viewport was not reachable.

### Shell width

Every shell screen was 616 px wide. The cause was `.nav` in `css/base.css`. It was a flex row with no wrap. It held 7 links, and their widths summed to 507 px. The nav `scrollWidth` was 632.

| Hypothesis            | Memory, threads, config | Workers, schedules, watches |
| --------------------- | ----------------------- | --------------------------- |
| Base                  | 616                     | 616                         |
| `.nav{flex-wrap:wrap}` | 485                    | 500                         |
| `.nav{overflow-x:auto}` | 485                   | 500                         |
| `*{min-width:0}`      | 494                     | 507 (no fix)                |

### Catalogue width

The catalogue was 3365 px wide at 1440 and 2660 px at 390. The cause was `r-kv[two] dl` in `css/data.css`. Its first track was `max-content`. A `dt` held an `r-tree` with nowrap labels (3978 px).

| Hypothesis                                                | At 1440 | At 390    |
| --------------------------------------------------------- | ------- | --------- |
| Base                                                      | 3365    | 2660      |
| `grid-template-columns: minmax(0,12ch) minmax(0,1fr)`     | 1425    | 485       |
| `r-kv dt{max-width:12ch;overflow:hidden}`                 | 1425    | 485       |
| `r-kv[two] dl{grid-template-columns:minmax(0,1fr)}`       | 1425    | 485       |
| `r-kv dt,r-kv dd{contain:inline-size}`                    | 1473    | 533       |
| `r-tree{contain:inline-size}`                             | 3365    | 2660      |

### Caveats

- A CSP blocked injected style elements. The hypotheses used CSSOM `insertRule`. The first two runs had no effect and are void.
- The `.bar`, `.split`, `pre` and `table` hypotheses were not in the measured DOM.
- The measure script and output were not kept in the repo.

## Fixed in this ticket

| Rules          | Finding                                         | Commit     |
| -------------- | ----------------------------------------------- | ---------- |
| 70, 71, 44     | Page overflow at narrow width: the nav wraps    | `b8cb1674` |
| 70, 71, 44     | Catalogue width: key column capped              | `6574c34c` |
| 9              | Skip link and a visually hidden page heading    | `323283d9` |
| 62, 63, 83     | `touch-action`, tap highlight, `:active` states | `d12de4cb` |
| 37             | Script spinner labels end with an ellipsis      | `f3b0513d` |
| 37             | Server spinner labels end with an ellipsis      | `5a8da264` |
| 78             | `translate="no"` on ids and commands            | `2c1efaaf` |
| 43             | No mid-word breaks inside table cells           | `cea3f8b6` |
| 70, 43         | Table state rows wrap inside the visible width  | `8bdfcce1` |
| 62, 63         | Dead `role=button` selector removed             | `dc86d301` |
| 62, 63, 83     | Tree buttons have a pressed state               | `53ba33ed` |
| 8              | Script-built column headers have `scope=col`    | `11285d3c` |
| 9              | Skip-link handler moved to `app.js`             | `4cc0b5e0` |

## Product bugs found

### Closed and auto-merge threads showed "open"

Fixed in `ac2dcd4e`. The red run had 4 failing tests. The run file was not kept.

- Cause: `state_of` in `crates/ralph_server/src/chat/memory/threads.rs` dropped the `closed` and `auto` fields of the store.
- The API now sends state `closed` for a closed thread. It also sends an `auto` field with `merge` or `drop`.
- `threads.js` has a closed pill, an auto pill, a fallback pill for unknown states and a "N closed" stat.
- The CLI `ralph thread ls` mapping in `crates/ralph/src/chat/thread/list.rs` has the same loss. It was not changed, because this ticket covers the API only.
- The core `ThreadState` is unchanged.

### "6 of 38 blocks summarised" beside "no summary yet"

This is not a data bug. No fix was made.

- A block is an internal node of the binary split tree. It has size 1 per root (`ralph_api` `memory/stats.rs`).
- "Summarised" counts stored summary keys with size 2 or more inside each root range.
- The seed has 40 entries, roots `[0,32)` and `[32,40)`, and 38 blocks. It has 6 summary keys, all inside `[0,32)`. So 6 of 38 is right.
- The root `(0,32)` has no summary of its own, and its 6 descendants are summarised. It shows "no summary yet". The range `(32,40)` is truly unsummarised.
- Open copy issue, deferred (rules 84 to 90): the label on `(0,32)` is misleading. The header mixes entries, blocks and turns without a unit name.

## Deferred findings

| Rule | Finding                                                                 | Why deferred                                                                                                                                                                                                                                                                  |
| ---- | ----------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 73   | No `theme-color` meta                                                   | The page background is `--r-bg`. It equals `--r-ansi-0` in dark and `--r-ansi-8` in light, set at run time from `[web] ansi_dark` and `ansi_light`. `index.html` and `catalogue::page` are static. A fix builds the metas from the token CSS per request. It touches `route.rs`, `assets.rs` and the `catalogue::page` signature. This is a design call. |
| 75   | No `Intl` for dates and numbers                                         | Dates are fixed-width ISO slices at `app.js:130` (`compactAt`) and `threads.js:91` (`createdParts`). Numbers use `String()`. A change affects the pinned shots and the masks.                                                                                                |
| 50   | No virtualisation, and the anti-pattern ".map without paging"           | Memory is paged: client `PAGE_SIZE` 20, server `DEFAULT_LIMIT` 50, `MAX_LIMIT` 200, and at most about 64 roots. Threads, workers, schedules, watches and config are unbounded in the API. They render in full (`threads.js:306`, `app.js:843` to `846`). The seed has at most 8 rows per screen, so no shot tests it. A fix needs an API paging design. Realistic counts are small. |
| 84-90 | Copy: empty states and "no summary yet" have no next step              | Needs a copy pass. Errors already have Retry. Nav labels are lower case on purpose.                                                                                                                                                                                          |

### Deferred by decision, not filed

A real 390 px mobile layout. The memory split and tree need a layout, and the tab strip clips the "merge" pill at the right edge. Only the overflow and the wrapping nav were fixed.

### Observed, not fixed

- Config screen hex values (`ansi_dark`, `ansi_light`) break inside a token at 485 px. This is the long-token break in kv values (`data.css` overflow-wrap rules).
- Thread chips "open" and "auto merge" touch each other at 500 px.
- At 1440, the catalogue tree rows are clipped at the column edge without an ellipsis.

### Open findings

- Prose can emit an `h1` next to the page `h1`. `render_markdown` passes markdown headings through unchanged (`crates/ralph_api/src/render/md_event.rs:205` and `:217`). Deferred, not fixed.

### Open check

Rules 51 to 53 and 55 are React items. The `font-display` value of the bundled Geist Mono font was not checked.

## Rule map

### Pass

| Rules                    | Evidence                                                                                                                       |
| ------------------------ | ------------------------------------------------------------------------------------------------------------------------------ |
| 3                        | Keyboard handlers: memory row `keydown` in `app.js`, Enter in `threads.js`.                                                    |
| 4                        | Buttons act, links navigate.                                                                                                   |
| 5, 6                     | `aria-hidden` on decorative glyphs.                                                                                            |
| 13-15                    | `:focus-visible` rules in base, controls, memory, tree, threads and code CSS. No `outline:none`. No bare `:focus`.              |
| 29, 31                   | Reduced motion: a universal rule in `code.css`. The only keyframes are `r-spin`. No `transition` anywhere.                      |
| 41                       | `tabular-nums`.                                                                                                                |
| 43, 44, 46               | Wrapping and overflow (after the fixes above).                                                                                 |
| 58, 59                   | Hash state, `replaceState`, and links are anchors.                                                                             |
| 72                       | `color-scheme` in the meta tag and in `:root`.                                                                                 |
| 82                       | Hover.                                                                                                                         |
| Anti-patterns            | No `user-scalable`, `maximum-scale`, `onPaste`, `transition:all`, `outline:none`, inline `onclick`, `autofocus`, positive `tabindex`, or click handlers on `div` or `span`. |

### Partial

| Rules  | Finding                                                                                                                 |
| ------ | ----------------------------------------------------------------------------------------------------------------------- |
| 7      | `r-error` uses `role=alert`. The spinner uses `role=status`. `status.rs` uses `aria-live` polite. There is no toast.     |
| 8      | Rust-rendered tables carry `scope="col"`. Script-built tables now do too (fixed in this commit). No `th` is a row header. |
| 45     | Empty states have no next step.                                                                                         |
| 70     | Only the intended `overflow-x:auto` areas scroll.                                                                       |
| 84-90  | See "Deferred findings".                                                                                                |

### Not applicable

| Rules                     | Reason                                                                               |
| ------------------------- | ------------------------------------------------------------------------------------ |
| 2, 18-28                  | The UI has no inputs.                                                                |
| 47-49 (5 in part)         | No `img`. `spark.rs` uses `role=img` with `aria-label`.                              |
| 11, 12, 56, 57            | No media.                                                                            |
| 79-81                     | No React hydration.                                                                  |
| 51-53, 55                 | React items. See "Open check".                                                       |
| 54                        | Assets are same origin.                                                              |
| 76, 77                    | English only, `lang="en"`.                                                           |
| 60                        | No `nuqs`.                                                                           |
| 65-69                     | No drag and no full-bleed layout.                                                    |
| 16, 17                    | No compound controls and nothing sticky.                                             |
| 30, 33                    | One spinner rotation only.                                                           |
| 42                        | The shell has the visually hidden page `h1`. The catalogue has `h2` to `h4`. Rendered prose can emit any `h1` to `h6`. See "Open findings". |
| 61                        | Read-only UI. The badge is at `index.html`.                                          |
| 74                        | No `select` is rendered.                                                             |
| 1                         | No icon-only buttons.                                                                |

## Shot recheck

The recheck used a throwaway baseline outside the repo. The folders were not kept. Nothing was approved.

- 26 shots: 18 changed, 8 unchanged.
- Unchanged and byte-identical: memory, schedules, watches and workers at 1440, dark and light.
- Changed: all 390 shots. The nav wraps in two rows. The page width is 485 to 500 instead of 616.
- Changed: catalogue. It is 1425x9579 at 1440 and 485x20068 at 390. It was 3365x14699 and 2660x30308.
- Changed: threads at 1440 (0.78% and 0.79%). It shows the closed and auto-merge pills and "1 closed".
- Changed: config at 1440 and 390. It has a new `chat.harness` row. The row came from the merge of `origin/main`, not from the audit fixes.
- Table shots: no mid-word breaks. Tables scroll horizontally inside the wrapper.
- Flake check: `shots check` run twice gave the same 18 changed names as `compare`. No shot timed out.
