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

pub fn found_tools(text: &str) -> Option<FindToolsFound> {
    let Value::Object(fields) = serde_json::from_str(text).ok()? else {
        return None;
    };
    let fallback = fields
        .get("fallback_detail")
        .and_then(Value::as_str)
        .map(str::to_string);
    match fields.get("kind")?.as_str()? {
        "rank" | "domain" => {
            let tools = fields.get("tools")?.as_array()?;
            Some(FindToolsFound::Tools {
                tools: tools.iter().map(listed).collect::<Option<_>>()?,
                fallback,
            })
        }
        "names" => {
            let names = fields.get("names")?.as_object()?;
            Some(FindToolsFound::Tools {
                tools: names
                    .iter()
                    .map(|(name, summary)| FoundTool {
                        name: name.clone(),
                        score: None,
                        summary: summary.as_str().unwrap_or_default().to_string(),
                    })
                    .collect(),
                fallback,
            })
        }
        "domains" => {
            let domains = fields.get("domains")?.as_array()?;
            Some(FindToolsFound::Domains(
                domains
                    .iter()
                    .filter_map(|domain| domain.as_str().map(str::to_string))
                    .collect(),
            ))
        }
        _ => None,
    }
}

fn listed(entry: &Value) -> Option<FoundTool> {
    let declaration = entry.get("declaration").and_then(Value::as_str);
    Some(FoundTool {
        name: entry.get("name")?.as_str()?.to_string(),
        score: entry.get("score").and_then(Value::as_f64),
        summary: declaration.map(summary_of).unwrap_or_default(),
    })
}

fn summary_of(declaration: &str) -> String {
    let Some(at) = declaration.find("declare function ") else {
        return String::new();
    };
    let Some(doc) = declaration[..at].trim_end().strip_suffix("*/") else {
        return String::new();
    };
    let doc = doc.rfind("/**").map_or(doc, |start| &doc[start + 3..]);
    let text = doc
        .lines()
        .map(|line| line.trim().trim_start_matches('*').trim())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    match text.find(". ") {
        Some(end) => text[..=end].to_string(),
        None => text,
    }
}

pub fn call_key(input: &Value) -> Option<String> {
    let text = |key: &str| input.get(key)?.as_str().map(str::to_string);
    let flag = |key: &str, shown: &str| input.get(key)?.as_bool()?.then(|| shown.to_string());
    let parts = [
        text("task"),
        text("domain"),
        input
            .get("k")
            .and_then(Value::as_u64)
            .map(|k| format!("k:{k}")),
        flag("namesOnly", "namesOnly"),
        flag("listDomains", "domains"),
    ];
    let key = parts.into_iter().flatten().collect::<Vec<_>>().join("  ");
    (!key.is_empty()).then_some(key)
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
