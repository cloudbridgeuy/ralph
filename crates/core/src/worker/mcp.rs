use super::{
    capabilities, decide, is_claude_model, is_cursor_model, is_model_id, is_token_model,
    model_refusal, Command, Feature, HarnessId, SpawnSpec, Support, TargetRequest, WorkPhase,
    WorkerCommand, WorkerEvent, CODEX_HARNESS, CURSOR_HARNESS, OPENCODE_HARNESS,
};
use crate::chat_status::WORKER_COSTS;
use crate::chat_thread::refuse_thread_report;
use crate::mcp::string_arg;
use crate::schedule_request::parse_schedule_args;
use crate::schedule_worker::{is_scheduled_worker_id, WORKER_ID_PREFIX};
use crate::watch_request::parse_watch_args;
use crate::watch_tools::parse_stop_args;
use serde_json::{json, Value};

const REPO_DESCRIPTION: &str = "Folder inside the chat's start folder, absolute or relative. Defaults to the start folder. Outside Git the worker runs in place.";
const LANE_DESCRIPTION: &str = "An existing worktree to reuse, as its absolute path or its branch name in repo. No new worktree or worker branch is made, and close_worker never removes it. Incompatible with in_place=true.";

pub fn command_definitions() -> [Value; 5] {
    [
        json!({
            "name": "spawn_worker",
            "description": "Start a worker agent. In Git the default is a separate worktree on worker/<id>. In plain folders it runs in place. Shared edits persist after close. Only when the person asked for it in their latest message. When the worker needs a pasted image, copy its [Image #N: <path>] reference verbatim into task.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "Short id such as a ticket key: letters, digits and dashes."},
                    "task": {"type": "string", "description": "What the worker should do, in the person's terms. Keep [Image #N: <path>] references verbatim."},
                    "harness": {"type": "string", "enum": HarnessId::ALL.map(HarnessId::as_str), "description": harness_description()},
                    "ticket": {"type": "string", "description": "Tracker ticket key such as GUZ-918: letters, digits and dashes. Defaults to the worker id when the id is <KEY>-<digits> for a team key in the [tickets] ralph config."},
                    "repo": {"type": "string", "description": REPO_DESCRIPTION},
                    "lane": {"type": "string", "description": LANE_DESCRIPTION},
                    "in_place": {"type": "boolean", "description": "Use the exact chat folder or repo on its current branch, even inside Git. No lane, worker snapshots or isolation. Only attended claude, codex and agy workers. Default false."},
                    "phase": {"type": "string", "enum": WorkPhase::ALL.map(WorkPhase::as_str), "description": "What this worker does: plan, build, fix or live-check. Recorded in the lifecycle log. Omit when none fits."},
                    "model": {"type": "string", "description": "claude: any model name or alias; default [claude] model in the ralph config, else claude's own default. opencode: provider/model; default [opencode] model in the ralph config, else openai/gpt-6.1-sol. cursor: any model name or alias, passed to `agent -p --model`; default [cursor] model in the ralph config, else auto. codex: any model name or alias; default [codex] model in the ralph config, else codex's own default. agy: an advertised model slug; default [agy] model in the ralph config, else agy's own default."}
                },
                "required": ["id", "task"]
            }
        }),
        json!({
            "name": "reply",
            "description": "Send a message to a running worker. A plain message waits up to 5 s and returns one line: busy (a turn is running), reported (the worker reported), taken, not started (headless worker took the message, no turn yet), not delivered (the worker is not running), or no reaction. Only with what the person asked in their latest message, or, when a worker asks, with an answer the person already settled in the chat.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "The worker id."},
                    "text": {"type": "string", "description": "The message for the worker. Keep [Image #N: <path>] references verbatim when it needs the image."},
                    "request": {"type": "string", "description": "cursor, codex, claude and opencode workers: the request id of the waiting permission request this answers, from its blocked alert or the reply error; text is then one optionId. Required to answer a permission request; a stale or unknown id is refused."},
                    "interrupt": {"type": "boolean", "description": interrupt_description()}
                },
                "required": ["id", "text"]
            }
        }),
        json!({
            "name": "close_worker",
            "description": "Stop a worker of this chat. Keep shared folders and lanes. Remove a managed worktree and worker/<id> branch only if clean and merged or abandon is true. With a missing spawn record, only stop an owned worker. Refuse workers owned by another chat. Only when the person asked for it in their latest message.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "The worker id."},
                    "abandon": {"type": "boolean", "description": "Discard a managed worktree with its unmerged changes and drop unread reports on successful close. Shared files stay. Only when the person said so. Default false."}
                },
                "required": ["id"]
            }
        }),
        crate::watch_request::watch_definition(),
        crate::schedule_request::schedule_definition(),
    ]
}

