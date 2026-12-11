use crate::chat_memory::{nap_summary, worker_usage_record, CallReply, CallSite, LedgerRow};
use crate::retry::FailureKind;
use crate::stream::blocks::StreamProcessorResult;
use crate::wire::usage::{CacheTier, CacheWrite, Usage};
use crate::worker::ModelUsage;
use crate::worker_costs::long_prompt_call;
use serde_json::Value;
use std::fmt;

pub const FX_COMMAND: &str = "fx";
pub const MERGE_SYSTEM: &str = "Follow the user prompt exactly and return only the requested text.";
const CONTEXT_LIMITS: &str = "skill_catalog_bytes=0 skill_description_bytes=0 skill_file_bytes=0 \
    mcp_selected_schema_bytes=0 mcp_description_bytes=0 mcp_server_instructions_bytes=0";
const TOOL_PLACEMENTS: &str = "glob_files=toolbox grep_files=toolbox read_file=toolbox \
    write_file=toolbox edit_file=toolbox web_fetch=toolbox web_search=toolbox shell=toolbox \
    monitor=toolbox install_skill=toolbox subagent=toolbox ask_user_question=toolbox \
    read_tool_result=toolbox";
const CONFIG_OVERRIDES: &str = "context=false max_agent_steps=1 session_titles=false \
    experimental.hooks=false experimental.monitor=false experimental.sandbox_execution=false \
    auto_upgrade=false cache_warming=false prompt_history.enabled=false sound.turn_end=false \
    sound.attention_required=false rex_session_rename=false rex_resume_rule=false";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FxTokenError {
    Empty,
    LeadingDash,
    Whitespace,
    ControlChar,
}

impl fmt::Display for FxTokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "must be non-empty",
            Self::LeadingDash => "must not start with '-'",
            Self::Whitespace => "must not contain whitespace",
            Self::ControlChar => "must not contain control characters",
        })
    }
}

fn parse_cli_token(raw: &str) -> Result<String, FxTokenError> {
    match raw {
        "" => Err(FxTokenError::Empty),
        s if s.chars().any(char::is_whitespace) => Err(FxTokenError::Whitespace),
        s if s.chars().any(char::is_control) => Err(FxTokenError::ControlChar),
        s if s.starts_with('-') => Err(FxTokenError::LeadingDash),
        s => Ok(s.to_string()),
    }
}

