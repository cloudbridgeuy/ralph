use serde_json::{json, Value};

use super::*;
use crate::stream::{ToolCallId, ToolInvocation, ToolName};

fn call(tool: &str, input: Value) -> MemoryCall {
    MemoryCall::from_invocation(&ToolInvocation {
        id: ToolCallId::parse("t1").unwrap(),
        name: ToolName::parse_wire(&format!("mcp__ralph-chat__{tool}")),
        input,
    })
    .unwrap()
}

fn text(line: &[Span]) -> String {
    line.iter().map(|span| span.text.as_str()).collect()
}

fn result(call: &MemoryCall, content: &str) -> Vec<String> {
    result_at(call, content, 80)
}

fn result_at(call: &MemoryCall, content: &str, width: usize) -> Vec<String> {
    result_lines(call, false, Some(content), width)
        .iter()
        .map(|line| text(line))
        .collect()
}

#[test]
fn only_the_four_chat_memory_tools_are_recognised() {
    assert_eq!(
        MemoryTool::from_name("mcp__ralph-chat__zoom"),
        Some(MemoryTool::Zoom)
    );
    for name in ["Read", "mcp__other__read", "mcp__ralph-chat__reply"] {
        assert_eq!(MemoryTool::from_name(name), None, "{name}");
    }
}

#[test]
fn queries_read_as_plain_words() {
    for (tool, input, shown) in [
        ("recall", json!({"pattern":"a|b"}), "Recall  /a|b/"),
        (
            "recall",
            json!({"pattern":"a\n\u{1b}[31mb","thread":"t7"}),
            "Recall  /a [31mb/  thread:t7",
        ),
        ("zoom", json!({"id":"9216-9219"}), "Zoom    #9216-9219"),
        ("zoom", json!({"id":"#t7:0"}), "Zoom    #t7:0"),
        ("zoom", json!({"id":12}), "Zoom    #12"),
        ("zoom", json!({}), "Zoom    "),
        (
            "search",
            json!({"query":"lost reply","role":"user","since":"2026-12-01"}),
            "Search  \"lost reply\"  role:user  since 12-01",
        ),
        (
            "search",
            json!({"tag":"decision","until":"yesterday","cursor":"x"}),
            "Search  tag:decision  until yesterday  next page",
        ),
        (
            "read",
            json!({"id":"9240-9250","mode":"raw"}),
            "Read    #9240-9250  raw",
        ),
    ] {
        assert_eq!(text(&call_line(&call(tool, input), 78)), shown);
    }
}

#[test]
fn recall_counts_the_rows_it_does_not_list() {
    let rows: Vec<String> = (0..50)
        .map(|n| format!("#{} · user · 2026-12-06 · idle redial {n}", 200 - n))
        .collect();
    let content = format!(
        "{}\n7 more, narrow the pattern\n(zoom <id> for the full text)",
        rows.join("\n")
    );
    assert_eq!(
        result(&call("recall", json!({"pattern":"redial"})), &content),
        [
            "    57 hits",
            "    #200  user  12-06  idle redial 0",
            "    #199  user  12-06  idle redial 1",
            "    #198  user  12-06  idle redial 2",
            "    … 54 more",
        ]
    );
}

#[test]
fn columns_line_up_for_thread_ids_and_marked_roles() {
    let content = "#t7:0 · assistant [decision] · 2026-12-07 · one\n#t7:12 · user · 2026-12-06 · two · three\n(zoom <id> for the full text)";
    assert_eq!(
        result(&call("recall", json!({"pattern":"o"})), content),
        [
            "    2 hits",
            "    #t7:0   assistant  12-07  one",
            "    #t7:12  user       12-06  two · three",
        ]
    );
}

#[test]
fn a_search_page_with_a_next_cursor_is_open_ended() {
    let content = "#5 · user · 2026-12-06T10:00:00Z · lost reply\nnext cursor: abc\n(read <id> for the full text)";
    assert_eq!(
        result(&call("search", json!({"query":"reply"})), content),
        ["    1+ hits", "    #5  user  12-06  lost reply"]
    );
}

