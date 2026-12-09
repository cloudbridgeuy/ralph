use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_ROWS: usize = 5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoundTool {
    pub name: String,
    pub score: Option<f64>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FindToolsFound {
    Tools {
        tools: Vec<FoundTool>,
        fallback: Option<String>,
    },
    Domains(Vec<String>),
}

pub fn found_tools(_text: &str) -> Option<FindToolsFound> {
    None
}

pub fn call_key(_input: &Value) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn declaration(name: &str, summary: Option<&str>) -> String {
        let doc = summary.map_or(String::new(), |text| format!("/** {text} */\n"));
        format!(
            "interface {name}Input {{\n  id: string;\n}}\n\n{doc}declare function {name}(input: {name}Input): Promise<void>;\n"
        )
    }

    fn found(text: &Value) -> Option<FindToolsFound> {
        found_tools(&text.to_string())
    }

    fn tool(name: &str, score: Option<f64>, summary: &str) -> FoundTool {
        FoundTool {
            name: name.to_string(),
            score,
            summary: summary.to_string(),
        }
    }

    fn ranked() -> Value {
        json!({
            "backend": "jev",
            "kind": "rank",
            "none": 0.02,
            "tools": [
                {
                    "declaration": declaration("linear_issue_get", Some("Get a Linear issue by id. Returns history.")),
                    "domain": "linear",
                    "name": "linear_issue_get",
                    "score": 1
                },
                {
                    "declaration": declaration("linear_issue_list", Some("List Linear issues")),
                    "domain": "linear",
                    "name": "linear_issue_list",
                    "score": 0.4097626772264033
                }
            ],
            "usage": "Call a single tool with tools.mcptools.call_tool"
        })
    }

    #[test]
    fn ranked_result_lists_each_tool_with_its_score_and_first_summary_sentence() {
        assert_eq!(
            found(&ranked()),
            Some(FindToolsFound::Tools {
                tools: vec![
                    tool("linear_issue_get", Some(1.0), "Get a Linear issue by id."),
                    tool(
                        "linear_issue_list",
                        Some(0.4097626772264033),
                        "List Linear issues"
                    ),
                ],
                fallback: None,
            })
        );
    }

    #[test]
    fn domain_result_has_no_scores_and_keeps_the_full_tool_count() {
        let tools: Vec<Value> = (0..38)
            .map(|n| {
                let name = format!("linear_tool_{n}");
                json!({"declaration": declaration(&name, Some("Does a thing")), "domain": "linear", "name": name})
            })
            .collect();
        let result = json!({"domain": "linear", "kind": "domain", "tools": tools, "usage": "u"});
        let tools = match found(&result) {
            Some(FindToolsFound::Tools { tools, .. }) => tools,
            _ => Vec::new(),
        };
        assert_eq!(tools.len(), 38);
        assert!(tools.iter().all(|tool| tool.score.is_none()));
    }

    #[test]
    fn names_only_result_uses_the_server_summaries_in_server_order() {
        let result = json!({
            "kind": "names",
            "names": {
                "linear_comment_create": "Add a comment to a Linear issue",
                "linear_auth_status": "Show the authenticated Linear user"
            }
        });
        assert_eq!(
            found(&result),
            Some(FindToolsFound::Tools {
                tools: vec![
                    tool(
                        "linear_comment_create",
                        None,
                        "Add a comment to a Linear issue"
                    ),
                    tool(
                        "linear_auth_status",
                        None,
                        "Show the authenticated Linear user"
                    ),
                ],
                fallback: None,
            })
        );
    }

    #[test]
    fn list_domains_result_keeps_every_domain_name() {
        let result = json!({"domains": ["bitbucket", "linear", "slack"], "kind": "domains"});
        assert_eq!(
            found(&result),
            Some(FindToolsFound::Domains(vec![
                "bitbucket".to_string(),
                "linear".to_string(),
                "slack".to_string()
            ]))
        );
    }

    #[test]
    fn declarations_never_reach_the_variant() {
        let shown = format!("{:?}", found(&ranked()));
        assert!(shown.contains("linear_issue_get"), "{shown}");
        assert!(!shown.contains("interface"), "{shown}");
        assert!(!shown.contains("declare function"), "{shown}");
    }

    #[test]
    fn declaration_without_a_jsdoc_line_gets_an_empty_summary() {
        let result = json!({
            "kind": "domain",
            "tools": [{"declaration": declaration("bare_tool", None), "domain": "x", "name": "bare_tool"}]
        });
        assert_eq!(
            found(&result),
            Some(FindToolsFound::Tools {
                tools: vec![tool("bare_tool", None, "")],
                fallback: None,
            })
        );
    }

    #[test]
    fn fallback_detail_is_kept_when_present() {
        let mut result = ranked();
        result["fallback"] = json!("http_status");
        result["fallback_detail"] =
            json!("Jev ranking failed (http_status, HTTP 401); used local ranker");
        let fallback = match found(&result) {
            Some(FindToolsFound::Tools { fallback, .. }) => fallback,
            _ => None,
        };
        assert_eq!(
            fallback.as_deref(),
            Some("Jev ranking failed (http_status, HTTP 401); used local ranker")
        );
    }

    #[test]
    fn unknown_kind_and_non_json_text_are_not_found() {
        let unknown = json!({"kind": "mystery", "tools": []}).to_string();
        for text in [
            "set exactly one of task, domain, listDomains",
            "[1,2]",
            "{}",
            unknown.as_str(),
        ] {
            assert_eq!(found_tools(text), None, "{text}");
        }
    }

    #[test]
    fn call_line_shows_task_with_k_and_names_only() {
        assert_eq!(
            call_key(&json!({"task": "get linear issue", "k": 3})).as_deref(),
            Some("get linear issue  k:3")
        );
        assert_eq!(
            call_key(&json!({"domain": "linear", "namesOnly": true})).as_deref(),
            Some("linear  namesOnly")
        );
        assert_eq!(
            call_key(&json!({"domain": "linear", "namesOnly": false})).as_deref(),
            Some("linear")
        );
    }

    #[test]
    fn call_line_for_list_domains_says_domains() {
        assert_eq!(
            call_key(&json!({"listDomains": true})).as_deref(),
            Some("domains")
        );
    }
}