macro_rules! fx_token { ($($name:ident),+) => {$(
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct $name(String);
    impl $name {
        pub fn parse(raw: &str) -> Result<Self, FxTokenError> { parse_cli_token(raw).map(Self) }
        pub fn as_str(&self) -> &str { &self.0 }
    }
)+}; }
fx_token!(FxProvider, FxModel, FxEffort);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FxSelection {
    pub provider: Option<FxProvider>,
    pub model: Option<FxModel>,
    pub effort: Option<FxEffort>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FxSystem<'a> {
    Merge,
    Instructions(&'a str),
}

impl<'a> FxSystem<'a> {
    pub fn as_str(self) -> &'a str {
        match self {
            Self::Instructions(s) if !s.trim().is_empty() => s,
            Self::Merge | Self::Instructions(_) => MERGE_SYSTEM,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FxAskOptions<'a> {
    pub provider: Option<&'a FxProvider>,
    pub model: Option<&'a FxModel>,
    pub effort: Option<&'a FxEffort>,
    pub system: FxSystem<'a>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FxFailure {
    Partial,
    CliError(String),
    NonZeroExit(i32),
    InvalidJson(String),
    EmptyReply,
}

impl fmt::Display for FxFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Partial => f.write_str("fx returned a partial response"),
            Self::CliError(msg) => write!(f, "fx failed: {msg}"),
            Self::NonZeroExit(code) => write!(f, "fx exited with status {code}"),
            Self::InvalidJson(msg) => write!(f, "invalid fx JSON output: {msg}"),
            Self::EmptyReply => f.write_str("fx returned no response"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FxOutcome {
    Reply(String),
    ToolUsed,
    Failed(FxFailure),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FxShot {
    pub outcome: FxOutcome,
    pub usage: Option<ModelUsage>,
    pub model: Option<FxModel>,
}

impl FxShot {
    pub fn diagnostic(&self) -> Option<String> {
        match &self.outcome {
            FxOutcome::Failed(f) => Some(f.to_string()),
            FxOutcome::Reply(_) | FxOutcome::ToolUsed => None,
        }
    }
}

fn push_pairs(args: &mut Vec<String>, flag: &str, values: &str) {
    for val in values.split_ascii_whitespace() {
        args.extend([flag.to_string(), val.to_string()]);
    }
}

pub fn fx_memory_args(opts: &FxAskOptions<'_>) -> Vec<String> {
    let mut args = vec!["--no-additional-dirs".to_string()];
    push_pairs(&mut args, "--context-limit", CONTEXT_LIMITS);
    push_pairs(&mut args, "--tool-placement", TOOL_PLACEMENTS);
    args.extend(
        "ask --permission-mode ask --no-save --no-color --json"
            .split(' ')
            .map(String::from),
    );
    for (flag, val) in [
        ("--provider", opts.provider.map(FxProvider::as_str)),
        ("--model", opts.model.map(FxModel::as_str)),
        ("--effort", opts.effort.map(FxEffort::as_str)),
        ("--system", Some(opts.system.as_str())),
    ] {
        if let Some(val) = val {
            args.extend([flag.to_string(), val.to_string()]);
        }
    }
    push_pairs(&mut args, "--config", CONFIG_OVERRIDES);
    args
}

fn map_fx_usage(raw: &Value, model: &str) -> Option<ModelUsage> {
    let (inp, out) = (raw["input_tokens"].as_u64(), raw["output_tokens"].as_u64());
    let (input_uncached, output) = (inp.unwrap_or(0), out.unwrap_or(0));
    let cache_read = raw["cache_read_tokens"].as_u64().unwrap_or(0);
    let write = raw["cache_write_tokens"].as_u64().unwrap_or(0);
    if (inp.is_none() && out.is_none()) || input_uncached + output + cache_read + write == 0 {
        return None;
    }
    let cache_writes = (write > 0)
        .then_some(CacheWrite {
            tier: CacheTier::Unspecified,
            tokens: write,
        })
        .into_iter()
        .collect();
    let usage = Usage {
        input_uncached,
        cache_read,
        cache_writes,
        output,
        reasoning: None,
        other: Vec::new(),
    };
    Some(ModelUsage {
        model: model.to_string(),
        long_prompt: long_prompt_call(model, &usage),
        usage,
    })
}

fn decode_outcome(value: &Value) -> FxOutcome {
    if value["partial"].as_bool() == Some(true) {
        return FxOutcome::Failed(FxFailure::Partial);
    }
    if let Some(msg) = value["error"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return FxOutcome::Failed(FxFailure::CliError(msg.to_string()));
    }
    if let Some(code) = value["exit_code"]
        .as_i64()
        .and_then(|c| i32::try_from(c).ok())
        .filter(|&c| c != 0)
    {
        return FxOutcome::Failed(FxFailure::NonZeroExit(code));
    }
    if ["tool_calls", "subagents"].iter().any(|k| {
        value
            .get(*k)
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
    }) {
        return FxOutcome::ToolUsed;
    }
    let reply = match value.get("final_output").and_then(Value::as_str) {
        Some(s) => Some(s.trim()),
        None => value["output"].as_str().map(str::trim),
    }
    .filter(|s| !s.is_empty());
    reply.map_or(FxOutcome::Failed(FxFailure::EmptyReply), |s| {
        FxOutcome::Reply(s.to_string())
    })
}

pub fn decode_fx_json(raw: &str, fallback_model: Option<&FxModel>) -> FxShot {
    let invalid = |msg: String| FxShot {
        outcome: FxOutcome::Failed(FxFailure::InvalidJson(msg)),
        usage: None,
        model: None,
    };
    let value = match serde_json::from_str::<Value>(raw.trim()) {
        Ok(v) if v.is_object() => v,
        Ok(_) => return invalid("expected a JSON object".into()),
        Err(err) => return invalid(err.to_string()),
    };
    let model = value["model"]
        .as_str()
        .map(str::trim)
        .and_then(|s| FxModel::parse(s).ok());
    let usage_model = model
        .as_ref()
        .or(fallback_model)
        .map_or("fx default", FxModel::as_str);
    FxShot {
        outcome: decode_outcome(&value),
        usage: map_fx_usage(&value["usage"], usage_model),
        model,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FxNapError {
    ToolUsed,
    Failed(FxFailure),
    Summary(String),
}
impl fmt::Display for FxNapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ToolUsed => f.write_str("fx called a tool during the memory pass"),
            Self::Failed(failure) => failure.fmt(f),
            Self::Summary(msg) => f.write_str(msg),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FxTagError {
    Interrupted,
    Outage,
    Failed(FxFailure),
}
impl fmt::Display for FxTagError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Interrupted => f.write_str("tagging was interrupted"),
            Self::Outage => f.write_str("the model is out; tagging stops until the next reply"),
            Self::Failed(failure) => failure.fmt(f),
        }
    }
}

pub fn fx_nap_reply(shot: &FxShot) -> Result<String, FxNapError> {
    match &shot.outcome {
        FxOutcome::ToolUsed => Err(FxNapError::ToolUsed),
        FxOutcome::Failed(failure) => Err(FxNapError::Failed(failure.clone())),
        FxOutcome::Reply(text) => nap_summary(0, Some(text)).map_err(FxNapError::Summary),
    }
}

pub fn fx_tag_reply(
    shot: &FxShot,
    failure: Option<FailureKind>,
    terminated: bool,
) -> Result<CallReply, FxTagError> {
    if terminated {
        return Err(FxTagError::Interrupted);
    }
    if failure == Some(FailureKind::Outage) {
        return Err(FxTagError::Outage);
    }
    match &shot.outcome {
        FxOutcome::Reply(text) => Ok(CallReply {
            text: text.clone(),
            exited_ok: true,
        }),
        FxOutcome::ToolUsed => Ok(CallReply {
            text: String::new(),
            exited_ok: false,
        }),
        FxOutcome::Failed(failure) => Err(FxTagError::Failed(failure.clone())),
    }
}

pub fn fx_usage_record(kind: CallSite, at: String, usage: &ModelUsage) -> LedgerRow {
    worker_usage_record(kind, at, None, FX_COMMAND, usage)
}

pub struct FxStream {
    fallback_model: Option<FxModel>,
    buf: String,
}
impl FxStream {
    pub fn new(fallback_model: Option<FxModel>) -> Self {
        Self {
            fallback_model,
            buf: String::new(),
        }
    }
    pub fn observe(&mut self, line: &str) {
        self.buf.push_str(line);
        self.buf.push('\n');
    }
    pub fn finish(self) -> (StreamProcessorResult, Option<String>) {
        let shot = decode_fx_json(&self.buf, self.fallback_model.as_ref());
        let diagnostic = shot.diagnostic();
        (
            StreamProcessorResult {
                fx: Some(shot),
                ..Default::default()
            },
            diagnostic,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fx_tokens_reject_empty_leading_dash_whitespace_and_controls() {
        for (raw, want) in [
            ("", FxTokenError::Empty),
            ("-g", FxTokenError::LeadingDash),
            ("a b", FxTokenError::Whitespace),
            ("a\x1bb", FxTokenError::ControlChar),
        ] {
            assert_eq!(FxProvider::parse(raw), Err(want));
            assert_eq!(FxModel::parse(raw), Err(want));
            assert_eq!(FxEffort::parse(raw), Err(want));
        }
        assert_eq!(FxProvider::parse("google").unwrap().as_str(), "google");
        assert_eq!(FxEffort::parse("low").unwrap().as_str(), "low");
        assert_eq!(FxModel::parse("a/b").unwrap().as_str(), "a/b");
    }

    #[test]
    fn fx_memory_args_strip_context_skills_mcp_hooks_and_move_all_13_tools() {
        let p = FxProvider::parse("google").unwrap();
        let m = FxModel::parse("gemini-4-hydrogen").unwrap();
        let e = FxEffort::parse("low").unwrap();
        let args = fx_memory_args(&FxAskOptions {
            provider: Some(&p),
            model: Some(&m),
            effort: Some(&e),
            system: FxSystem::Instructions("Rules"),
        });
        let (global, ask) = args.split_at(args.iter().position(|a| a == "ask").expect("ask"));
        let has = |s: &[String], k: &str, v: &str| s.windows(2).any(|w| w == [k, v]);
        let all = |s: &[String], k: &str, l: &str| l.split_ascii_whitespace().all(|v| has(s, k, v));
        assert!(global.iter().any(|a| a == "--no-additional-dirs"));
        assert!(all(global, "--context-limit", CONTEXT_LIMITS));
        assert!(all(global, "--tool-placement", TOOL_PLACEMENTS));
        assert!(all(ask, "--config", CONFIG_OVERRIDES));
        assert!(["--no-save", "--no-color", "--json"]
            .iter()
            .all(|f| ask.iter().any(|a| a == f)));
        assert!([
            ("--permission-mode", "ask"),
            ("--provider", "google"),
            ("--model", "gemini-4-hydrogen"),
            ("--effort", "low"),
            ("--system", "Rules"),
        ]
        .iter()
        .all(|(k, v)| has(ask, k, v)));
        let merge = fx_memory_args(&FxAskOptions {
            provider: None,
            model: None,
            effort: None,
            system: FxSystem::Merge,
        });
        assert!(has(&merge, "--system", MERGE_SYSTEM));
        assert!(!merge
            .iter()
            .any(|a| matches!(a.as_str(), "--provider" | "--model" | "--effort")));
    }

    #[test]
    fn decode_fx_json_enforces_outcome_precedence_and_usage_model() {
        use FxFailure::*;
        use FxOutcome::*;
        let fb = FxModel::parse("gemini-4-hydrogen").unwrap();
        let dec = |s| decode_fx_json(s, Some(&fb));
        assert!(matches!(dec("bad").outcome, Failed(InvalidJson(_))));
        let p = dec(
            r#"{"output":"x","final_output":"","partial":true,"exit_code":1,"error":"e","tool_calls":[{}],"usage":{"input_tokens":10,"output_tokens":2}}"#,
        );
        assert_eq!((p.outcome, p.usage.is_some()), (Failed(Partial), true));
        let c = dec(
            r#"{"final_output":"","exit_code":2,"model":"","error":"E","usage":{"input_tokens":null,"output_tokens":null}}"#,
        );
        assert_eq!(
            (c.outcome, c.usage, c.model),
            (Failed(CliError("E".into())), None, None)
        );
        for (raw, want) in [
            (
                r#"{"final_output":"ok","exit_code":7}"#,
                Failed(NonZeroExit(7)),
            ),
            (
                r#"{"final_output":"ok","exit_code":0,"tool_calls":[{}]}"#,
                ToolUsed,
            ),
            (
                r#"{"final_output":"ok","exit_code":0,"subagents":[{}]}"#,
                ToolUsed,
            ),
            (
                r#"{"output":"x","final_output":" ","exit_code":0}"#,
                Failed(EmptyReply),
            ),
        ] {
            assert_eq!(dec(raw).outcome, want, "{raw}");
        }
        let ok = dec(
            r#"{"final_output":"ok","exit_code":0,"model":"gemini-4-hydrogen","usage":{"input_tokens":500,"output_tokens":20,"cache_read_tokens":100,"cache_write_tokens":50}}"#,
        );
        assert_eq!((ok.outcome, ok.model), (Reply("ok".into()), Some(fb)));
        let u = &ok.usage.expect("usage").usage;
        assert_eq!((u.input_uncached, u.output, u.cache_read), (500, 20, 100));
        assert_eq!(u.cache_writes[0].tokens, 50);
    }

    #[test]
    fn fx_stream_nap_tag_and_usage_handle_replies_tools_and_errors() {
        let fb = FxModel::parse("gemini-4-hydrogen").unwrap();
        let mut st = FxStream::new(Some(fb.clone()));
        st.observe(r#"{"final_output":"```markdown\nClean\n```","exit_code":0,"model":"gemini-4-hydrogen","#);
        st.observe(r#""usage":{"input_tokens":50,"output_tokens":5}}"#);
        let (res, diag) = st.finish();
        assert_eq!(diag, None);
        let ok = res.fx.expect("fx shot");
        assert_eq!(fx_nap_reply(&ok), Ok("Clean".into()));
        let row = serde_json::to_value(fx_usage_record(
            CallSite::Nap,
            "t".into(),
            ok.usage.as_ref().unwrap(),
        ))
        .unwrap();
        assert_eq!(
            (&row["harness"], &row["cost_usd"]),
            (&serde_json::json!("fx"), &serde_json::Value::Null)
        );

        let tools = decode_fx_json(
            r#"{"final_output":"ok","exit_code":0,"tool_calls":[{}]}"#,
            None,
        );
        assert_eq!(fx_nap_reply(&tools), Err(FxNapError::ToolUsed));
        assert_eq!(
            fx_tag_reply(&tools, None, false),
            Ok(CallReply {
                text: String::new(),
                exited_ok: false
            })
        );
        let non_arr = decode_fx_json(r#"{"final_output":"not-json","exit_code":0}"#, None);
        assert_eq!(
            fx_tag_reply(&non_arr, None, false),
            Ok(CallReply {
                text: "not-json".into(),
                exited_ok: true
            })
        );
        assert_eq!(fx_tag_reply(&ok, None, true), Err(FxTagError::Interrupted));
        let cli = decode_fx_json(r#"{"exit_code":2,"error":"E"}"#, None);
        assert_eq!(
            fx_tag_reply(&cli, Some(FailureKind::Outage), false),
            Err(FxTagError::Outage)
        );
        assert_eq!(
            fx_tag_reply(&cli, None, false),
            Err(FxTagError::Failed(FxFailure::CliError("E".into())))
        );
    }
}
