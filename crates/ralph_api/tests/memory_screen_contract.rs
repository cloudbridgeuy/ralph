#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]
#[allow(dead_code, reason = "each test crate uses a subset of the helpers")]
mod common;

use common::{Host, Reply, TestServer};

const MEMORY_JS: &str = include_str!("../assets/memory.js");

const CSP: &str = "default-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

const PRIMITIVES: [&str; 14] = [
    "r-box",
    "r-rule",
    "r-table",
    "r-kv",
    "r-tree",
    "r-pill",
    "r-status",
    "r-graph",
    "r-code",
    "r-prose",
    "r-spinner",
    "r-spark",
    "r-empty",
    "r-error",
];

fn get(server: &TestServer, target: &str, authed: bool) -> Reply {
    let cookie = format!("{}={}", server.cookie_name(), server.token());
    let headers: Vec<(&str, &str)> = if authed {
        vec![("Cookie", cookie.as_str())]
    } else {
        Vec::new()
    };
    server.exchange("GET", target, Host::Own, &headers)
}

fn header<'a>(reply: &'a Reply, name: &str) -> Option<&'a str> {
    reply
        .headers
        .iter()
        .find(|(found, _)| found.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn script() -> String {
    let server = TestServer::start();
    let reply = get(&server, "/app.js", true);
    assert_eq!(reply.status, 200);
    reply.body
}

#[test]
fn the_shell_loads_the_script_by_reference_only() {
    let server = TestServer::start();
    let reply = get(&server, "/", true);
    assert_eq!(reply.status, 200);
    assert!(reply
        .body
        .contains("<script src=\"/app.js\" defer></script>"));
    assert_eq!(reply.body.matches("<script").count(), 1);
    assert!(!reply.body.contains("style="));
    assert_eq!(header(&reply, "Content-Security-Policy"), Some(CSP));
}

#[test]
fn the_script_is_served_like_the_other_assets() {
    let server = TestServer::start();
    let reply = get(&server, "/app.js", true);
    assert_eq!(reply.status, 200);
    assert_eq!(
        header(&reply, "Content-Type"),
        Some("text/javascript; charset=utf-8")
    );
    assert_eq!(header(&reply, "Cache-Control"), Some("no-store"));
    assert_eq!(header(&reply, "X-Content-Type-Options"), Some("nosniff"));
    assert!(!reply.body.is_empty());
}

#[test]
fn the_script_needs_the_token() {
    let server = TestServer::start();
    assert_eq!(get(&server, "/app.js", false).status, 401);
}

#[test]
fn the_script_has_one_inner_html_and_no_unsafe_calls() {
    let body = script();
    assert_eq!(body.matches("innerHTML").count(), 1);
    for banned in [
        "eval(",
        "style.",
        "<img",
        "unsafe",
        "new Function",
        "document.write",
    ] {
        assert!(!body.contains(banned), "{banned}");
    }
}

#[test]
fn the_script_posts_markdown_only_to_the_render_route() {
    let body = script();
    assert!(body.contains("/api/render"));
    assert_eq!(body.matches("innerHTML").count(), 1);
    assert!(body.contains("credentials: \"same-origin\""));
    assert!(!body.contains("token"));
}

#[test]
fn every_r_tag_in_the_script_is_a_primitive() {
    let body = script();
    let mut found = 0;
    let mut rest = body.as_str();
    while let Some(at) = rest.find("r-") {
        let before = rest[..at].chars().last();
        let name: String = rest[at..]
            .chars()
            .take_while(|c| c.is_ascii_lowercase() || *c == '-')
            .collect();
        rest = &rest[at + 2..];
        if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            continue;
        }
        found += 1;
        assert!(PRIMITIVES.contains(&name.as_str()), "{name}");
    }
    assert!(found > 0);
}

#[test]
fn the_entries_table_opens_on_the_newest_page_unless_the_hash_sets_after() {
    let body = script();
    assert!(body.contains("function defaultAfter(total, size)"));
    assert!(body.contains("state.after === null ? defaultAfter("));
    assert!(body.contains("after: Number.isInteger(after) && after >= 0 ? after : null"));
}

