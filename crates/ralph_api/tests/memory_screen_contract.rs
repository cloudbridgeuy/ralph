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
        "token",
        "data:",
        "setAttribute(\"style\"",
    ] {
        assert!(!body.contains(banned), "{banned}");
    }
    assert!(body.contains("credentials: \"same-origin\""));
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
fn only_the_entries_table_is_stackable() {
    let body = script();
    assert!(body.contains(r#"el("r-table", null, { class: "stackable" })"#));
    assert_eq!(body.matches("stackable").count(), 1);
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
    assert!(link.contains(r#"pill(note, "parked")"#));
}

#[test]
fn a_labelled_pill_names_itself_to_pointer_and_screen_reader() {
    let body = script();
    let pill = function_body(&body, "function pill(");
    assert!(pill.contains("function pill(text, label) {"));
    assert!(
        pill.contains(r#"...(label ? { title: label, role: "img", "aria-label": label } : {})"#)
    );
}

#[test]
fn merged_threads_use_a_counted_native_disclosure() {
    let js = script();
    let nav = function_body(&js, "function threadSidebar(");
    assert!(nav.contains("function threadSidebar(rows, current)"));
    assert!(nav.contains("if (merged.length) {"));
    assert!(nav.contains(r#"el("details")"#));
    assert!(nav.contains(r#"el("summary", "Merged (" + merged.length + ")")"#));
    assert!(nav.contains("disclosure.open = open;"));
    assert!(nav.contains("threadList(merged, current)"));
    let list = function_body(&js, "function threadList(");
    assert!(list.contains(r#"thread.parked && !thread.merged ? "P" : """#));
    assert!(list.contains("threadLink(thread.name, current, note, thread.label)"));
}

#[test]
fn rail_precedes_stats_and_empty_or_split() {
    let js = script();
    let draw = function_body(&js, "function drawMemory(");
    let columns = draw
        .find("threadSidebar(rows, hashState.thread), content")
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
fn the_breadcrumb_is_built_from_the_api_path() {
    let body = script();
    let parts = function_body(&body, "function crumbParts(");
    assert!(parts.contains("path.map("));
    assert!(parts.contains("rangeLabel("));
    assert!(parts.contains("buildHash("));
    let crumbs = function_body(&body, "function crumbs(");
    assert!(crumbs.contains(r#"el("nav", null, { class: "crumbs", "aria-label": "breadcrumb" })"#));
    assert!(crumbs.contains(r#""aria-current": "page""#));
    assert!(body.contains("crumbParts(state.thread, zoom ? zoom.path : [], label)"));
    assert!(body.contains("function rangeLabel(lo, hi)"));
    assert!(body.contains(r#""[" + lo + "-" + hi + "]""#));
}

#[test]
fn a_paged_row_opens_the_same_reader_once_and_keeps_its_preview() {
    let js = script();
    let row = function_body(&js, "function entryRow(");
    assert!(
        row.contains(r#"row.addEventListener("click", () => openMemoryMessage(entry, button))"#)
    );
    assert_eq!(row.matches("addEventListener").count(), 1);
    assert!(row.contains("firstLine(entry.text)"));
    assert!(row.contains(r#"el("button", String(entry.i)"#));
    assert!(row.contains(r#""aria-label": "Open message #" + entry.i"#));
    assert!(row.contains(r#""aria-haspopup": "dialog""#));
    assert!(!row.contains("aria-expanded"));
    assert!(!row.contains("aria-selected"));
    assert!(!js.contains("function toggleEntry("));
    assert!(!js.contains(r#"class: "state full""#));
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
    assert!(function_body(&body, "function pagerButton(").contains(r#""data-pager": name"#));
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