pub fn parse_command(name: &str, args: &Value) -> Option<Result<Command, String>> {
    let parsed = match name {
        "spawn_worker" => string_arg(args, "task").and_then(|task| {
            let id = worker_id(args)?;
            if is_scheduled_worker_id(&id) {
                return Err(format!(
                    "Worker ids starting with '{WORKER_ID_PREFIX}' are reserved for scheduled workers."
                ));
            }
            if id == WORKER_COSTS {
                return Err(format!(
                    "Worker id '{WORKER_COSTS}' is reserved for /workers {WORKER_COSTS}."
                ));
            }
            let spawn = harness(args)?;
            Ok(Command::Spawn {
                id,
                task,
                harness: spawn.harness,
                model: spawn.model,
                ticket: ticket_arg(args)?,
                phase: phase_arg(args)?,
                target: target_arg(args)?,
            })
        }),
        "reply" => string_arg(args, "text").and_then(|text| {
            let id = worker_id(args)?;
            let interrupt = bool_flag(args, "interrupt")?;
            let request = args.get("request").and_then(Value::as_str).map(str::to_string);
            Ok(Command::Reply {
                id,
                text,
                interrupt,
                request,
            })
        }),
        "close_worker" => worker_id(args).and_then(|id| {
            Ok(Command::Close {
                id,
                abandon: bool_flag(args, "abandon")?,
            })
        }),
        "watch" => parse_watch_args(args).map(Command::Watch),
        "schedule" => parse_schedule_args(args).map(Command::Schedule),
        "watch_stop" => parse_stop_args(args).map(Command::WatchStop),
        _ => return None,
    };
    Some(parsed)
}

fn target_arg(args: &Value) -> Result<TargetRequest<String>, String> {
    let repo = path_arg(args, "repo")?;
    let lane = path_arg(args, "lane")?;
    if bool_flag(args, "in_place")? {
        if lane.is_some() {
            return Err("in_place=true cannot be combined with lane.".into());
        }
        Ok(TargetRequest::InPlace { dir: repo })
    } else {
        Ok(TargetRequest::from_paths(repo, lane))
    }
}

fn bool_flag(args: &Value, name: &str) -> Result<bool, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("{name} must be true or false.")),
    }
}

pub fn is_dashed_token(text: &str) -> bool {
    text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

const TICKET_MAX_LEN: usize = 64;

pub fn is_ticket_key(text: &str) -> bool {
    text.len() <= TICKET_MAX_LEN
        && is_dashed_token(text)
        && text.chars().any(|c| c.is_ascii_alphanumeric())
}

fn ticket_arg(args: &Value) -> Result<Option<String>, String> {
    match args.get("ticket") {
        None | Some(Value::Null) => Ok(None),
        Some(_) => {
            let ticket = string_arg(args, "ticket")?;
            if is_ticket_key(&ticket) {
                Ok(Some(ticket))
            } else {
                Err(format!(
                    "Ticket '{ticket}' may only use letters, digits and dashes, must include a letter or digit, and may be at most {TICKET_MAX_LEN} characters."
                ))
            }
        }
    }
}

fn path_arg(args: &Value, name: &str) -> Result<Option<String>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => string_arg(args, name).map(Some),
    }
}

fn phase_arg(args: &Value) -> Result<Option<WorkPhase>, String> {
    match args.get("phase") {
        None | Some(Value::Null) => Ok(None),
        Some(_) => {
            let phase = string_arg(args, "phase")?;
            WorkPhase::parse(&phase).map(Some).ok_or_else(|| {
                format!("Phase '{phase}' is not known. Use plan, build, fix, live-check.")
            })
        }
    }
}