#[test]
fn the_memory_ctx_carries_only_the_thread() {
    let body = script();
    assert!(body.contains("function memoryCtx(hashState)"));
    assert!(body.contains("const ctx = memoryCtx(hashState);"));
    assert!(body.contains("return { thread: hashState.thread };"));
    assert!(!body.contains("after: hashState.after"));
    assert!(!body.contains("hashState.after, node"));
    assert!(!body.contains("ctx.after"));
    assert!(!body.contains("ctx.node"));
}

#[test]
fn an_explicit_after_past_the_end_is_clamped_before_the_entries_fetch() {
    let body = script();
    assert!(body.contains("function clampAfter(after, total, size)"));
    assert!(body.contains("clampAfter(state.after, roots.entries, PAGE_SIZE)"));
    let clamp = body.find("clampAfter(state.after").unwrap();
    let fetch = body.find("/api/memory/entries").unwrap();
    assert!(clamp < fetch);
}

#[test]
fn append_results_are_never_taken_as_the_new_child() {
    let body = script();
    for name in ["row", "summary", "list", "option"] {
        let bound = format!("const {name} = append(");
        assert!(
            !body.contains(&bound),
            "{bound} binds the parent, not the child"
        );
    }
    assert!(!body.contains("append(group, rowItem()).appendChild("));
    assert!(body.contains("function zoomRows(zoom)"));
}

const TREE_EXTENT: &str = include_str!("golden/render/tree_extent.html");
const TREE_PENDING: &str = include_str!("golden/render/tree_pending.html");

