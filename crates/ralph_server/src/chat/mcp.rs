use crate::chat::changes::run_changes;
use crate::chat::socket::serve::forward;
use crate::chat::thread::Memory;
use crate::history_log;
use ralph_core::chat_capabilities::ChatCapabilities;
use ralph_core::chat_help::config_help;
use ralph_core::chat_memory::{
    finish_call, handle_request, malformed_call, CallContext, CallMetrics, CallSource, ErrorScope,
    Outcome,
};
use ralph_core::chat_socket::SocketRequest;
use ralph_core::chat_thread::{config_root, fork_of};
use ralph_core::mcp::tool_result;
use serde_json::Value;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::time::Duration;

fn record_malformed(store: &Path, request: &Value, response: &Value) {
    if let Some(bad) = malformed_call(request, response) {
        let fork = fork_of(store).map(|(_, name)| name);
        history_log::record_error(
            store,
            &bad,
            ErrorScope::Within(fork.as_ref()),
            CallContext {
                source: CallSource::Mcp,
                took: Duration::ZERO,
                metrics: CallMetrics::default(),
            },
        );
    }
}

pub struct McpContext<'a> {
    pub memory: &'a Memory,
    pub socket: &'a Path,
    pub capabilities: ChatCapabilities,
}

pub fn run_stdio_server(
    ctx: &McpContext<'_>,
    input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                crate::warn::warn(format!("ignoring malformed JSON-RPC line: {e}"));
                continue;
            }
        };
        let response = match handle_request(&request, &ctx.capabilities) {
            Outcome::Silent => continue,
            Outcome::Respond(v) => {
                record_malformed(ctx.memory.dir(), &request, &v);
                v
            }
            Outcome::Call { id, call } => finish_call(
                id,
                ctx.memory
                    .call(&call, CallSource::Mcp)
                    .map(|answer| answer.text),
            ),
            Outcome::Changes { id, request } => {
                let result = std::env::current_dir()
                    .map_err(|e| format!("Could not read the working directory: {e}"))
                    .and_then(|cwd| run_changes(ctx.memory.dir(), &cwd, &request));
                match result {
                    Ok(text) => tool_result(id, &text, false),
                    Err(message) => tool_result(id, &message, true),
                }
            }
            Outcome::ConfigHelp { id, section } => finish_call(
                id,
                config_help(
                    &crate::config::config_path(),
                    Some(&config_root(ctx.memory.dir())),
                    section.as_deref(),
                ),
            ),
            Outcome::Socket { id, name, args } => {
                match forward(ctx.socket, &SocketRequest { tool: name, args }) {
                    Ok(reply) => tool_result(id, &reply.text, reply.is_error),
                    Err(message) => tool_result(id, &message, true),
                }
            }
        };
        writeln!(output, "{response}")?;
        output.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::memory::Reach;
    use crate::chat::memory::Store;

    fn run_with(
        store: &Store,
        socket: &Path,
        capabilities: ChatCapabilities,
        input: &str,
    ) -> Vec<Value> {
        let mut out = Vec::new();
        let memory = Memory::open(store.dir()).unwrap();
        let ctx = McpContext {
            memory: &memory,
            socket,
            capabilities,
        };
        run_stdio_server(&ctx, input.as_bytes(), &mut out).unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn run(store: &Store, socket: &Path, input: &str) -> Vec<Value> {
        run_with(store, socket, ChatCapabilities::default(), input)
    }

    #[test]
    fn stdio_server_zooms_to_raw_message_and_reloads_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let socket = dir.path().join("chat-1.sock");
        let zoom = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"zoom","arguments":{"id":"0"}}}"#;
        let empty = run(&store, &socket, &format!("{zoom}\n"));
        assert_eq!(empty[0]["result"]["isError"], true);

        std::fs::write(
            dir.path().join("log.jsonl"),
            "{\"role\":\"user\",\"at\":\"t\",\"text\":\"hello raw\"}\n",
        )
        .unwrap();
        let input = format!(
            "{}\n{}\n{zoom}\n",
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        );
        let lines = run(&store, &socket, &input);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1]["result"]["isError"], false);
        assert!(lines[1]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("hello raw"));
    }

    fn text_of(response: &Value) -> String {
        response["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn call(name: &str, arguments: Value) -> String {
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        });
        format!("{request}\n")
    }

    #[test]
    fn search_and_recall_read_the_log_under_the_shared_lock() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let socket = dir.path().join("chat-1.sock");
        let log = [
            "{\"role\":\"user\",\"at\":\"2026-10-20T10:00:00+00:00\",\"text\":\"ship GUZ-7090 first\"}",
            "{\"role\":\"assistant\",\"at\":\"2026-10-20T11:00:00+00:00\",\"text\":\"then ship GUZ-709\"}",
        ]
        .join("\n");
        std::fs::write(dir.path().join("log.jsonl"), format!("{log}\n")).unwrap();
        let input = [
            call("search", serde_json::json!({"query": "GUZ-709"})),
            call("recall", serde_json::json!({"pattern": "ship"})),
            call(
                "search",
                serde_json::json!({"query": "ship", "role": "user"}),
            ),
            call(
                "search",
                serde_json::json!({"query": "ship", "cursor": "1.2.00"}),
            ),
        ]
        .concat();
        let lines = run(&store, &socket, &input);
        let search = text_of(&lines[0]);
        assert!(
            search.starts_with("#1 · assistant · 2026-10-20T11:00:00+00:00 · then ship GUZ-709")
        );
        assert!(!search.contains("#0 "));
        let recall = text_of(&lines[1]);
        assert!(recall.find("#1 · ").unwrap() < recall.find("#0 · ").unwrap());
        assert!(recall.ends_with("(zoom <id> for the full text)"));
        assert!(text_of(&lines[2]).starts_with("#0 · user"));
        assert_eq!(lines[3]["result"]["isError"], true);
        assert!(dir.path().join("LOCK").exists());
    }

    #[test]
    fn search_and_recall_on_a_missing_store_find_nothing_and_create_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("absent");
        let store = Store::new(missing.clone());
        let socket = dir.path().join("chat-1.sock");
        let input = [
            call("search", serde_json::json!({"query": "x"})),
            call("recall", serde_json::json!({"pattern": "x"})),
        ]
        .concat();
        let lines = run(&store, &socket, &input);
        assert_eq!(text_of(&lines[0]), "no hits for x");
        assert_eq!(text_of(&lines[1]), "no hits for x");
        assert!(!missing.exists());
    }

    #[test]
    fn worker_tools_without_a_running_chat_return_a_tool_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let socket = dir.path().join("chat-1.sock");
        for name in ["spawn_worker", "reply", "close_worker", "watch"] {
            let call = format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"{name}","arguments":{{"id":"A"}}}}}}"#
            );
            let lines = run(&store, &socket, &format!("{call}\n"));
            assert_eq!(lines[0]["result"]["isError"], true);
            assert!(lines[0]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("no running ralph chat"));
        }
    }

    #[test]
    fn store_call_prints_what_the_model_tools_return() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let socket = dir.path().join("chat-1.sock");
        let log = [
            "{\"role\":\"user\",\"at\":\"2026-10-20T10:00:00+00:00\",\"text\":\"ship GUZ-7090 first\"}",
            "{\"role\":\"assistant\",\"at\":\"2026-10-20T11:00:00+00:00\",\"text\":\"then ship GUZ-709\"}",
        ]
        .join("\n");
        std::fs::write(dir.path().join("log.jsonl"), format!("{log}\n")).unwrap();
        for (name, args) in [
            ("read", serde_json::json!({"id": "0-1"})),
            ("zoom", serde_json::json!({"id": "1"})),
            ("zoom", serde_json::json!({"id": "9"})),
            ("recall", serde_json::json!({"pattern": "ship"})),
            ("search", serde_json::json!({"query": "GUZ-709"})),
        ] {
            let parsed = ralph_core::chat_memory::parse_tool_call(name, &args).unwrap();
            let served = text_of(&run(&store, &socket, &call(name, args))[0]);
            assert_eq!(
                store
                    .call(&parsed.tool, Reach::default())
                    .map_or_else(|e| e, |answer| answer.text),
                served,
                "{name}"
            );
        }
    }

    fn history_rows(dir: &Path) -> Vec<Value> {
        std::fs::read_to_string(ralph_core::chat_memory::history_path(dir))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn a_malformed_history_call_logs_an_error_row() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let socket = dir.path().join("chat-1.sock");
        let lines = run(&store, &socket, &call("zoom", serde_json::json!({})));
        assert_eq!(lines[0]["result"]["isError"], true);
        let rows = history_rows(dir.path());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["tool"], "zoom");
        assert_eq!(rows[0]["source"], "mcp");
        assert_eq!(rows[0]["outcome"], "error");
        assert_eq!(rows[0]["error"], text_of(&lines[0]));
    }

    #[test]
    fn a_malformed_call_resolves_its_scope_like_a_served_call() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        std::fs::create_dir_all(&main).unwrap();
        let auth = ralph_core::chat_thread::ThreadId::parse("auth").unwrap();
        let thread = crate::chat::thread::thread_dir(&main, &auth);
        std::fs::create_dir_all(&thread).unwrap();
        let meta = ralph_core::chat_thread::ThreadMeta {
            name: None,
            base: 0,
            created: "t".to_string(),
            merged: None,
            parked: None,
            auto: None,
            model: None,
            closed: false,
            refused: None,
        };
        std::fs::write(
            thread.join(ralph_core::chat_thread::THREAD_FILE),
            serde_json::to_string(&meta).unwrap(),
        )
        .unwrap();
        let socket = root.path().join("chat-1.sock");
        for (dir, expected) in [(&main, "main"), (&thread, "auth")] {
            let store = Store::new(dir.to_path_buf());
            run(&store, &socket, &call("zoom", serde_json::json!({})));
            run(
                &store,
                &socket,
                &call("zoom", serde_json::json!({"thread": "other"})),
            );
            let rows = history_rows(dir);
            assert_eq!(rows[0]["scope"], expected);
            assert_eq!(rows[1]["scope"], "other");
        }
    }

    #[test]
    fn a_served_history_call_logs_one_mcp_row_and_other_tools_log_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let socket = dir.path().join("chat-1.sock");
        std::fs::write(
            dir.path().join("log.jsonl"),
            "{\"role\":\"user\",\"at\":\"t\",\"text\":\"hello\"}\n",
        )
        .unwrap();
        crate::history_log::write_turn(dir.path(), "run-1#2").unwrap();
        let input = [
            call("zoom", serde_json::json!({"id": "0"})),
            call("nonsense", serde_json::json!({})),
        ]
        .concat();
        run(&store, &socket, &input);
        let rows = history_rows(dir.path());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["source"], "mcp");
        assert_eq!(rows[0]["turn"], "run-1#2");
    }

    #[test]
    fn disabled_tools_are_omitted_and_refused_before_socket_forward() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let socket = dir.path().join("absent.sock");
        let caps = ChatCapabilities {
            workers: false,
            watches: false,
            ..ChatCapabilities::default()
        };
        let input = [
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n".to_string(),
            call("spawn_worker", serde_json::json!({"id": "A"})),
            call("watch", serde_json::json!({"id": "w1"})),
        ]
        .concat();
        let lines = run_with(&store, &socket, caps, &input);
        let listed: Vec<&str> = lines[0]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert!(!listed.contains(&"spawn_worker"));
        assert!(!listed.contains(&"watch"));
        assert!(listed.contains(&"zoom"));
        assert!(listed.contains(&"help"));
        for reply in &lines[1..] {
            assert_eq!(reply["result"]["isError"], true);
            assert!(text_of(reply).contains("disabled in config"));
            assert!(!text_of(reply).contains("no running ralph chat"));
        }
    }
}