fn worker_id(args: &Value) -> Result<String, String> {
    let id = string_arg(args, "id")?;
    refuse_thread_report(&id)?;
    if is_dashed_token(&id) {
        Ok(id)
    } else {
        Err(format!(
            "Worker id '{id}' may only use letters, digits and dashes."
        ))
    }
}

fn harness_description() -> String {
    let headless = HarnessId::ALL
        .into_iter()
        .map(|harness| {
            let caps = capabilities(harness);
            let partial = Feature::ALL
                .into_iter()
                .filter_map(|feature| match caps.support(feature) {
                    Support::Partial(reason) => Some(format!("{} ({reason})", feature.name())),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let unsupported = Feature::ALL
                .into_iter()
                .filter(|feature| caps.support(*feature) == Support::None)
                .map(|feature| feature.name().to_string())
                .collect::<Vec<_>>();
            let limits = [("partial", partial), ("unsupported", unsupported)]
                .into_iter()
                .filter(|(_, items)| !items.is_empty())
                .map(|(label, items)| format!("{label}: {}", items.join(", ")))
                .collect::<Vec<_>>()
                .join("; ");
            if limits.is_empty() {
                harness.as_str().to_string()
            } else {
                format!("{} ({limits})", harness.as_str())
            }
        })
        .collect::<Vec<_>>()
        .join(" | ");
    format!(
        "Agent to run. Default claude. A worker takes a reply as a new prompt between turns, or, with request, as the answer to a waiting permission request: {headless}."
    )
}

fn interrupt_description() -> String {
    let names = HarnessId::ALL
        .into_iter()
        .filter(|harness| capabilities(*harness).support(Feature::Interrupt) != Support::None)
        .map(HarnessId::as_str)
        .collect::<Vec<_>>();
    format!(
        "{} workers: cancel the running turn, if any, and run this message next. The result says whether a running turn was cancelled, or that the outcome is unknown if ralph chat does not confirm within 30 s. Default false.",
        join_names(&names)
    )
}

fn join_names(names: &[&str]) -> String {
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => last.to_string(),
        None => String::new(),
    }
}

fn harness_choices() -> String {
    let names = HarnessId::ALL.map(HarnessId::as_str);
    match names.split_last() {
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => String::new(),
    }
}

struct ParsedSpawn {
    harness: HarnessId,
    model: Option<String>,
}

fn claude_model(harness: HarnessId, model: &str) -> Result<(HarnessId, Option<String>), String> {
    if capabilities(harness).support(Feature::Model) == Support::None {
        Err(model_refusal(harness))
    } else if is_claude_model(model) {
        Ok((harness, Some(model.to_string())))
    } else {
        Err(format!(
            "Model '{model}' must be non-empty with no whitespace."
        ))
    }
}

fn harness(args: &Value) -> Result<ParsedSpawn, String> {
    let model = args.get("model").and_then(Value::as_str);
    let (harness, model) = match (args.get("harness").and_then(Value::as_str), model) {
        (None | Some("claude"), None) => Ok((HarnessId::Claude, None)),
        (None | Some("claude"), Some(model)) => claude_model(HarnessId::Claude, model),
        (Some(OPENCODE_HARNESS), None) => Ok((HarnessId::Opencode, None)),
        (Some(OPENCODE_HARNESS), Some(model)) if is_model_id(model) => {
            Ok((HarnessId::Opencode, Some(model.to_string())))
        }
        (Some(OPENCODE_HARNESS), Some(model)) => {
            Err(format!("Model '{model}' must look like provider/model."))
        }
        (Some(CODEX_HARNESS), None) => Ok((HarnessId::Codex, None)),
        (Some(CODEX_HARNESS), Some(model)) if is_token_model(model) => {
            Ok((HarnessId::Codex, Some(model.to_string())))
        }
        (Some(CODEX_HARNESS), Some(_)) => Err("Model must be non-empty with no whitespace.".into()),
        (Some("agy"), None) => Ok((HarnessId::Agy, None)),
        (Some("agy"), Some(model)) if is_token_model(model) => {
            Ok((HarnessId::Agy, Some(model.to_string())))
        }
        (Some("agy"), Some(_)) => Err("Model must be non-empty with no whitespace.".into()),
        (Some(CURSOR_HARNESS), None) => Ok((HarnessId::Cursor, None)),
        (Some(CURSOR_HARNESS), Some(model)) => {
            let spec = SpawnSpec {
                model: Some(model.to_string()),
            };
            match decide(&capabilities(HarnessId::Cursor), WorkerCommand::Spawn(spec)) {
                Err(WorkerEvent::Unsupported { reason, .. }) => Err(reason),
                Err(other) => Err(format!("{other:?}")),
                Ok(_) if is_cursor_model(model) => Ok((HarnessId::Cursor, Some(model.to_string()))),
                Ok(_) => Err(format!(
                    "Model '{model}' must be non-empty with no whitespace."
                )),
            }
        }
        (Some(other), _) => Err(format!(
            "Unknown harness '{other}'. Use {}.",
            harness_choices()
        )),
    }?;
    Ok(ParsedSpawn { harness, model })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch_tools::StopTarget;

    fn close_worker_definition() -> Value {
        command_definitions()
            .into_iter()
            .find(|tool| tool["name"] == "close_worker")
            .unwrap()
    }

    #[test]
    fn close_worker_takes_only_id_and_abandon() {
        let tool = close_worker_definition();
        let properties = tool["inputSchema"]["properties"].as_object().unwrap();
        let mut names: Vec<&str> = properties.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["abandon", "id"]);
    }

    #[test]
    fn the_close_tool_does_not_name_tmux() {
        let tool = close_worker_definition();
        let description = tool["description"].as_str().unwrap();
        assert!(!description.contains("tmux"), "{description}");
    }

    #[test]
    fn the_harness_parameter_does_not_name_tmux() {
        let definitions = command_definitions();
        let description = definitions[0]["inputSchema"]["properties"]["harness"]["description"]
            .as_str()
            .unwrap();
        assert!(
            description.contains("A worker takes a reply as a new prompt between turns"),
            "{description}"
        );
        assert!(!description.contains("tmux"), "{description}");
    }

    #[test]
    fn spawn_worker_model_description_names_the_codex_config_model() {
        let definitions = command_definitions();
        let description = definitions[0]["inputSchema"]["properties"]["model"]["description"]
            .as_str()
            .unwrap();
        assert!(
            description.contains("codex: any model name or alias; default [codex] model in the ralph config, else codex's own default"),
            "{description}"
        );
    }

    #[test]
    fn parse_command_reads_spawn_and_reply() {
        assert_eq!(
            parse_command("spawn_worker", &json!({"id": "GUZ-1", "task": "fix it"})),
            Some(Ok(Command::Spawn {
                id: "GUZ-1".into(),
                task: "fix it".into(),
                harness: HarnessId::Claude,
                model: None,
                ticket: None,
                phase: None,
                target: TargetRequest::default(),
            }))
        );
        assert_eq!(
            parse_command("reply", &json!({"id": "GUZ-1", "text": "merge"})),
            Some(Ok(Command::Reply {
                id: "GUZ-1".into(),
                text: "merge".into(),
                interrupt: false,
                request: None
            }))
        );
        assert_eq!(
            parse_command(
                "reply",
                &json!({"id": "GUZ-1", "text": "stop", "interrupt": true, "request": "7"})
            ),
            Some(Ok(Command::Reply {
                id: "GUZ-1".into(),
                text: "stop".into(),
                interrupt: true,
                request: Some("7".into())
            }))
        );
        assert_eq!(parse_command("zoom", &json!({})), None);
    }

    #[test]
    fn parse_command_reads_watch_stop_ids_and_all() {
        assert_eq!(
            parse_command("watch_stop", &json!({"ids": ["w1"]})),
            Some(Ok(Command::WatchStop(StopTarget::Ids(vec![
                "watch:w1".to_string()
            ]))))
        );
        assert_eq!(
            parse_command("watch_stop", &json!({"all": true})),
            Some(Ok(Command::WatchStop(StopTarget::All)))
        );
        assert!(parse_command("watch_stop", &json!({})).unwrap().is_err());
    }

    #[test]
    fn parse_command_reads_close_with_optional_abandon() {
        assert_eq!(
            parse_command("close_worker", &json!({"id": "GUZ-1"})),
            Some(Ok(Command::Close {
                id: "GUZ-1".into(),
                abandon: false
            }))
        );
        assert_eq!(
            parse_command("close_worker", &json!({"id": "GUZ-1", "abandon": true})),
            Some(Ok(Command::Close {
                id: "GUZ-1".into(),
                abandon: true
            }))
        );
        assert!(matches!(
            parse_command("close_worker", &json!({"id": "GUZ-1", "abandon": "yes"})),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_command("close_worker", &json!({"id": "../x"})),
            Some(Err(_))
        ));
    }

    fn spawn_ticket(extra: Value) -> Result<Option<String>, String> {
        let mut args = json!({"id": "A", "task": "t"});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        match parse_command("spawn_worker", &args) {
            Some(Ok(Command::Spawn { ticket, .. })) => Ok(ticket),
            Some(Ok(other)) => panic!("unexpected {other:?}"),
            Some(Err(e)) => Err(e),
            None => panic!("not a worker command"),
        }
    }

    fn spawn_phase(extra: Value) -> Result<Option<WorkPhase>, String> {
        let mut args = json!({"id": "A", "task": "t"});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        match parse_command("spawn_worker", &args) {
            Some(Ok(Command::Spawn { phase, .. })) => Ok(phase),
            Some(Ok(other)) => panic!("unexpected {other:?}"),
            Some(Err(e)) => Err(e),
            None => panic!("not a worker command"),
        }
    }

    fn spawn_target(extra: Value) -> Result<TargetRequest<String>, String> {
        let mut args = json!({"id": "A", "task": "t"});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        match parse_command("spawn_worker", &args) {
            Some(Ok(Command::Spawn { target, .. })) => Ok(target),
            Some(Ok(other)) => panic!("unexpected {other:?}"),
            Some(Err(e)) => Err(e),
            None => panic!("not a worker command"),
        }
    }

    #[test]
    fn in_place_must_be_boolean_and_cannot_name_a_lane() {
        for extra in [
            json!({"in_place":"true"}),
            json!({"in_place":1}),
            json!({"in_place":true,"lane":"feat"}),
            json!({"in_place":true,"repo":"r","lane":"feat"}),
        ] {
            assert!(spawn_target(extra).unwrap_err().contains("in_place"));
        }
        assert!(spawn_target(json!({"in_place":true,"repo":" "})).is_err());
        assert_eq!(
            spawn_target(json!({"in_place":null})),
            spawn_target(json!({}))
        );
        assert_eq!(
            spawn_target(json!({"in_place":false,"lane":"feat"})),
            spawn_target(json!({"lane":"feat"}))
        );
        assert_eq!(
            command_definitions()[0]["inputSchema"]["properties"]["in_place"]["type"],
            "boolean"
        );
    }

    #[test]
    fn spawn_reads_repo_and_lane() {
        assert_eq!(spawn_target(json!({})), Ok(TargetRequest::default()));
        assert_eq!(
            spawn_target(json!({"repo": "vntana-model-ops", "lane": "feat-x"})),
            Ok(TargetRequest::Lane {
                repo: Some("vntana-model-ops".into()),
                lane: "feat-x".into()
            })
        );
        assert_eq!(
            spawn_target(json!({"lane": "/p/r/.worktrees/feat"})),
            Ok(TargetRequest::Lane {
                repo: None,
                lane: "/p/r/.worktrees/feat".into()
            })
        );
        assert_eq!(
            spawn_target(json!({"repo": null})),
            Ok(TargetRequest::default())
        );
    }

    #[test]
    fn spawn_refuses_a_bad_repo_or_lane() {
        for extra in [
            json!({"repo": 3}),
            json!({"repo": ""}),
            json!({"repo": "  "}),
            json!({"lane": false}),
            json!({"lane": ""}),
        ] {
            let error = spawn_target(extra.clone()).unwrap_err();
            assert!(
                error.contains("repo") || error.contains("lane"),
                "{extra} {error}"
            );
        }
    }

    #[test]
    fn spawn_worker_schema_lists_repo_and_lane() {
        let properties = &command_definitions()[0]["inputSchema"]["properties"];
        assert_eq!(properties["repo"]["type"], "string");
        assert_eq!(properties["lane"]["type"], "string");
        assert!(properties["lane"]["description"]
            .as_str()
            .unwrap()
            .contains("close_worker never removes it"));
    }

    #[test]
    fn spawn_reads_the_phase() {
        assert_eq!(spawn_phase(json!({})), Ok(None));
        assert_eq!(spawn_phase(json!({"phase": null})), Ok(None));
        assert_eq!(
            spawn_phase(json!({"phase": "fix"})),
            Ok(Some(WorkPhase::Fix))
        );
        assert_eq!(
            spawn_phase(json!({"phase": "live-check"})),
            Ok(Some(WorkPhase::LiveCheck))
        );
    }

    #[test]
    fn spawn_refuses_an_unknown_or_mistyped_phase() {
        for bad in [json!("live check"), json!("Plan"), json!(""), json!(3)] {
            let refused = spawn_phase(json!({ "phase": bad }));
            assert!(
                matches!(&refused, Err(message) if message.contains("plan, build, fix, live-check") || message.contains("string")),
                "{bad}: {refused:?}"
            );
        }
    }

    #[test]
    fn spawn_refuses_the_reserved_scheduled_prefix() {
        let refused = parse_command("spawn_worker", &json!({"id": "sched-a", "task": "t"}));
        assert!(matches!(refused, Some(Err(message)) if message.contains("reserved")));
        assert!(matches!(
            parse_command("spawn_worker", &json!({"id": "scheduled", "task": "t"})),
            Some(Ok(Command::Spawn { .. }))
        ));
    }

    #[test]
    fn spawn_refuses_the_costs_id() {
        let refused = parse_command("spawn_worker", &json!({"id": "costs", "task": "t"}));
        assert!(matches!(refused, Some(Err(message)) if message.contains("costs")));
        assert!(matches!(
            parse_command("spawn_worker", &json!({"id": "costs2", "task": "t"})),
            Some(Ok(Command::Spawn { .. }))
        ));
    }

    #[test]
    fn spawn_reads_an_optional_ticket() {
        assert_eq!(spawn_ticket(json!({})), Ok(None));
        assert_eq!(spawn_ticket(json!({"ticket": null})), Ok(None));
        assert_eq!(
            spawn_ticket(json!({"ticket": "GUZ-918"})),
            Ok(Some("GUZ-918".to_string()))
        );
    }

    #[test]
    fn a_bad_ticket_is_refused() {
        for ticket in [
            json!(""),
            json!("  "),
            json!(5),
            json!("a b"),
            json!("../x"),
        ] {
            assert!(spawn_ticket(json!({"ticket": ticket})).is_err());
        }
    }

    #[test]
    fn a_ticket_is_capped_at_64_characters() {
        let longest = "a".repeat(64);
        assert_eq!(
            spawn_ticket(json!({"ticket": longest.clone()})),
            Ok(Some(longest))
        );
        assert!(spawn_ticket(json!({"ticket": "a".repeat(65)})).is_err());
    }

    #[test]
    fn a_ticket_needs_a_letter_or_digit() {
        assert!(spawn_ticket(json!({"ticket": "-"})).is_err());
        assert!(spawn_ticket(json!({"ticket": "---"})).is_err());
        assert_eq!(
            spawn_ticket(json!({"ticket": "-7-"})),
            Ok(Some("-7-".to_string()))
        );
    }

    #[test]
    fn the_spawn_schema_lists_ticket_as_optional() {
        let [spawn, ..] = command_definitions();
        let schema = &spawn["inputSchema"];
        assert_eq!(schema["properties"]["ticket"]["type"], "string");
        assert_eq!(schema["required"], json!(["id", "task"]));
    }

    #[test]
    fn schedule_parses_into_a_schedule_command() {
        let args = json!({"id": "a", "command": "c", "after": "5m"});
        assert!(matches!(
            parse_command("schedule", &args),
            Some(Ok(Command::Schedule(_)))
        ));
        assert!(matches!(
            parse_command("schedule", &json!({"id": "a", "command": "c"})),
            Some(Err(_))
        ));
    }

    #[test]
    fn the_schedule_definition_is_listed() {
        assert!(command_definitions()
            .iter()
            .any(|definition| definition["name"] == "schedule"));
    }

    fn spawn_harness(args: Value) -> Result<(HarnessId, Option<String>), String> {
        let mut args = args;
        args["id"] = json!("A");
        args["task"] = json!("t");
        match parse_command("spawn_worker", &args) {
            Some(Ok(Command::Spawn { harness, model, .. })) => Ok((harness, model)),
            Some(Ok(other)) => panic!("unexpected {other:?}"),
            Some(Err(e)) => Err(e),
            None => panic!("not a worker command"),
        }
    }

    #[test]
    fn spawn_harness_defaults_to_claude_and_opencode_without_model() {
        assert_eq!(spawn_harness(json!({})), Ok((HarnessId::Claude, None)));
        assert_eq!(
            spawn_harness(json!({"harness": "claude"})),
            Ok((HarnessId::Claude, None))
        );
        assert_eq!(
            spawn_harness(json!({"harness": "opencode"})),
            Ok((HarnessId::Opencode, None))
        );
        assert_eq!(
            spawn_harness(json!({"harness": "opencode", "model": "openai/gpt-5.6-luna"})),
            Ok((HarnessId::Opencode, Some("openai/gpt-5.6-luna".into())))
        );
    }

    #[test]
    fn spawn_harness_rejects_bad_choices() {
        for args in [
            json!({"harness": "gemini"}),
            json!({"harness": "claude-headless"}),
            json!({"harness": "tmux"}),
            json!({"harness": "codex", "model": "two words"}),
            json!({"model": "two words"}),
            json!({"harness": "claude", "model": ""}),
            json!({"harness": "opencode", "model": "gpt-6.1-sol"}),
            json!({"harness": "opencode", "model": "openai/"}),
            json!({"harness": "opencode", "model": "/sol"}),
            json!({"harness": "cursor", "model": ""}),
            json!({"harness": "cursor", "model": "two words"}),
        ] {
            assert!(spawn_harness(args.clone()).is_err(), "{args}");
        }
    }

    #[test]
    fn spawn_worker_schema_lists_only_headless_harnesses() {
        let [spawn, ..] = command_definitions();
        assert_eq!(
            spawn["inputSchema"]["properties"]["harness"]["enum"],
            json!(["agy", "opencode", "cursor", "codex", "claude"])
        );
    }

    #[test]
    fn spawn_worker_refuses_claude_tmux() {
        let refusal = "Unknown harness 'claude-tmux'. Use agy, opencode, cursor, codex or claude.";
        for args in [
            json!({"harness": "claude-tmux"}),
            json!({"harness": "claude-tmux", "model": "haiku"}),
        ] {
            assert_eq!(spawn_harness(args), Err(refusal.to_string()));
        }
    }

    #[test]
    fn spawn_harness_accepts_a_claude_model() {
        assert_eq!(
            spawn_harness(json!({"harness": "claude", "model": "haiku"})),
            Ok((HarnessId::Claude, Some("haiku".into())))
        );
    }

    #[test]
    fn spawn_harness_accepts_a_cursor_model_when_the_capability_allows() {
        assert_eq!(
            spawn_harness(json!({"harness": "cursor", "model": "gpt-5"})),
            Ok((HarnessId::Cursor, Some("gpt-5".into())))
        );
    }

    #[test]
    fn spawn_harness_model_follows_capability_matrix() {
        for harness in HarnessId::ALL {
            let model = "openai/gpt-6.1-sol";
            let expected = if capabilities(harness).support(Feature::Model) != Support::None {
                Ok((harness, Some(model.to_string())))
            } else {
                Err(model_refusal(harness))
            };
            assert_eq!(
                spawn_harness(json!({"harness": harness.as_str(), "model": model})),
                expected
            );
        }
    }

    #[test]
    fn harness_description_follows_capability_matrix() {
        let text = harness_description();
        let (_, list) = text.split_once("request: ").unwrap();
        let entries = list.trim_end_matches('.').split(" | ").collect::<Vec<_>>();
        let headless = HarnessId::ALL.into_iter().collect::<Vec<_>>();
        assert_eq!(entries.len(), headless.len());
        for (harness, entry) in headless.into_iter().zip(entries) {
            assert!(entry.starts_with(harness.as_str()));
            for feature in Feature::ALL {
                let expected = match capabilities(harness).support(feature) {
                    Support::Full => continue,
                    Support::Partial(reason) => format!("{} ({reason})", feature.name()),
                    Support::None => feature.name().to_string(),
                };
                assert!(entry.contains(&expected), "{harness:?} {feature:?}");
            }
        }
    }

    #[test]
    fn harness_description_lists_codex_limits_as_partial() {
        let text = harness_description();
        let codex = text
            .split(" | ")
            .find(|entry| entry.starts_with("codex"))
            .unwrap();
        assert!(!codex.contains("interrupt ("));
        assert!(codex.contains("resume (needs saved history"));
        assert!(!codex.contains("close ("));
        assert!(!codex.contains("heartbeat ("));
        assert!(!codex.contains("unsupported"));
        assert!(!text.contains("partial or unsupported"));
    }

    #[test]
    fn interrupt_description_names_every_interruptible_harness() {
        let [_, reply, ..] = command_definitions();
        let text = reply["inputSchema"]["properties"]["interrupt"]["description"]
            .as_str()
            .unwrap()
            .to_string();
        let words = text
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .collect::<Vec<_>>();
        let interruptible = HarnessId::ALL
            .into_iter()
            .filter(|harness| capabilities(*harness).support(Feature::Interrupt) != Support::None)
            .collect::<Vec<_>>();
        assert!(interruptible.contains(&HarnessId::Claude));
        for harness in HarnessId::ALL {
            assert_eq!(
                words.contains(&harness.as_str()),
                interruptible.contains(&harness),
                "{harness:?}"
            );
        }
    }

    #[test]
    fn join_names_uses_commas_and_a_final_and() {
        assert_eq!(join_names(&[]), "");
        assert_eq!(join_names(&["a"]), "a");
        assert_eq!(join_names(&["a", "b"]), "a and b");
        assert_eq!(join_names(&["a", "b", "c"]), "a, b and c");
    }

    #[test]
    fn parse_command_rejects_ids_unsafe_for_paths_and_tmux() {
        for id in ["../x", "a b", "a:b", "a/b"] {
            assert!(matches!(
                parse_command("reply", &json!({"id": id, "text": "t"})),
                Some(Err(_))
            ));
        }
    }

    #[test]
    fn reply_and_close_refuse_a_merged_thread_report() {
        let refusal = "thread:auth is a merged thread's digest, not a worker; there is nothing to reply to, nudge or close.";
        for (name, args) in [
            ("reply", json!({"id": "thread:auth", "text": "ok"})),
            ("close_worker", json!({"id": "thread:auth"})),
        ] {
            assert_eq!(
                parse_command(name, &args),
                Some(Err(refusal.to_string())),
                "{name}"
            );
        }
    }

    #[test]
    fn agy_is_offered_and_accepted_for_spawn() {
        assert!(harness_choices().contains("agy"));
        assert!(
            command_definitions()[0]["inputSchema"]["properties"]["harness"]["enum"]
                .as_array()
                .is_some_and(|values| values.contains(&json!("agy")))
        );
        assert_eq!(
            spawn_harness(json!({"harness": "agy"})),
            Ok((HarnessId::Agy, None))
        );
    }

    #[test]
    fn agy_accepts_explicit_model() {
        assert!(matches!(
            parse_command(
                "spawn_worker",
                &json!({"id": "a", "task": "t", "harness": "agy", "model": "gemini-4-neon-high"})
            ),
            Some(Ok(_))
        ));
    }
}