fn class_names(html: &str) -> Vec<String> {
    let mut found: Vec<String> = html
        .split("class=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .flat_map(|names| names.split(' ').map(str::to_string))
        .collect();
    found.sort();
    found.dedup();
    found
}

#[test]
fn the_script_builds_every_class_the_rust_tree_golden_emits() {
    let body = script();
    let mut names = class_names(TREE_EXTENT);
    names.extend(class_names(TREE_PENDING));
    for name in ["g", "chev", "id", "n", "extent", "track", "span", "sum"] {
        assert!(
            names.iter().any(|found| found == name),
            "golden lacks {name}"
        );
    }
    for name in names.into_iter().filter(|name| name != "label") {
        assert!(
            body.contains(&format!("class: \"{name}\"")),
            "script lacks class: \"{name}\""
        );
    }
}

#[test]
fn the_script_draws_the_same_chevron_and_extent_bar_as_the_rust_tree() {
    let body = script();
    for shared in [
        "0 0 8 8",
        "M2.5 1l3.5 3-3.5 3",
        "0 0 100 6",
        "preserveAspectRatio",
        "none",
    ] {
        assert!(TREE_EXTENT.contains(shared), "golden lacks {shared}");
        assert!(body.contains(shared), "script lacks {shared}");
    }
    let extent = function_body(&body, "function extentSpan(");
    for fragment in [
        "function extentSpan(lo, hi, total) {",
        "if (![lo, hi, total].every(Number.isFinite) || total <= 0 || lo >= hi || lo >= total) return null;",
        "Math.max(((Math.min(hi, total) - lo) * 100) / total, EXTENT_MIN)",
        "Math.min((lo * 100) / total, 100 - width)",
    ] {
        assert!(extent.contains(fragment), "extentSpan lacks {fragment}");
    }
    assert!(body.contains("const EXTENT_MIN = 1;"));
    assert!(body.contains("function oneLine(text)"));
    assert!(body.contains("replace(/\\s+/g, \" \")"));
}

#[test]
fn a_block_with_no_summary_says_no_summary_yet_in_plain_text() {
    let body = script();
    let none = function_body(&body, "function noSummary(");
    assert!(!none.contains("pending"));
    assert!(body.contains(r#"el("span", "no summary yet", { class: "none" })"#));
    let cell = function_body(&body, "function summaryCell(");
    assert!(!cell.contains("pending"));
    assert!(cell.contains("summary === null"));
    assert!(cell.contains("noSummary()"));
    assert!(!cell.contains("pill("));
    let block = function_body(&body, "function summaryBlock(");
    assert!(block.contains("noSummary()"));
    assert!(!block.contains("pill("));
}

#[test]
fn the_tree_keeps_the_selectors_the_keyboard_navigation_uses() {
    let body = script();
    assert!(body.contains("li[role=\"treeitem\"] > button"));
    assert!(body.contains(":scope > ul[role=\"group\"]"));
    assert!(body.contains(".firstElementChild.focus()"));
    let build = &body[body.find("function treeItem(").unwrap()..];
    let button = build.find("append(item, button").unwrap();
    let group = build.find("el(\"ul\", null, { role: \"group\" })").unwrap();
    assert!(button < group);
}

#[test]
fn the_script_makes_svg_with_the_svg_namespace_and_no_inline_style() {
    let body = script();
    assert!(body.contains("createElementNS"));
    assert!(!body.contains("data:"));
    assert!(!body.contains("setAttribute(\"style\""));
}

#[test]
fn the_memory_header_kv_always_uses_the_two_variant_without_a_source() {
    let body = script();
    assert!(body.contains("function kv(pairs)"));
    assert!(body.contains("el(\"r-kv\", null, { two: \"\" })"));
    assert!(body.contains("kv(detailPairs("));
    let start = body.find("function kv(pairs)").unwrap();
    let end = start + body[start..].find("\n}\n").unwrap();
    assert!(!body[start..end].contains("source"));
}

#[test]
fn the_entry_text_is_sent_whole_with_no_character_cut() {
    let body = script();
    assert!(!body.contains("PREVIEW"));
    assert!(!body.contains("function preview("));
    assert!(!body.contains("slice(0, max"));
    let start = body.find("function firstLine(text) {").unwrap();
    let end = start + body[start..].find("\n}\n").unwrap();
    let first_line = &body[start..end];
    assert!(first_line.contains(r".split(/\r?\n/)"), "{first_line}");
    assert!(
        first_line.contains(r#".find((part) => part.trim() !== "")"#),
        "{first_line}"
    );
    assert!(first_line.contains("line.trim()"), "{first_line}");
}

#[test]
fn the_entries_table_text_cell_is_a_clip_cell_holding_the_first_line() {
    let body = script();
    assert!(body.contains(r#"el("td", firstLine(entry.text), { class: "clip" })"#));
}

#[test]
fn an_empty_page_is_a_state_row_inside_the_table() {
    let body = script();
    assert!(body.contains("function stateRow(columns, child)"));
    assert!(body.contains(r#"el("tr", null, { class: "state" })"#));
    assert!(body.contains(r#"colspan: String(columns)"#));
    assert!(!body.contains(r#"return el("r-empty", "no entries in this page")"#));
}

#[test]
fn only_the_entries_table_is_stackable() {
    let body = script();
    assert!(body.contains(r#"el("r-table", null, { class: "stackable" })"#));
    assert_eq!(body.matches("stackable").count(), 1);
}

#[test]
fn the_entry_number_column_is_a_num_column_in_head_and_body() {
    let body = script();
    assert!(body.contains(
        r##"el("th", name, { scope: "col", ...(name === "#" ? { class: "num" } : {}) })"##
    ));
    assert!(body.contains(r#"el("td", String(entry.i), { class: "num" })"#));
}

#[test]
fn first_line_reads_null_and_undefined_as_empty_text() {
    let body = script();
    assert!(body.contains(r#"String(text ?? "")"#));
}

#[test]
fn extent_span_pins_ignore_a_copy_outside_the_function() {
    let cap = "Math.min((lo * 100) / total, 100 - width)";
    let script =
        format!("function extentSpan(lo, hi, total) {{\n  return null;\n}}\nconst copy = {cap};\n");
    assert!(script.contains(cap));
    assert!(!function_body(&script, "function extentSpan(").contains(cap));
}

fn function_body<'a>(body: &'a str, head: &str) -> &'a str {
    let start = body.find(head).unwrap_or_else(|| panic!("no {head}"));
    let end = start + body[start..].find("\n}\n").unwrap();
    &body[start..end]
}

#[test]
fn main_owns_named_thread_links() {
    let body = script();
    let sidebar = function_body(&body, "function threadSidebar(");
    assert!(
        sidebar.contains(r#"el("nav", null, { class: "thread-rail", "aria-label": "Threads" })"#)
    );
    assert!(sidebar.contains(r#"threadLink("main", current)"#));
    assert!(sidebar.contains(r#"append(root, "#));
    let link = function_body(&body, "function threadLink(");
    assert!(link.contains("buildHash({ thread: name })"));
    assert!(link.contains(r#""aria-current": "page""#));
    assert!(link.contains("pill(note)"));
}

#[test]
fn merged_threads_use_a_counted_native_disclosure() {
    let js = script();
    let nav = function_body(&js, "function threadSidebar(");
    assert!(nav.contains("sidebarRows(threads, current)"));
    assert!(nav.contains("if (merged.length) {"));
    assert!(nav.contains(r#"el("details")"#));
    assert!(nav.contains(r#"el("summary", "Merged (" + merged.length + ")")"#));
    assert!(nav.contains("disclosure.open = open;"));
    assert!(nav.contains("threadList(merged, current)"));
    let list = function_body(&js, "function threadList(");
    assert!(list.contains(r#"thread.merged ? "merged" : thread.parked ? "parked" : """#));
    assert!(list.contains("threadLink(thread.name, current, note)"));
}

#[test]
fn rail_precedes_stats_and_empty_or_split() {
    let js = script();
    let draw = function_body(&js, "function drawMemory(");
    let columns = draw
        .find("threadSidebar(data.threads, hashState.thread), content")
        .unwrap();
    let stats = draw.find("append(content, el(\"p\", statLine(").unwrap();
    let empty = draw.find("append(content, emptyState(").unwrap();
    let split = draw
        .find("append(content, append(el(\"div\", null, { class: \"split\" }")
        .unwrap();
    assert!(columns < stats && stats < empty && empty < split);
}

#[test]
fn rail_focus_survives_redraw_without_stealing_focus() {
    let js = script();
    let mark = function_body(&js, "function markCurrentScreen(");
    assert!(mark.contains(r#"querySelectorAll(".nav a")"#));
    let show = function_body(&js, "async function show(");
    let capture = show.find(r#"closest(".thread-rail a")"#).unwrap();
    let clear = show.find("main.replaceChildren();").unwrap();
    let draw = show.find("drawMemory(main, state, data)").unwrap();
    let restore = show
        .find(r#"main.querySelector('.thread-rail a[aria-current="page"]')"#)
        .unwrap();
    assert!(capture < clear && clear < draw && draw < restore);
    assert!(show.contains("document.activeElement === document.body"));
    assert!(show.contains("again.focus()"));
}

#[test]
fn the_stat_line_replaces_the_kv_box() {
    let body = script();
    assert!(body.contains(r#"el("p", statLine(data.roots.stats), { class: "statline" })"#));
    let stat = function_body(&body, "function statLine(");
    for field in ["entries", "blocks", "summarised", "last_at"] {
        assert!(stat.contains(field), "{field}");
    }
    assert!(!stat.contains("pending"));
    assert!(stat.contains(
        r#"stats.entries + " entries, " + stats.summarised + " of " + stats.blocks + " blocks summarised" + last"#
    ));
    assert!(!body.contains(r#"kv([["thread""#));
}

#[test]
fn the_screen_is_a_tree_beside_a_detail_pane() {
    let body = script();
    assert!(body.contains(r#"el("div", null, { class: "split" })"#));
    assert!(body.contains(r#"el("div", null, { class: "detail" })"#));
    assert!(body.contains(r#""aria-selected", "true""#));
    assert!(body.contains("history.replaceState(null, \"\", buildHash("));
    let select = function_body(&body, "async function selectNode(");
    assert_eq!(select.matches("history.replaceState").count(), 1);
    assert_eq!(MEMORY_JS.matches("history.replaceState").count(), 1);
}

#[test]
fn the_zoom_adds_no_summary_row_to_the_tree_group() {
    let body = script();
    let zoom = function_body(&body, "function zoomRows(zoom)");
    assert!(!zoom.contains("summary"));
    assert!(zoom.contains("zoom.children.map("));
    let open = function_body(&body, "async function openNode(");
    assert!(!open.contains("summary"));
    assert!(!open.contains("fillRendered"));
    assert!(!body.contains("row: \"summary\""));
}

#[test]
fn the_script_never_writes_summary_pending_into_a_row() {
    let body = script();
    assert!(!body.contains("summary pending"));
    assert!(!body.contains("r-empty\", \"summary"));
}

#[test]
fn the_breadcrumb_is_built_from_the_api_path() {
    let body = script();
    let parts = function_body(&body, "function crumbParts(");
    assert!(parts.contains("path.map("));
    assert!(parts.contains("rangeLabel("));
    assert!(parts.contains("buildHash("));
    let crumbs = function_body(&body, "function crumbs(");
    assert!(crumbs.contains(r#"el("nav", null, { class: "crumbs", "aria-label": "breadcrumb" })"#));
    assert!(crumbs.contains(r#""aria-current": "page""#));
    assert!(body.contains("crumbParts(state.thread, zoom ? zoom.path : [])"));
    assert!(body.contains("function rangeLabel(lo, hi)"));
    assert!(body.contains(r#""[" + lo + "-" + hi + "]""#));
}

#[test]
fn a_leaf_root_node_is_drawn_as_the_entry() {
    let body = script();
    let rows = function_body(&body, "function rootRows(");
    assert!(rows.contains("node.leaf && node.entry"));
    assert!(rows.contains(r#"row: "entry", child: node.entry"#));
    assert!(body.contains("rootRows(roots).forEach((row) => append(list, drawRow(1, row, total)))"));
}

#[test]
fn a_folded_block_has_no_count_pill_and_no_expansion() {
    let body = script();
    assert!(!body.contains("function pendingLabel("));
    assert!(!body.contains("stats.pending"));
    let item = function_body(&body, "function nodeItem(");
    assert!(item.contains("!node.folded"));
    let tree = function_body(&body, "function treeItem(");
    assert!(tree.contains(r#"if (expandable) item.setAttribute("aria-expanded", "false");"#));
    assert!(tree.contains(r#"if (expandable) append(item, el("ul", null, { role: "group" }));"#));
    assert!(tree.contains("if (expandable) append(button, chevron());"));
}

#[test]
fn an_open_entry_hides_its_clipped_first_line() {
    let body = script();
    let toggle = function_body(&body, "function toggleEntry(");
    assert!(toggle.contains(r#"cell.textContent = "";"#));
    assert!(toggle.contains("cell.textContent = firstLine(entry.text);"));
    assert!(toggle.contains("fillRendered("));
    assert!(toggle.contains("detail.remove();"));
    assert!(toggle.contains(r#"class: "state full""#));
    assert!(toggle.contains("colspan: String(ENTRY_COLUMNS.length)"));
}

#[test]
fn the_script_sets_aria_selected_and_open_on_entry_rows() {
    let body = script();
    let toggle = function_body(&body, "function toggleEntry(");
    assert!(toggle.contains(r#"row.classList.add("open");"#));
    assert!(toggle.contains(r#"row.classList.remove("open");"#));
    assert!(toggle.contains(r#"row.setAttribute("aria-selected", "true");"#));
    assert!(toggle.contains(r#"row.removeAttribute("aria-selected");"#));
    assert!(toggle.contains(r#"row.setAttribute("aria-expanded", "true");"#));
    assert!(toggle.contains(r#"row.setAttribute("aria-expanded", "false");"#));
}

#[test]
fn an_entry_row_is_keyboard_reachable() {
    let body = script();
    let row = function_body(&body, "function entryRow(");
    assert!(row.contains(r#"tabindex: "0""#));
    assert!(row.contains(r#"addEventListener("click""#));
    assert!(row.contains(r#"addEventListener("keydown""#));
    assert!(row.contains(r#"event.key === "Enter""#));
    assert!(row.contains(r#"event.key === " ""#));
    assert!(row.contains("event.preventDefault();"));
}

#[test]
fn the_pager_binds_bracket_keys_and_ignores_form_fields_and_buttons() {
    let body = script();
    assert_eq!(
        body.matches(r#"document.addEventListener("keydown", onPagerKey)"#)
            .count(),
        1
    );
    assert!(!body.contains("removeEventListener"));
    let keys = function_body(&body, "function pagerDirection(");
    assert!(keys.contains(
        "event.ctrlKey || event.metaKey || event.altKey || event.defaultPrevented || typing"
    ));
    assert!(keys.contains(r#"event.key === "[""#));
    assert!(keys.contains(r#"event.key === "]""#));
    let typing = function_body(&body, "function isTyping(");
    for tag in ["INPUT", "SELECT", "TEXTAREA", "BUTTON"] {
        assert!(typing.contains(&format!(r#""{tag}""#)));
    }
    assert!(typing.contains("isContentEditable"));
    let handler = function_body(&body, "function onPagerKey(");
    assert!(handler.contains("isTyping(event.target)"));
    assert!(handler.contains("location.hash ="));
    assert!(handler.contains(r#"a[data-pager="#));
}

#[test]
fn the_pager_label_reads_entries_a_to_b_of_the_scope() {
    let body = script();
    let label = function_body(&body, "function pagerLabel(");
    assert!(
        label.contains(r#""entries " + after + "\u2013" + (after + count - 1) + " of " + scope"#)
    );
    assert!(label.contains(r#""entries 0 of " + scope"#));
    assert!(!label.contains("total"));
    let scope = function_body(&body, "function pagerScope(");
    assert!(scope.contains("String(hi - lo)"));
    assert!(scope.contains(r#"lo + "\u2013" + (hi - 1)"#));
    let pager = function_body(&body, "function pager(");
    assert!(pager.contains(
        "pagerLabel(state.after, page.items.length, pagerScope(state.node, bounds.lo, bounds.hi))"
    ));
}

#[test]
fn the_pager_buttons_use_btn_and_kbd() {
    let body = script();
    let button = function_body(&body, "function pagerButton(");
    assert!(button.contains(r#"class: "btn""#));
    assert!(button.contains(r#"el("kbd", key)"#));
    assert!(button.contains(r#""aria-disabled": "true""#));
    assert!(button.contains(r#""data-pager": name"#));
    assert!(!body.contains(r#"el("a", "older""#));
    assert!(!body.contains(r#"el("a", "newer""#));
    assert!(body.contains(r#"pagerButton("older", "[""#));
    assert!(body.contains(r#"pagerButton("newer", "]""#));
}

#[test]
fn a_hash_node_selects_the_nearest_visible_row() {
    let body = script();
    let step = function_body(&body, "function treeStep(");
    assert!(step.contains("if (id === target) return \"here\";"));
    assert!(step.contains("if (!containsNode(id, target)) return null;"));
    assert!(step.contains("return expandable ? \"descend\" : \"here\";"));
    let leaf = function_body(&body, "function leafRootKey(");
    assert!(leaf.contains("idRange(target)"));
    assert!(leaf.contains("range.lo === range.hi"));
    assert!(leaf.contains("\"e\" + range.lo"));
    let expand = function_body(&body, "async function expandTo(");
    assert!(expand
        .contains("treeStep(item.dataset.node, target, item.hasAttribute(\"aria-expanded\"))"));
    assert!(expand.contains("step === \"here\""));
    assert!(expand.contains("leafRootKey(target)"));
    assert!(expand.contains(":scope > li > button[data-key="));
    assert!(expand.contains("else if (depth > 0) selectRow(tree, scope);"));
    assert!(!expand.contains("next.dataset.node === target"));
}

#[test]
fn compact_at_shortens_a_utc_iso_time_and_leaves_anything_else_alone() {
    let body = script();
    assert!(body.contains(
        r#"const AT_SHAPE = /^(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2})(?::\d{2}(?:\.\d+)?)?Z$/;"#
    ));
    let compact = function_body(&body, "function compactAt(");
    assert!(compact.contains("AT_SHAPE.exec(String(iso))"));
    assert!(compact.contains(r#"match ? match[1] + " " + match[2] : iso"#));
}

#[test]
fn the_at_cell_shows_the_compact_time_with_the_full_time_in_its_title() {
    let body = script();
    let row = function_body(&body, "function entryRow(");
    assert!(row.contains("el(\"td\", compactAt(entry.at), { class: \"at\", title: entry.at })"));
    assert!(!row.contains("el(\"td\", entry.at)"));
}

#[test]
fn a_leaf_tree_row_shows_the_compact_time_then_the_first_line() {
    let body = script();
    let item = function_body(&body, "function entryItem(");
    assert!(item.contains("summary: firstLine(entry.text)"));
    assert!(item.contains("at: entry.at"));
    assert!(!item.contains("summary: entry.at"));
    let cell = function_body(&body, "function summaryCell(");
    assert!(cell.contains("compactAt(at)"));
    assert!(cell.contains("title: at"));
}

#[test]
fn only_user_assistant_and_worker_roles_get_a_role_attribute() {
    let body = script();
    assert!(body.contains(r#"const ROLES = ["user", "assistant", "worker"];"#));
    let attrs = function_body(&body, "function roleAttrs(");
    assert!(attrs.contains(r#"ROLES.includes(role) ? { "data-role": role } : {}"#));
}

#[test]
fn the_role_cell_and_the_tree_label_take_the_role_from_the_entry() {
    let body = script();
    let row = function_body(&body, "function entryRow(");
    assert!(row.contains("el(\"td\", entry.role, roleAttrs(entry.role))"));
    let item = function_body(&body, "function entryItem(");
    assert!(item.contains("role: entry.role"));
    assert!(item.contains("\"#\" + entry.i"));
    let tree = function_body(&body, "function treeItem(");
    assert!(tree.contains("idLabel(label, cells.role)"));
    let label = function_body(&body, "function idLabel(");
    assert!(label.contains("roleAttrs(role)"));
}

#[test]
fn the_at_cell_and_the_tree_time_carry_the_at_class() {
    let body = script();
    let row = function_body(&body, "function entryRow(");
    assert!(row.contains(r#"{ class: "at", title: entry.at }"#));
    let cell = function_body(&body, "function summaryCell(");
    assert!(cell.contains(r#"{ class: "at", title: at }"#));
}

fn th_calls(source: &str) -> Vec<String> {
    let mut calls = Vec::new();
    let mut rest = source;
    while let Some(at) = rest.find("el(\"th\"") {
        let call = &rest[at..];
        let mut depth = 0usize;
        let mut end = call.len();
        for (index, ch) in call.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = index + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        calls.push(call[..end].to_string());
        rest = &call[end..];
    }
    calls
}

fn has_col_scope(call: &str) -> bool {
    let compact: String = call.chars().filter(|ch| !ch.is_whitespace()).collect();
    compact.contains(r#"scope:"col""#)
}

#[test]
fn th_calls_are_found_whole_even_when_nested_or_reformatted() {
    let source = "a(el(\"th\", f(x), { scope: \"col\" })); el(\"th\",\n  y)";
    let calls = th_calls(source);
    assert_eq!(calls.len(), 2);
    assert!(has_col_scope(&calls[0]));
    assert!(!has_col_scope(&calls[1]));
    assert!(th_calls("el(\"td\", x)").is_empty());
}

#[test]
fn every_script_built_th_scopes_its_column() {
    let source = script();
    let calls = th_calls(&source);
    assert_eq!(calls.len(), 3);
    for call in calls {
        assert!(has_col_scope(&call), "header lacks column scope: {call}");
    }
}

#[test]
fn tree_messages_open_a_named_dialog_without_expanding_the_leaf() {
    let js = script();
    let leaf = function_body(&js, "function entryItem(");
    assert!(leaf.contains("openMemoryMessage(entry, button)"));
    assert!(leaf.contains(r#""aria-haspopup", "dialog""#));
    assert!(!js.contains("openEntry(item)"));
    let open = function_body(&js, "function openMemoryMessage(");
    for part in [
        "aria-labelledby",
        "entry.i",
        "entry.role",
        "entry.at",
        "showModal()",
        "fillRendered(",
        "entry.text",
        "autofocus",
    ] {
        assert!(open.contains(part), "reader lacks {part}");
    }
    assert!(function_body(&js, "function onPagerKey(").contains("messageDialog?.open"));
    for head in ["async function show(", "async function selectNode("] {
        assert!(function_body(&js, head).contains("closeMemoryMessage()"));
    }
}
