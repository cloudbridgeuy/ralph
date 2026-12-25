use crate::route::{error, json_ok, json_response, ApiConfig, ApiRequest, ApiResponse};
use ralph_server::config::{config_rows, ConfigError};
use serde_json::json;
use std::path::Path;

pub(crate) fn store_name(store: &Path) -> String {
    store.file_name().map_or_else(
        || "store".to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

const CONFIG_INVALID_WHY: &str = "config.toml has an error; run `ralph config check`";

fn failure(error_value: &ConfigError) -> ApiResponse {
    match error_value {
        ConfigError::ReadConfig { .. } | ConfigError::SerializeConfig(_) => {
            error(500, "config unavailable")
        }
        _ => json_response(
            422,
            json!({"error": "config invalid", "why": CONFIG_INVALID_WHY}),
        ),
    }
}

pub(crate) fn config_response(
    global: &Path,
    store: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> ApiResponse {
    if !store.is_dir() {
        return error(404, "store not found");
    }
    match config_rows(global, store, env) {
        Ok(rows) => json_ok(json!({"store": store_name(store), "rows": rows})),
        Err(found) => failure(&found),
    }
}

pub(crate) fn config(_request: &ApiRequest, config: &ApiConfig) -> ApiResponse {
    config_response(&config.global_config, &config.store, config.env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::fs;
    use tempfile::TempDir;

    const FIXTURE: &str = include_str!("../../ralph_server/fixtures/config.toml");

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn body(response: &ApiResponse) -> Value {
        serde_json::from_slice(&response.body).unwrap()
    }

    fn text(response: &ApiResponse) -> String {
        String::from_utf8(response.body.clone()).unwrap()
    }

    fn setup(global: Option<&str>, store: Option<&str>) -> (TempDir, TempDir) {
        let g = TempDir::new().unwrap();
        let s = TempDir::new().unwrap();
        if let Some(content) = global {
            fs::write(g.path().join("config.toml"), content).unwrap();
        }
        if let Some(content) = store {
            fs::write(s.path().join("config.toml"), content).unwrap();
        }
        (g, s)
    }

    fn respond(g: &TempDir, s: &TempDir, env: impl Fn(&str) -> Option<String>) -> ApiResponse {
        config_response(&g.path().join("config.toml"), s.path(), env)
    }

    fn row<'a>(value: &'a Value, section: &str, key: &str) -> &'a Value {
        value["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["section"] == section && row["key"] == key)
            .unwrap()
    }

    #[test]
    fn sources_cover_default_global_store_env() {
        let (g, s) = setup(Some("[chat]\nwrap_width = 70\n"), Some(FIXTURE));
        let response = respond(&g, &s, |name| {
            (name == "RALPH_THEME").then(|| "dracula".to_string())
        });
        let value = body(&response);
        assert_eq!(row(&value, "chat", "wrap_width")["source"], "store");
        assert_eq!(row(&value, "theme", "name")["source"], "env");
        assert_eq!(row(&value, "theme", "name")["redacted"], true);
        let sources: Vec<&str> = value["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["source"].as_str().unwrap())
            .collect();
        assert!(sources.contains(&"default"));
    }

    #[test]
    fn missing_config_file_is_defaults() {
        let (g, s) = setup(None, None);
        let response = respond(&g, &s, no_env);
        assert_eq!(response.status, 200);
        assert!(!body(&response)["rows"].as_array().unwrap().is_empty());
    }

    #[test]
    fn missing_store_is_404() {
        let (g, s) = setup(None, None);
        let gone = s.path().join("gone");
        let response = config_response(&g.path().join("config.toml"), &gone, no_env);
        assert_eq!(response.status, 404);
        assert_eq!(body(&response), json!({"error": "store not found"}));
    }

    #[test]
    fn invalid_config_is_422_without_paths_or_content() {
        for (config, leaks) in [
            ("[workers]\nshell = \"X_TOKEN=abc123\n", &["abc123"][..]),
            ("[chat\nwrap_width = 1\n", &[]),
            ("[web]\nport = 99999\n", &[]),
            (
                "[wire.prices.\"/Users/me/My Srv\"]\ninput = -1\n",
                &["Srv", "/Users"],
            ),
            ("[web]\nport = \"sk-abc123\"\n", &["sk-abc123"]),
            ("[workers]\nshell = \"sk-abc123\" oops\n", &["sk-abc123"]),
        ] {
            let (g, s) = setup(None, Some(config));
            let response = respond(&g, &s, no_env);
            assert_eq!(response.status, 422, "{config}");
            let all = text(&response);
            for leak in leaks.iter().copied().chain(s.path().to_str()) {
                assert!(!all.contains(leak), "{config}: {all}");
            }
            let value = body(&response);
            assert_eq!(value["error"], "config invalid", "{config}");
            assert_eq!(value["why"], CONFIG_INVALID_WHY, "{config}");
        }
    }

    #[test]
    fn unreadable_config_is_500() {
        let (g, s) = setup(None, None);
        fs::create_dir(s.path().join("config.toml")).unwrap();
        let response = respond(&g, &s, no_env);
        assert_eq!(response.status, 500);
        assert_eq!(body(&response), json!({"error": "config unavailable"}));
    }

    fn text_contains_row(value: &Value, key: &str) -> bool {
        value["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["key"] == key)
    }

    fn theme_env(name: &str) -> Option<String> {
        (name == "RALPH_THEME").then(|| "dracula".to_string())
    }

    fn handler_config(
        global: &TempDir,
        store: &TempDir,
        env: fn(&str) -> Option<String>,
    ) -> ApiConfig {
        ApiConfig {
            store: store.path().to_path_buf(),
            allowed_hosts: Vec::new(),
            version: "0".to_string(),
            tokens_css: String::new(),
            cookie_name: "c".to_string(),
            global_config: global.path().join("config.toml"),
            env,
        }
    }

    fn get_request() -> ApiRequest {
        ApiRequest {
            method: "GET".to_string(),
            path: "/api/config".to_string(),
            query: String::new(),
            host: None,
            authorization: None,
            cookies: Vec::new(),
            body: Vec::new(),
            content_type: None,
            body_too_large: false,
        }
    }

    #[test]
    fn handler_uses_the_injected_env_and_global_path() {
        let (g, s) = setup(Some("[chat]\nwrap_width = 70\n"), None);
        let value = body(&config(&get_request(), &handler_config(&g, &s, theme_env)));
        assert_eq!(row(&value, "theme", "name")["source"], "env");
        assert_eq!(row(&value, "theme", "name")["redacted"], true);
        assert_eq!(row(&value, "chat", "wrap_width")["source"], "global");
        assert_eq!(row(&value, "chat", "wrap_width")["value"], 70);
        let (g2, s2) = setup(None, None);
        let value = body(&config(&get_request(), &handler_config(&g2, &s2, no_env)));
        assert!(!text_contains_row(&value, "wrap_width"));
    }

    #[test]
    fn path_price_keys_never_reach_the_body() {
        for (key, leaks) in [
            ("/Users/alice/acme.corp", ["corp", "/Users", "alice"]),
            (r"C:\\Users\\alice\\acme", ["alice", "acme", "Users"]),
            (r"\\\\host\\share", ["host", "share", "host"]),
            ("D:/x", ["D:", "/x", "D:"]),
            ("%USERPROFILE%", ["USERPROFILE", "%", "USERPROFILE"]),
        ] {
            let (g, s) = setup(None, Some(&format!("[wire.prices.\"{key}\"]\ninput = 1\n")));
            let response = respond(&g, &s, no_env);
            let raw = text(&response);
            for leak in leaks {
                assert!(!raw.contains(leak), "{key}: {raw}");
            }
            let masked = row(&body(&response), "wire", "[redacted-1]").clone();
            assert_eq!(masked["redacted"], true, "{raw}");
            assert_eq!(masked["value"], "[redacted]", "{raw}");
        }
    }

    fn assert_value_absent_and_masked(config: &str, leaks: &[&str]) {
        let (g, s) = setup(None, Some(config));
        let response = respond(&g, &s, no_env);
        let raw = text(&response);
        assert_eq!(response.status, 200, "{config}: {raw}");
        for leak in leaks {
            assert!(!raw.contains(leak), "{config}: {raw}");
        }
        let hidden = body(&response)["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["redacted"] == true && row["value"] == "[redacted]");
        assert!(hidden, "{config}: {raw}");
    }

    #[test]
    fn secret_values_never_reach_the_body() {
        for (config, leak) in [
            ("[mermaid.style.colors]\nx = \"ghp_SECRET\"\n", "ghp_SECRET"),
            (
                "[mermaid.style.config]\nnote = \"correct horse staple\"\n",
                "horse",
            ),
            ("[tickets]\nlinear = [\"my secret ticket\"]\n", "secret"),
            ("[wire.prices.\"hunter2 secret\"]\ninput = 1\n", "hunter2"),
            (
                concat!(
                    "[claude]\nmodel = \"gh",
                    "p_AbCdEf0123456789AbCdEf0123456789abcd\"\n"
                ),
                "AbCdEf",
            ),
            ("[chat]\nname = \"Bearer abc123\"\n", "abc123"),
            (
                concat!(
                    "[chat]\nname = \"xo",
                    "xb-123456789012-1234567890123-AbCdEf0123456789AbCdEf01\"\n"
                ),
                "AbCdEf",
            ),
            (
                "[web]\nfont = \"aGVsbG8gd29ybGQgc2VjcmV0MTI1\"\n",
                "aGVsbG8",
            ),
            ("[chat]\nname = \"pass:AbCdEf0123456789xyzQ\"\n", "AbCdEf"),
            ("[chat]\nname = \"AbCdEf0123456789xyzQ.\"\n", "AbCdEf"),
            (
                "[chat]\nname = \"Zx9k2Lq-8vB3mN0pQrS-7tUwXyZ1aB2cD3e\"\n",
                "Zx9k2Lq",
            ),
            (
                "[chat]\nname = \"550e8400-e29b-41d4-a716-446655440000\"\n",
                "550e8400",
            ),
            (
                "[wire.prices.\"AbCdEf0123456.789xyzQAbCd\"]\ninput = 1\n",
                "AbCdEf",
            ),
            ("[theme]\nname = \"AbCdEf0123.456789xyzQAbCd\"\n", "AbCdEf"),
            (
                "[chat]\nreset_turns = \"my password is hunter2\"\n",
                "hunter2",
            ),
            ("[chat]\nreset_tokens = [\"my secret words\"]\n", "secret"),
            (
                "[chat]\nworker_quiet_secs = \"my password is hunter2\"\n",
                "hunter2",
            ),
            (
                "[chat.reset_turns]\nx = \"my password is hunter2\"\n",
                "hunter2",
            ),
            (
                "[theme.assistant]\ncode = \"AbCdEf0123456789AbCdEf0123456789abcd\"\n",
                "AbCdEf0123",
            ),
        ] {
            assert_value_absent_and_masked(config, &[leak]);
        }
    }

    fn assert_key_absent_and_masked(config: &str, leak: &str, section: &str) {
        let (g, s) = setup(None, Some(config));
        let response = respond(&g, &s, no_env);
        assert_eq!(response.status, 200, "{config}");
        let raw = text(&response);
        assert!(!raw.contains(leak), "{config}: {raw}");
        let masked = row(&body(&response), section, "[redacted-1]").clone();
        assert_eq!(masked["redacted"], true, "{raw}");
        assert_eq!(masked["value"], "[redacted]", "{raw}");
    }

    #[test]
    fn free_text_and_opaque_map_keys_never_reach_the_body() {
        for (config, leak, section) in [
            (
                "[mermaid.style.colors]\n\"hunter2 secret\" = \"#fff\"\n",
                "hunter2",
                "mermaid",
            ),
            (
                "[theme.status]\n\"my password is hunter2\" = \"red\"\n",
                "password",
                "theme",
            ),
            (
                "[mermaid.style.config.flowchart]\n\"correct horse battery staple\" = 30\n",
                "horse",
                "mermaid",
            ),
            (
                "[claude.permissions]\n\"secret words\" = true\n",
                "secret words",
                "claude",
            ),
            (
                "[chat.reset_turns]\n\"secret words\" = 1\n",
                "secret words",
                "chat",
            ),
            (
                concat!("[theme.status]\n\"gh", "p_AbCdEf0123456789AbCdEf0123456789abcd\" = \"red\"\n"),
                "ghp_AbCdEf",
                "theme",
            ),
            (
                "[mermaid.style.colors]\n\"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b\" = \"#fff\"\n",
                "9f86d081",
                "mermaid",
            ),
            (
                "[mermaid.style.config.x]\n\"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b.a1b2c3d4e5f60718293a4b5c6d7e8f9012345678\" = 1\n",
                "a1b2c3d4",
                "mermaid",
            ),
            (
                "[theme.status]\n\"QWERTYUIOPASDFGHJKLZXCVBNMQWERTYUIOPASDF\" = \"red\"\n",
                "QWERTYUIOP",
                "theme",
            ),
        ] {
            assert_key_absent_and_masked(config, leak, section);
        }
    }

    const PUNCTUATED_SECRETS: [&str; 6] = [
        "AbCdEf0123456789xyzQ!",
        "#AbCdEf0123456789xyzQ",
        "x*AbCdEf0123456789xyzQ",
        "AbCdEf0123|456789xyzQAbCd",
        "AbCdEf0123\u{200B}456789xyzQAbCd",
        "9f86d081-884c7d65-9a2feaa0-c55ad015-a3bf4f1b",
    ];

    #[test]
    fn punctuated_and_dashed_secrets_in_loose_and_ident_fields_never_reach_the_body() {
        for secret in PUNCTUATED_SECRETS {
            for config in [
                format!("[chat]\nname = \"{secret}\"\n"),
                format!("[tickets]\nlinear = [\"{secret}\"]\n"),
            ] {
                assert_value_absent_and_masked(&config, &["AbCdEf", "9f86d081", "884c7d65"]);
            }
        }
    }

    #[test]
    fn secret_flags_never_reach_the_body() {
        for (flags, leak) in [
            (r#""GH_TOKEN=abc123""#, "abc123"),
            (r#""PASSWORD=hunter2""#, "hunter2"),
            (r#""SECRET=hunter2""#, "hunter2"),
            (r#""--stat", "API_KEY=hunter2""#, "hunter2"),
            (r#""--secret=hunter2""#, "hunter2"),
            (r#""--Token=abc123""#, "abc123"),
            (r#""--PASSWORD=hunter2""#, "hunter2"),
            (r#""--api-key=zzz9""#, "zzz9"),
            (r#""KEY=qq1""#, "qq1"),
        ] {
            let config = format!("[changes]\ndiff_args = [{flags}]\n");
            let (g, s) = setup(None, Some(&config));
            let response = respond(&g, &s, no_env);
            let raw = text(&response);
            assert!(!raw.contains(leak), "{flags}: {raw}");
            let args = row(&body(&response), "changes", "diff_args").clone();
            assert_eq!(args["redacted"], true, "{flags}: {raw}");
            assert_eq!(args["value"], "[redacted]", "{flags}: {raw}");
        }
    }

    #[test]
    fn opaque_keys_and_values_inside_an_array_of_tables_never_reach_the_body() {
        for (config, leak) in [
            (
                concat!(
                    "[[mermaid.style.config.arr]]\n\"gh",
                    "p_AbCdEf0123456789AbCdEf0123456789abcd\" = 1\n"
                ),
                "ghp_AbCdEf",
            ),
            (
                "[[mermaid.style.config.arr]]\nnote = \"AbCdEf0123456789AbCdEf0123456789abcd\"\n",
                "AbCdEf0123",
            ),
        ] {
            let (g, s) = setup(None, Some(config));
            let response = respond(&g, &s, no_env);
            let raw = text(&response);
            assert!(!raw.contains(leak), "{config}: {raw}");
            let array = row(&body(&response), "mermaid", "style.config.arr").clone();
            assert_eq!(array["redacted"], true, "{raw}");
            assert_eq!(array["value"], "[redacted]", "{raw}");
        }
    }

    #[test]
    fn ordinary_values_stay_visible_in_the_body() {
        for (config, section, key, shown) in [
            (
                "[opencode]\nmodel = \"openai/gpt-6.1-sol\"\n",
                "opencode",
                "model",
                json!("openai/gpt-6.1-sol"),
            ),
            (
                "[chat]\nworker_base = \"origin/main\"\n",
                "chat",
                "worker_base",
                json!("origin/main"),
            ),
            (
                "[claude]\nmodel = \"opus[1m]\"\n",
                "claude",
                "model",
                json!("opus[1m]"),
            ),
            (
                "[claude]\nmodel = \"claude-opus-4-1-20250805\"\n",
                "claude",
                "model",
                json!("claude-opus-4-1-20250805"),
            ),
            (
                "[claude]\nmodel = \"gpt-4o-2024-08-06\"\n",
                "claude",
                "model",
                json!("gpt-4o-2024-08-06"),
            ),
            (
                "[mermaid.style.config]\nstamp = 1979-05-27T07:32:00Z\n",
                "mermaid",
                "style.config.stamp",
                json!("1979-05-27T07:32:00Z"),
            ),
            (
                "[mermaid.style.config]\nd = 1979-05-27\n",
                "mermaid",
                "style.config.d",
                json!("1979-05-27"),
            ),
            (
                "[mermaid.style.config]\nt = 07:32:00\n",
                "mermaid",
                "style.config.t",
                json!("07:32:00"),
            ),
            (
                "[wire.prices.\"x:1\"]\ninput = 1\n",
                "wire",
                "prices.x:1.input",
                json!(1.0),
            ),
            (
                "[chat]\nreset_turns = 40\n",
                "chat",
                "reset_turns",
                json!(40),
            ),
            (
                "",
                "web",
                "font",
                json!("\"Geist Mono\", ui-monospace, Menlo, monospace"),
            ),
            (
                "[theme.assistant]\ncode = \"Monokai Extended\"\n",
                "theme",
                "assistant.code",
                json!("Monokai Extended"),
            ),
            (
                "[theme.agent]\ncode = \"Solarized (dark)\"\n",
                "theme",
                "agent.code",
                json!("Solarized (dark)"),
            ),
            (
                "[theme]\nagent = \"Solarized (dark)\"\n",
                "theme",
                "agent",
                json!("Solarized (dark)"),
            ),
        ] {
            let (g, s) = setup(None, Some(config));
            let value = body(&respond(&g, &s, no_env));
            let found = row(&value, section, key);
            assert_eq!(found["value"], shown, "{config}");
            assert_eq!(found["redacted"], false, "{config}");
        }
    }

    #[test]
    fn lookalikes_in_format_fields_never_reach_the_body() {
        for (config, leak) in [
            (
                concat!(
                    "[opencode]\nmodel = \"openai/gh",
                    "p_AbCdEf0123456789AbCdEf0123456789abcd\"\n"
                ),
                "AbCdEf",
            ),
            ("[chat]\nworker_base = \"/Users/alice/acme\"\n", "alice"),
            ("[chat]\nworker_base = \"a:b@host\"\n", "a:b@host"),
            ("[chat]\nworker_base = \"alice:hunter2\"\n", "alice:hunter2"),
            ("[claude]\nmodel = \"opus[1m]x\"\n", "opus[1m]x"),
            ("[opencode]\nmodel = \"a/b/c\"\n", "a/b/c"),
            (
                "[mermaid.style.config]\nstamp = \"2024-13-01T07:32:00Z\"\n",
                "2024-13-01",
            ),
            (
                "[mermaid.style.config]\nstamp = \"2024-01-01T07:32:00Zsecret\"\n",
                "2024-01-01",
            ),
        ] {
            assert_value_absent_and_masked(config, &[leak]);
        }
    }
}
