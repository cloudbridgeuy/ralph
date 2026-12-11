use crate::worker::{
    classes_label, BlockedContent, Choice, Classes, PermissionOption, ALLOW_ALWAYS, ALLOW_ONCE,
};
use serde_json::Value;

const DENY: &str = "deny";
const MAX_DETAIL_LINES: usize = 6;
const MAX_LINE_CHARS: usize = 240;
const SKIP_KEYS: &[&str] = &[
    "WaitMsBeforeAsync",
    "toolSummary",
    "description",
    "SafeToAutoRun",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardContext<'a> {
    pub thread: Option<&'a str>,
    pub worker: &'a str,
    pub missing: Classes,
    pub show_fallback: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionCard {
    pub header: String,
    pub detail_lines: Vec<String>,
    pub keys_hint: Option<String>,
    pub fallback: Option<String>,
}

impl PermissionCard {
    pub fn plain(&self) -> String {
        let mut lines = Vec::with_capacity(2 + self.detail_lines.len());
        lines.push(format!("\u{2502} {}", self.header));
        lines.extend(self.detail_lines.iter().map(|d| format!("\u{2502}   {d}")));
        lines.extend(self.keys_hint.iter().map(|k| format!("\u{2502}   {k}")));
        lines.extend(self.fallback.iter().map(|f| format!("\u{2502}   {f}")));
        lines.join("\n")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmKey {
    Confirm,
    Cancel,
}

pub fn sanitize_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

pub fn encode_summary_detail(summary: &str, detail: Option<&str>) -> String {
    let head = sanitize_inline(summary.trim());
    let Some(detail) = detail.map(str::trim).filter(|d| !d.is_empty()) else {
        return head;
    };
    let clean = sanitize_inline(detail);
    if clean == head {
        head
    } else {
        format!("{head}\n{clean}")
    }
}

pub fn split_summary_detail(text: &str) -> (&str, Option<&str>) {
    match text.split_once('\n') {
        Some((head, rest)) if !rest.trim().is_empty() => (head, Some(rest)),
        Some((head, _)) => (head, None),
        None => (text, None),
    }
}

pub fn always_option_name(missing: Classes) -> String {
    let label = classes_label(missing);
    if label.is_empty() {
        "Always allow".into()
    } else {
        format!("Always allow {label}")
    }
}

pub fn gate_options(missing: Classes) -> Vec<PermissionOption> {
    let opt = |id: &str, name: String, kind: &str| PermissionOption {
        option_id: id.into(),
        name,
        kind: kind.into(),
    };
    vec![
        opt(ALLOW_ONCE, "Allow once".into(), "allow_once"),
        opt(DENY, "Deny".into(), "reject_once"),
        opt(ALLOW_ALWAYS, always_option_name(missing), "allow_always"),
    ]
}

pub fn missing_from_options(options: &[PermissionOption]) -> Classes {
    let rest = options
        .iter()
        .find(|o| o.option_id == ALLOW_ALWAYS)
        .and_then(|o| o.name.strip_prefix("Always allow "))
        .unwrap_or_default();
    Classes {
        writes: rest.contains("writes"),
        spend: rest.contains("spend"),
    }
}

fn non_empty_str<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| value.get(*k)?.as_str().map(str::trim))
        .filter(|s| !s.is_empty())
}

fn compact_input_fields(input: &Value) -> Option<String> {
    let parts: Vec<String> = input
        .as_object()?
        .iter()
        .filter(|(k, _)| !SKIP_KEYS.contains(&k.as_str()))
        .map(|(k, v)| {
            let val = match v {
                Value::String(s) => sanitize_inline(s),
                other => sanitize_inline(&other.to_string()),
            };
            format!("{}={val}", sanitize_inline(k))
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
}

pub fn extract_summary_detail(tool: &str, title: &str, input: &Value) -> (String, Option<String>) {
    let command = non_empty_str(input, &["CommandLine", "command"]);
    let path = non_empty_str(input, &["file_path", "TargetFile", "path"]);
    let human = non_empty_str(input, &["toolSummary", "description"]);
    let title = title.trim();
    let title_ok = !title.is_empty() && title != tool && Some(title) != command;
    let summary = human
        .or_else(|| title_ok.then_some(title))
        .or(command)
        .or(path)
        .or((!title.is_empty()).then_some(title))
        .unwrap_or(tool);
    let summary = sanitize_inline(summary);
    let detail = command
        .or(path)
        .map(sanitize_inline)
        .or_else(|| compact_input_fields(input))
        .filter(|d| !d.is_empty() && d != &summary);
    (summary, detail)
}

fn truncate_line(line: &str) -> String {
    let total = line.chars().count();
    if total <= MAX_LINE_CHARS {
        return line.into();
    }
    let prefix: String = line.chars().take(MAX_LINE_CHARS).collect();
    format!("{prefix}\u{2026} (+{} chars)", total - MAX_LINE_CHARS)
}

fn format_detail_lines(detail: &str) -> Vec<String> {
    let mut parts: Vec<String> = detail
        .split(" && ")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .enumerate()
        .map(|(i, s)| {
            truncate_line(&if i == 0 {
                s.into()
            } else {
                format!("  && {s}")
            })
        })
        .collect();
    if parts.len() <= MAX_DETAIL_LINES {
        return parts;
    }
    let hidden: usize = parts[MAX_DETAIL_LINES..]
        .iter()
        .map(|s| s.chars().count())
        .sum();
    parts.truncate(MAX_DETAIL_LINES);
    parts.push(format!("\u{2026} (+{hidden} chars)"));
    parts
}

fn keys_hint_for(offered: &[&str], missing: Classes) -> Option<String> {
    if offered.is_empty()
        || offered
            .iter()
            .any(|id| !matches!(*id, ALLOW_ONCE | DENY | ALLOW_ALWAYS))
    {
        return None;
    }
    let mut items = Vec::new();
    if offered.contains(&ALLOW_ONCE) {
        items.push("[y] allow once".into());
    }
    if offered.contains(&DENY) {
        items.push("[n] deny".into());
    }
    if offered.contains(&ALLOW_ALWAYS) {
        let label = classes_label(missing);
        items.push(if label.is_empty() {
            "[a] always allow".into()
        } else {
            format!("[a] always allow {label}")
        });
    }
    (!items.is_empty()).then(|| items.join(" \u{b7} "))
}

pub fn permission_card(content: &BlockedContent, ctx: &CardContext<'_>) -> PermissionCard {
    let label = ctx
        .thread
        .map_or_else(|| ctx.worker.into(), |t| format!("{t}/{}", ctx.worker));
    let tool = sanitize_inline(&content.tool);
    let (raw_head, raw_detail) = split_summary_detail(&content.summary);
    let head = sanitize_inline(raw_head.trim());
    let header = if head.is_empty() || head == tool {
        format!("Permission ({label} \u{b7} {tool})")
    } else {
        format!("Permission ({label} \u{b7} {tool}): {head}")
    };
    let detail_lines = raw_detail
        .map(sanitize_inline)
        .filter(|d| !d.is_empty() && d != &head)
        .map(|d| format_detail_lines(&d))
        .unwrap_or_default();
    let offered: Vec<&str> = content
        .options
        .iter()
        .map(|o| o.option_id.as_str())
        .collect();
    let missing = if ctx.missing == Classes::default() {
        missing_from_options(&content.options)
    } else {
        ctx.missing
    };
    let keys_hint = keys_hint_for(&offered, missing);
    let fallback = (ctx.show_fallback || keys_hint.is_none()).then(|| {
        let id = sanitize_inline(&content.request_id);
        match offered.is_empty() {
            true => format!("/answer {} {id}", ctx.worker),
            false => format!("/answer {} {id} {}", ctx.worker, offered.join("|")),
        }
    });
    PermissionCard {
        header,
        detail_lines,
        keys_hint,
        fallback,
    }
}

pub fn single_key_choice(bytes: &[u8]) -> Option<Choice> {
    match bytes {
        [b'y'] | [b'Y'] => Some(Choice::AllowOnce),
        [b'n'] | [b'N'] => Some(Choice::Deny),
        [b'a'] | [b'A'] => Some(Choice::AllowAlways),
        _ => None,
    }
}

pub fn confirm_always_key(bytes: &[u8]) -> Option<ConfirmKey> {
    match bytes {
        [b'a'] | [b'A'] | [b'y'] | [b'Y'] => Some(ConfirmKey::Confirm),
        [b'n'] | [b'N'] | [0x1b] => Some(ConfirmKey::Cancel),
        _ => None,
    }
}

pub fn always_confirm_prompt(missing: Classes) -> String {
    let label = classes_label(missing);
    if label.is_empty() {
        "Always allow? [a/y] confirm \u{b7} [Esc/n] cancel".into()
    } else {
        format!("Always allow {label}? [a/y] confirm \u{b7} [Esc/n] cancel")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn permission_card_surfaces_tool_summary_and_deduplicates_command() {
        let input = json!({
            "CommandLine": "git status && git log -n 5",
            "WaitMsBeforeAsync": 5000,
            "toolSummary": "Check git status"
        });
        let (summary, detail) =
            extract_summary_detail("run_command", "git status && git log -n 5", &input);
        assert_eq!(summary, "Check git status");
        assert_eq!(detail.as_deref(), Some("git status && git log -n 5"));
        let content = BlockedContent {
            request_id: "fc4a5fb665d62fd766071cfb1cf83852".into(),
            tool: "run_command".into(),
            summary: encode_summary_detail(&summary, detail.as_deref()),
            options: gate_options(Classes::default()),
            pending: Vec::new(),
        };
        let card = permission_card(
            &content,
            &CardContext {
                thread: None,
                worker: "@chat",
                missing: Classes::default(),
                show_fallback: false,
            },
        );
        assert_eq!(
            card.plain(),
            "\u{2502} Permission (@chat \u{b7} run_command): Check git status\n\
             \u{2502}   git status\n\
             \u{2502}     && git log -n 5\n\
             \u{2502}   [y] allow once \u{b7} [n] deny \u{b7} [a] always allow"
        );
    }

    #[test]
    fn permission_card_shows_fallback_for_custom_options_and_round_trips_missing() {
        let content = BlockedContent {
            request_id: "r1".into(),
            tool: "Bash".into(),
            summary: "ls".into(),
            options: vec![PermissionOption {
                option_id: "accept".into(),
                name: "Accept".into(),
                kind: "allow_once".into(),
            }],
            pending: Vec::new(),
        };
        let card = permission_card(
            &content,
            &CardContext {
                thread: Some("side"),
                worker: "w1",
                missing: Classes::default(),
                show_fallback: false,
            },
        );
        assert!(card.keys_hint.is_none());
        assert_eq!(card.fallback.as_deref(), Some("/answer w1 r1 accept"));
        for missing in [
            Classes::default(),
            Classes {
                writes: true,
                spend: false,
            },
            Classes {
                writes: false,
                spend: true,
            },
            Classes {
                writes: true,
                spend: true,
            },
        ] {
            assert_eq!(missing_from_options(&gate_options(missing)), missing);
        }
    }

    #[test]
    fn single_key_choice_rejects_multi_byte_paste() {
        assert_eq!(single_key_choice(b"y"), Some(Choice::AllowOnce));
        assert_eq!(single_key_choice(b"N"), Some(Choice::Deny));
        assert_eq!(single_key_choice(b"a"), Some(Choice::AllowAlways));
        assert_eq!(single_key_choice(b"yes"), None);
        assert_eq!(single_key_choice(b"y\n"), None);
        assert_eq!(confirm_always_key(b"a"), Some(ConfirmKey::Confirm));
        assert_eq!(confirm_always_key(b"Y"), Some(ConfirmKey::Confirm));
        assert_eq!(confirm_always_key(b"\x1b"), Some(ConfirmKey::Cancel));
        assert_eq!(confirm_always_key(b"n"), Some(ConfirmKey::Cancel));
        assert_eq!(confirm_always_key(b"x"), None);
    }
}