#[test]
fn zoom_shows_halves_or_one_message() {
    let halves = "#9216-9217 User said go\nsecond line\n#9218-9219 not compressed yet";
    assert_eq!(
        result(&call("zoom", json!({"id":"9216-9219"})), halves),
        [
            "    2 halves",
            "    #9216-9217  User said go",
            "    #9218-9219  not compressed yet",
        ]
    );
    let leaf = "#t7:1 user [idea] 2026-12-06T10:00:00Z see\n#2 user 2026-12-06T10:00:00Z quoted";
    assert_eq!(
        result(&call("zoom", json!({"id":"t7:1"})), leaf),
        ["    1 message", "    #t7:1  user  12-06  see"]
    );
}

#[test]
fn read_shows_the_first_line_of_each_message() {
    let content = "#1 · user · 2026-12-06T10:00:00Z · 9 chars\n\nhello\n#5 · user · 2026-12-06 · not a header\n\n#2 · worker · 2026-12-07T10:00:00Z · 900 chars · chars 1-40\nbuilt it\n\nnext cursor: 2.40@3r";
    assert_eq!(
        result(&call("read", json!({"id":"1-2"})), content),
        [
            "    2+ messages",
            "    #1  user    12-06  hello",
            "    #2  worker  12-07  built it",
        ]
    );
}

#[test]
fn unparsed_text_still_shows() {
    let recall = call("recall", json!({"pattern":"("}));
    assert_eq!(result(&recall, "no hits for ("), ["    no hits"]);
    assert_eq!(result(&recall, "  \n"), ["    (no output)"]);
    assert_eq!(
        result(&recall, "odd\n\ntwo\nthree\nfour"),
        ["    odd", "    two", "    three", "    … 1 more"]
    );
    let tagged = "no entries tagged idea\n(tags exist only for later messages)";
    assert_eq!(
        result(&call("search", json!({"tag":"idea"})), tagged),
        ["    no hits"]
    );
}

#[test]
fn every_line_fits_any_width() {
    let content = "#1 · user · 2026-12-06 · 日本語 text that is long enough to be cut redial redial\n#2 · user · 2026-12-06 · é";
    for apart in [false, true] {
        let recall = MemoryCall {
            apart,
            ..call("recall", json!({"pattern":"redial"}))
        };
        for width in 0..90 {
            let mut lines = result_at(&recall, content, width);
            lines.push(text(&call_line(&recall, width)));
            for is_error in [false, true] {
                let odd = result_lines(&recall, is_error, Some("some odd text"), width);
                lines.extend(odd.iter().map(|line| text(line)));
            }
            assert!(lines.iter().all(|line| line.width() <= width), "{lines:?}");
        }
    }
}

#[test]
fn a_match_past_the_edge_moves_into_view_and_is_marked() {
    let body = format!("{} REDIAL end", "word ".repeat(30));
    let content = format!("#1 · user · 2026-12-06 · {body}");
    let recall = call("recall", json!({"pattern":"redial"}));
    let lines = result_lines(&recall, false, Some(&content), 60);
    let marked: Vec<_> = lines[1]
        .iter()
        .filter(|span| span.ink == Ink::Match)
        .collect();
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0].text, "REDIAL");
    assert!(text(&lines[1]).starts_with("    #1  user  12-06  …"));
}

#[test]
fn a_result_away_from_its_call_names_the_call() {
    let name = "mcp__ralph-chat__recall";
    let recall = MemoryCall {
        apart: true,
        ..call("recall", json!({"pattern":"x y"}))
    };
    let sent = recall.result_name(name);
    assert_eq!(MemoryCall::from_result_name(&sent), Some(recall.clone()));
    assert!(MemoryCall::from_result_name(name).is_some_and(|call| !call.apart));
    assert_eq!(
        result(&recall, "no hits for x y"),
        ["    Recall  /x y/  no hits"]
    );
    let error = result_lines(&recall, true, Some("bad\nregex"), 80);
    assert_eq!(text(&error[0]), "    Recall  /x y/  Error: bad regex");
}
