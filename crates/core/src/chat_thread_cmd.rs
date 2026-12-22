use crate::chat_help::Command;
use crate::chat_memory::FxModel;
use crate::chat_spec::Keyword;
use crate::chat_switch::SwitchRequest;
use crate::chat_thread::{AutoMode, ThreadId, ThreadLabel, ThreadRef};
use crate::chat_thread_model::{parse_thread_model, parse_thread_model_for, ThreadHarness};

pub const VIEW_FLAG: &str = "--view";
pub const MERGED_FLAG: &str = "--merged";
const VIEW_ALIAS: &str = "--rebase";
const LS_USAGE: &str =
    "usage: /thread ls [--merged] lists active threads (open and parked); --merged lists merged threads.";
const CLOSE_USAGE: &str = "usage: /thread close [--merge | --drop] closes this thread's chat and asks main to merge or drop it; with no flag the stored choice is kept, else merge; run it in a thread's chat.";
pub const CLOSE_IN_MAIN: &str = "/thread close runs in a thread's chat. usage: /thread close [--merge | --drop]. In main, use /thread merge <name> or /thread drop <name>.";
const MAIN_USAGE: &str = "usage: /thread main takes no arguments and switches this chat to main.";
const SURF_USAGE: &str =
    "usage: /thread surf goes back to the thread before this one; it takes no arguments.";
const SWITCH_USAGE: &str =
    "usage: /thread switch <name> [--auto-merge | --auto-drop] [--model <model>] switches this chat to thread <name>; flags apply only to creation; /thread main returns to main.";
const PARK_USAGE: &str =
    "usage: /thread park <name> stops thread <name> from opening; run it in main's chat.";
const PULL_USAGE: &str =
    "usage: /thread pull <name> moves thread <name> to main's end; run it in main's chat.";
const REVIVE_USAGE: &str =
    "usage: /thread revive <name> lets parked thread <name> open again; run it in main's chat.";
const OPEN_USAGE: &str =
    "usage: /thread open <name> [--auto-merge | --auto-drop] [--model <model>] opens thread <name> in a new Rex block next to this chat; --auto-merge or --auto-drop (one at most) finishes it on its own; --model <model> sets the model its chat runs on.";
const DROP_USAGE: &str =
    "usage: /thread drop <name> deletes thread <name> after a y/n; run it in main's chat.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadSub {
    Close,
    Drop,
    Ls,
    Main,
    Merge,
    Open,
    Park,
    Pull,
    Revive,
    Surf,
    Switch,
}

impl Keyword for ThreadSub {
    const ALL: &'static [Self] = &[
        ThreadSub::Close,
        ThreadSub::Drop,
        ThreadSub::Ls,
        ThreadSub::Main,
        ThreadSub::Merge,
        ThreadSub::Open,
        ThreadSub::Park,
        ThreadSub::Pull,
        ThreadSub::Revive,
        ThreadSub::Surf,
        ThreadSub::Switch,
    ];

    fn word(self) -> &'static str {
        match self {
            ThreadSub::Close => "close",
            ThreadSub::Drop => "drop",
            ThreadSub::Ls => "ls",
            ThreadSub::Main => "main",
            ThreadSub::Merge => "merge",
            ThreadSub::Open => "open",
            ThreadSub::Park => "park",
            ThreadSub::Pull => "pull",
            ThreadSub::Revive => "revive",
            ThreadSub::Surf => "surf",
            ThreadSub::Switch => "switch",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseFlag {
    Merge,
    Drop,
}

impl Keyword for CloseFlag {
    const ALL: &'static [Self] = &[CloseFlag::Merge, CloseFlag::Drop];

    fn word(self) -> &'static str {
        match self {
            CloseFlag::Merge => "--merge",
            CloseFlag::Drop => "--drop",
        }
    }
}

impl CloseFlag {
    fn mode(self) -> AutoMode {
        match self {
            CloseFlag::Merge => AutoMode::Merge,
            CloseFlag::Drop => AutoMode::Drop,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenFlag {
    AutoMerge,
    AutoDrop,
    Model,
    New,
}

impl Keyword for OpenFlag {
    const ALL: &'static [Self] = &[
        OpenFlag::AutoMerge,
        OpenFlag::AutoDrop,
        OpenFlag::Model,
        OpenFlag::New,
    ];

    fn word(self) -> &'static str {
        match self {
            OpenFlag::AutoMerge => "--auto-merge",
            OpenFlag::AutoDrop => "--auto-drop",
            OpenFlag::Model => "--model",
            OpenFlag::New => "--new",
        }
    }
}

impl OpenFlag {
    pub fn excludes(self, other: Self) -> bool {
        match self {
            OpenFlag::AutoMerge | OpenFlag::AutoDrop => {
                matches!(other, OpenFlag::AutoMerge | OpenFlag::AutoDrop)
            }
            OpenFlag::Model => other == OpenFlag::Model,
            OpenFlag::New => other == OpenFlag::New,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LsFlag {
    Merged,
}

impl Keyword for LsFlag {
    const ALL: &'static [Self] = &[LsFlag::Merged];

    fn word(self) -> &'static str {
        match self {
            LsFlag::Merged => MERGED_FLAG,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeFlag {
    View,
}

impl Keyword for MergeFlag {
    const ALL: &'static [Self] = &[MergeFlag::View];

    fn word(self) -> &'static str {
        match self {
            MergeFlag::View => VIEW_FLAG,
        }
    }
}

impl MergeFlag {
    pub fn typed(word: &str) -> Option<Self> {
        Self::parse(word).or_else(|| (word == VIEW_ALIAS).then_some(MergeFlag::View))
    }
}

pub fn split_args(args: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut in_quotes = false;
    let mut chars = args.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                in_word = true;
            }
            '\\' if in_quotes => match chars.next() {
                Some(next @ ('"' | '\\')) => current.push(next),
                Some(next) => {
                    current.push('\\');
                    current.push(next);
                }
                None => return Err("unclosed quote in /thread arguments.".to_string()),
            },
            c if c.is_whitespace() && !in_quotes => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            c => {
                current.push(c);
                in_word = true;
            }
        }
    }
    if in_quotes {
        return Err("unclosed quote in /thread arguments.".to_string());
    }
    if in_word {
        words.push(current);
    }
    Ok(words)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadOp<T = ThreadRef> {
    Ls { merged: bool },
    Open(OpenOpts<T>),
    Pull(T),
    Park(T),
    Revive(T),
    Drop(T),
    Merge { name: T, view: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenOpts<T = ThreadRef> {
    pub name: T,
    pub new: bool,
    pub auto: Option<AutoMode>,
    pub model: Option<String>,
}

impl<T> ThreadOp<T> {
    pub fn map_name<U>(&self, f: impl FnOnce(&T) -> U) -> ThreadOp<U> {
        match self {
            ThreadOp::Ls { merged } => ThreadOp::Ls { merged: *merged },
            ThreadOp::Open(opts) => ThreadOp::Open(OpenOpts {
                name: f(&opts.name),
                new: opts.new,
                auto: opts.auto,
                model: opts.model.clone(),
            }),
            ThreadOp::Pull(name) => ThreadOp::Pull(f(name)),
            ThreadOp::Park(name) => ThreadOp::Park(f(name)),
            ThreadOp::Revive(name) => ThreadOp::Revive(f(name)),
            ThreadOp::Drop(name) => ThreadOp::Drop(f(name)),
            ThreadOp::Merge { name, view } => ThreadOp::Merge {
                name: f(name),
                view: *view,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadLine {
    Switch(Result<SwitchRequest, String>),
    Surf,
    Op(Result<ThreadOp, String>),
    Close(Result<Option<AutoMode>, String>),
}

pub fn parse_thread_args(args: &str) -> ThreadLine {
    let owned = match split_args(args) {
        Ok(words) => words,
        Err(err) => return ThreadLine::Switch(Err(err)),
    };
    let words: Vec<&str> = owned.iter().map(String::as_str).collect();
    let found = words
        .split_first()
        .and_then(|(word, rest)| ThreadSub::parse(word).map(|sub| (sub, rest)));
    let Some((sub, rest)) = found else {
        return ThreadLine::Switch(Err(thread_usage()));
    };
    match sub {
        ThreadSub::Close => ThreadLine::Close(parse_close(rest)),
        ThreadSub::Ls => ThreadLine::Op(parse_ls(rest)),
        ThreadSub::Main if rest.is_empty() => ThreadLine::Switch(Ok(SwitchRequest::Main)),
        ThreadSub::Main => ThreadLine::Switch(Err(MAIN_USAGE.to_string())),
        ThreadSub::Surf if rest.is_empty() => ThreadLine::Surf,
        ThreadSub::Surf => ThreadLine::Switch(Err(SURF_USAGE.to_string())),
        ThreadSub::Switch => ThreadLine::Switch(parse_switch(rest)),
        ThreadSub::Open => ThreadLine::Op(parse_open(rest)),
        ThreadSub::Pull => ThreadLine::Op(one_name("pull", rest, PULL_USAGE).map(ThreadOp::Pull)),
        ThreadSub::Park => ThreadLine::Op(one_name("park", rest, PARK_USAGE).map(ThreadOp::Park)),
        ThreadSub::Revive => {
            ThreadLine::Op(one_name("revive", rest, REVIVE_USAGE).map(ThreadOp::Revive))
        }
        ThreadSub::Drop => ThreadLine::Op(one_name("drop", rest, DROP_USAGE).map(ThreadOp::Drop)),
        ThreadSub::Merge => ThreadLine::Op(parse_merge(rest)),
    }
}

pub fn check_open_model(harness: ThreadHarness, model: &str) -> Result<FxModel, String> {
    parse_thread_model_for(harness, model).map_err(|e| format!("{e}\n{OPEN_USAGE}"))
}

pub fn check_switch_model(harness: ThreadHarness, model: &str) -> Result<FxModel, String> {
    parse_thread_model_for(harness, model).map_err(|e| format!("{e}\n{SWITCH_USAGE}"))
}

pub fn op_refusal<T>(in_thread: bool, op: &ThreadOp<T>) -> Option<String> {
    match op {
        ThreadOp::Ls { .. } | ThreadOp::Open(_) => None,
        ThreadOp::Pull(_) => in_thread.then(|| main_only("pull")),
        ThreadOp::Park(_) => in_thread.then(|| main_only("park")),
        ThreadOp::Revive(_) => in_thread.then(|| main_only("revive")),
        ThreadOp::Drop(_) => in_thread.then(|| main_only("drop")),
        ThreadOp::Merge { .. } => in_thread.then(|| main_only("merge")),
    }
}

fn thread_usage() -> String {
    format!(
        "usage: /thread <close [--merge | --drop] | ls [{MERGED_FLAG}] | open <name> | switch <name> | main | surf | pull <name> | park <name> | revive <name> | drop <name> | merge <name> [{VIEW_FLAG}]>"
    )
}

fn merge_usage() -> String {
    format!(
        "usage: /thread merge <name> [{VIEW_FLAG}] merges thread <name> into a digest in main's log; {VIEW_FLAG} posts its memory view to main's log with no model call and no confirmation; run it in main's chat."
    )
}

fn parse_ls(words: &[&str]) -> Result<ThreadOp, String> {
    match words {
        [] => Ok(ThreadOp::Ls { merged: false }),
        [word] if LsFlag::parse(word) == Some(LsFlag::Merged) => Ok(ThreadOp::Ls { merged: true }),
        _ => Err(LS_USAGE.to_string()),
    }
}

fn parse_close(words: &[&str]) -> Result<Option<AutoMode>, String> {
    let usage = || CLOSE_USAGE.to_string();
    match words {
        [] => Ok(None),
        [word] => CloseFlag::parse(word)
            .map(|flag| Some(flag.mode()))
            .ok_or_else(usage),
        _ => Err(usage()),
    }
}

fn parse_merge(words: &[&str]) -> Result<ThreadOp, String> {
    let flags: Vec<MergeFlag> = words
        .iter()
        .filter_map(|word| MergeFlag::typed(word))
        .collect();
    let rest: Vec<&str> = words
        .iter()
        .copied()
        .filter(|word| MergeFlag::typed(word).is_none())
        .collect();
    if rest.iter().any(|w| w.starts_with("--")) || flags.len() > 1 {
        return Err(merge_usage());
    }
    let view = !flags.is_empty();
    one_name("merge", &rest, &merge_usage()).map(|name| ThreadOp::Merge { name, view })
}

fn parse_switch(words: &[&str]) -> Result<SwitchRequest, String> {
    if words.len() == 1 || !words.iter().any(|word| word.starts_with("--")) {
        return one_name("switch", words, SWITCH_USAGE).map(SwitchRequest::Thread);
    }
    if words.contains(&"--new") {
        return Err(SWITCH_USAGE.to_string());
    }
    let mut opts = parse_open_opts(words, "switch", SWITCH_USAGE)?;
    opts.new = true;
    Ok(SwitchRequest::Create(opts))
}

fn parse_open(words: &[&str]) -> Result<ThreadOp, String> {
    parse_open_opts(words, "open", OPEN_USAGE).map(ThreadOp::Open)
}

fn parse_open_opts(words: &[&str], sub: &str, usage: &str) -> Result<OpenOpts, String> {
    let mut auto = None;
    let mut model = None;
    let mut new = false;
    let mut names = Vec::new();
    let mut words = words.iter().copied();
    while let Some(word) = words.next() {
        let mode = match OpenFlag::parse(word) {
            Some(OpenFlag::Model) => {
                let value = words.next().ok_or_else(|| usage.to_string())?;
                let parsed = parse_thread_model(value).map_err(|e| format!("{e}\n{usage}"))?;
                if model.replace(parsed.as_str().to_string()).is_some() {
                    return Err(usage.to_string());
                }
                continue;
            }
            Some(OpenFlag::New) => {
                if std::mem::replace(&mut new, true) {
                    return Err(usage.to_string());
                }
                continue;
            }
            Some(OpenFlag::AutoMerge) => AutoMode::Merge,
            Some(OpenFlag::AutoDrop) => AutoMode::Drop,
            None if word.starts_with("--") => return Err(usage.to_string()),
            None => {
                names.push(word);
                continue;
            }
        };
        if auto.replace(mode).is_some() {
            return Err(OPEN_USAGE.to_string());
        }
    }
    one_name(sub, &names, usage).map(|name| OpenOpts {
        name,
        new,
        auto,
        model,
    })
}

fn one_name(sub: &str, words: &[&str], usage: &str) -> Result<ThreadRef, String> {
    match words {
        [word] => ThreadRef::parse(word).map_err(|e| format!("{e}\n{usage}")),
        words if words.len() > 1 => Err(format!(
            "quote a name with spaces: /thread {sub} \"{}\"\n{usage}",
            words.join(" ")
        )),
        _ => Err(usage.to_string()),
    }
}

pub fn view_posted_message(label: &ThreadLabel, report: &str) -> String {
    format!("posted thread {label}'s memory view to main's log.\n{report}")
}

pub fn parked_message(label: &ThreadLabel, id: &ThreadId) -> String {
    format!("parked thread {label}; `ralph thread revive {id}` opens it again")
}

pub fn revived_message(label: &ThreadLabel) -> String {
    format!("revived thread {label}")
}

pub fn drop_question(label: &ThreadLabel) -> String {
    format!("Drop thread {label}? This deletes its folder and cannot be undone. [y/n] ")
}

pub fn drop_answer(answer: Option<bool>) -> Result<bool, String> {
    answer.ok_or_else(|| "drop aborted; the command stays in the prompt.".to_string())
}

pub const QUEUED_SWITCH_NOTICE: &str = "queued: runs when the turn ends.";

pub fn mid_turn_refusal<T: std::fmt::Display>(op: &ThreadOp<T>) -> Option<String> {
    match op {
        ThreadOp::Drop(name) => Some(format!(
            "drop asks y/n and cannot ask while a turn runs; run /thread drop {name} at the prompt once the turn ends."
        )),
        _ => None,
    }
}

pub fn pull_mid_turn_message(message: &str) -> String {
    format!("{message}\nthe new base comes before the main reply that is still in flight.")
}

pub fn is_cell_command(line: &str) -> bool {
    Command::Thread.args(line).is_some()
}

pub fn merge_answer(answer: Option<bool>) -> Result<bool, String> {
    answer.ok_or_else(|| "merge aborted; the command stays in the prompt.".to_string())
}

fn main_only(sub: &str) -> String {
    format!("/thread {sub} runs in main's chat. Run /thread main, then /thread {sub} <name>.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_drop_is_refused_mid_turn() {
        let refusal = mid_turn_refusal(&ThreadOp::Drop(auth())).unwrap();
        assert!(refusal.contains("/thread drop auth"), "{refusal}");
        for args in [
            "ls",
            "ls --merged",
            "open a",
            "pull a",
            "park a",
            "revive a",
            "merge a",
            "merge a --view",
        ] {
            assert_eq!(mid_turn_refusal(&op(args).unwrap()), None, "{args}");
        }
    }

    #[test]
    fn pull_mid_turn_message_keeps_the_message_and_flags_the_reply_in_flight() {
        let message = pull_mid_turn_message("pulled auth");
        assert!(message.starts_with("pulled auth"), "{message}");
        assert!(message.contains("still in flight"), "{message}");
    }

    fn auth() -> ThreadRef {
        ThreadRef::parse("auth").unwrap()
    }

    fn auth_id() -> ThreadId {
        ThreadId::parse("auth").unwrap()
    }

    fn op(args: &str) -> Result<ThreadOp, String> {
        match parse_thread_args(args) {
            ThreadLine::Op(parsed) => parsed,
            other => panic!("{args:?} is not a thread op: {other:?}"),
        }
    }

    fn merge(view: bool) -> ThreadOp {
        ThreadOp::Merge { name: auth(), view }
    }

    #[test]
    fn only_an_answer_decides_the_merge() {
        assert_eq!(merge_answer(Some(true)), Ok(true));
        assert_eq!(merge_answer(Some(false)), Ok(false));
        let aborted = merge_answer(None).unwrap_err();
        assert!(aborted.starts_with("merge aborted"), "{aborted}");
    }

    #[test]
    fn ls_takes_no_args_or_merged() {
        assert_eq!(op(" ls "), Ok(ThreadOp::Ls { merged: false }));
        assert_eq!(op(" ls --merged "), Ok(ThreadOp::Ls { merged: true }));
        for line in [
            "ls auth",
            "ls --all",
            "ls --merged --merged",
            "ls --merged a",
        ] {
            assert_eq!(op(line), Err(LS_USAGE.to_string()), "{line}");
        }
    }

    #[test]
    fn pull_and_park_take_one_thread_name() {
        assert_eq!(op(" pull auth "), Ok(ThreadOp::Pull(auth())));
        assert_eq!(op("park auth"), Ok(ThreadOp::Park(auth())));
    }

    #[test]
    fn pull_and_park_refuse_no_name_two_names_or_a_bad_name_with_usage() {
        for (sub, usage) in [("pull", PULL_USAGE), ("park", PARK_USAGE)] {
            assert_eq!(op(sub), Err(usage.to_string()));
            let two = op(&format!("{sub} auth now")).unwrap_err();
            assert!(two.contains("quote a name with spaces") && two.ends_with(usage));
            let bad = op(&format!("{sub} main")).unwrap_err();
            assert!(bad.starts_with("'main' is the main chat"), "{bad}");
            assert!(bad.ends_with(usage), "{bad}");
        }
    }

    #[test]
    fn revive_and_drop_take_one_thread_name() {
        assert_eq!(op(" revive auth "), Ok(ThreadOp::Revive(auth())));
        assert_eq!(op("drop auth"), Ok(ThreadOp::Drop(auth())));
    }

    #[test]
    fn revive_and_drop_refuse_no_name_two_names_or_a_bad_name_with_usage() {
        for (sub, usage) in [("revive", REVIVE_USAGE), ("drop", DROP_USAGE)] {
            assert_eq!(op(sub), Err(usage.to_string()));
            let two = op(&format!("{sub} auth now")).unwrap_err();
            assert!(two.contains("quote a name with spaces") && two.ends_with(usage));
            let bad = op(&format!("{sub} main")).unwrap_err();
            assert!(bad.ends_with(usage), "{bad}");
        }
    }

    #[test]
    fn open_takes_one_thread_name() {
        assert_eq!(op(" open auth "), Ok(open(None)));
    }

    fn open(auto: Option<AutoMode>) -> ThreadOp {
        ThreadOp::Open(OpenOpts {
            name: auth(),
            new: false,
            auto,
            model: None,
        })
    }

    #[test]
    fn open_takes_one_auto_flag_before_or_after_the_name() {
        for (line, auto) in [
            ("open auth --auto-merge", AutoMode::Merge),
            ("open --auto-merge auth", AutoMode::Merge),
            ("open auth --auto-drop", AutoMode::Drop),
            ("open --auto-drop auth", AutoMode::Drop),
        ] {
            assert_eq!(op(line), Ok(open(Some(auto))), "{line}");
        }
    }

    fn open_with_model(model: &str) -> ThreadOp {
        ThreadOp::Open(OpenOpts {
            name: auth(),
            new: false,
            auto: None,
            model: Some(model.to_string()),
        })
    }

    #[test]
    fn open_takes_a_model_before_or_after_the_name_and_with_an_auto_flag() {
        for line in ["open auth --model haiku", "open --model haiku auth"] {
            assert_eq!(op(line), Ok(open_with_model("haiku")), "{line}");
        }
        for model in ["gpt-5", "anthropic/claude-haiku-4.5", "gemini-4-neon-high"] {
            assert_eq!(
                op(&format!("open auth --model {model}")),
                Ok(open_with_model(model)),
                "{model}"
            );
        }
        assert_eq!(
            op("open auth --auto-drop --model claude-haiku-4-5"),
            Ok(ThreadOp::Open(OpenOpts {
                name: auth(),
                new: false,
                auto: Some(AutoMode::Drop),
                model: Some("claude-haiku-4-5".to_string()),
            }))
        );
    }

    #[test]
    fn open_refuses_a_missing_repeated_or_invalid_model_with_usage() {
        for line in [
            "open auth --model",
            "open auth --model haiku --model opus",
            "open auth --model \"\"",
            "open auth --model -bad",
            "open auth --model \"bad model\"",
            "open auth --model bad\u{1b}x",
        ] {
            let err = op(line).unwrap_err();
            assert!(err.ends_with(OPEN_USAGE), "{line}: {err}");
        }
    }

    #[test]
    fn check_open_model_enforces_harness_and_appends_open_usage() {
        assert_eq!(
            check_open_model(ThreadHarness::Claude, "haiku")
                .unwrap()
                .as_str(),
            "haiku"
        );
        assert_eq!(
            check_open_model(ThreadHarness::Agy, "gemini-4-neon-high")
                .unwrap()
                .as_str(),
            "gemini-4-neon-high"
        );
        for ok in ["gpt-5", "anthropic/claude-haiku-4.5"] {
            assert_eq!(
                check_open_model(ThreadHarness::Fx, ok).unwrap().as_str(),
                ok
            );
        }
        for (harness, model, label) in [
            (ThreadHarness::Claude, "gpt-5", "claude"),
            (ThreadHarness::Claude, "Opus", "claude"),
            (ThreadHarness::Agy, "gpt-5", "agy"),
            (ThreadHarness::Agy, "opus", "agy"),
        ] {
            let err = check_open_model(harness, model).unwrap_err();
            assert!(
                err.contains(label) && err.ends_with(OPEN_USAGE),
                "{label} {model}: {err}"
            );
        }
    }

    #[test]
    fn open_refuses_both_repeated_or_unknown_flags_with_usage() {
        for line in [
            "open auth --auto-merge --auto-drop",
            "open auth --auto-merge --auto-merge",
            "open auth --auto-drop --auto-drop",
            "open auth --auto",
            "open --auto-merge",
        ] {
            assert_eq!(op(line), Err(OPEN_USAGE.to_string()), "{line}");
        }
        assert!(op("open auth other --auto-merge")
            .unwrap_err()
            .ends_with(OPEN_USAGE));
    }

    #[test]
    fn open_refuses_no_name_two_names_or_a_bad_name_with_usage() {
        let usage = OPEN_USAGE;
        assert_eq!(op("open"), Err(usage.to_string()));
        let two = op("open auth now").unwrap_err();
        assert!(two.contains("quote a name with spaces") && two.ends_with(usage));
        let bad = op("open main").unwrap_err();
        assert!(bad.starts_with("'main' is the main chat"), "{bad}");
        assert!(bad.ends_with(usage), "{bad}");
    }

    #[test]
    fn merge_squashes_without_the_flag_and_posts_the_view_with_it() {
        assert_eq!(op("merge  auth "), Ok(merge(false)));
        for line in [
            "merge auth --view",
            "merge --view  auth",
            "merge auth --rebase",
            "merge --rebase auth",
        ] {
            assert_eq!(op(line), Ok(merge(true)), "{line}");
        }
    }

    #[test]
    fn merge_with_the_wrong_shape_gets_the_usage() {
        for line in [
            "merge",
            "merge --view",
            "merge auth --view --rebase",
            "merge auth --view --view",
            "merge auth --force",
        ] {
            let err = op(line).unwrap_err();
            assert!(
                err.starts_with("usage: /thread merge <name> [--view]"),
                "{line}: {err}"
            );
        }
        assert!(op("merge auth other")
            .unwrap_err()
            .contains("quote a name with spaces"));
        let bad = op("merge main").unwrap_err();
        assert!(bad.starts_with("'main' is the main chat"), "{bad}");
    }

    #[test]
    fn switch_takes_one_thread_name_and_never_main() {
        assert_eq!(
            parse_thread_args("switch auth"),
            ThreadLine::Switch(Ok(SwitchRequest::Thread(auth())))
        );
        for line in ["switch", "switch a b", "switch main"] {
            let ThreadLine::Switch(Err(err)) = parse_thread_args(line) else {
                panic!("{line}: not a switch refusal");
            };
            assert!(err.ends_with(SWITCH_USAGE), "{line}: {err}");
        }
    }

    #[test]
    fn switch_preserves_flag_names_and_uses_its_own_usage() {
        for name in ["--model", "--new", "--other"] {
            assert_eq!(
                parse_thread_args(&format!("switch {name}")),
                ThreadLine::Switch(Ok(SwitchRequest::Thread(ThreadRef::parse(name).unwrap())))
            );
        }
        for args in [
            "auth --other",
            "auth --new",
            "auth --model",
            "auth --model -bad",
        ] {
            let ThreadLine::Switch(Err(error)) = parse_thread_args(&format!("switch {args}"))
            else {
                panic!("expected switch refusal");
            };
            assert!(error.ends_with(SWITCH_USAGE), "{error}");
        }
        let ThreadLine::Switch(Ok(SwitchRequest::Create(opts))) =
            parse_thread_args("switch auth --model nope")
        else {
            panic!("expected switch create for fx token");
        };
        let model = opts.model.as_deref().unwrap();
        let claude_err = check_switch_model(ThreadHarness::Claude, model).unwrap_err();
        assert!(
            claude_err.contains("claude") && claude_err.ends_with(SWITCH_USAGE),
            "{claude_err}"
        );
        assert_eq!(
            check_switch_model(ThreadHarness::Fx, model)
                .unwrap()
                .as_str(),
            "nope"
        );
        for (harness, bad, label) in [
            (ThreadHarness::Claude, "gpt-5", "claude"),
            (ThreadHarness::Agy, "gpt-5", "agy"),
            (ThreadHarness::Agy, "opus", "agy"),
        ] {
            let err = check_switch_model(harness, bad).unwrap_err();
            assert!(
                err.contains(label) && err.ends_with(SWITCH_USAGE),
                "{label} {bad}: {err}"
            );
        }
        for (harness, ok) in [
            (ThreadHarness::Claude, "haiku"),
            (ThreadHarness::Agy, "gemini-4-neon-high"),
            (ThreadHarness::Fx, "gpt-5"),
            (ThreadHarness::Fx, "anthropic/claude-haiku-4.5"),
        ] {
            assert_eq!(check_switch_model(harness, ok).unwrap().as_str(), ok);
        }
        assert_eq!(
            parse_thread_args("switch auth --auto-merge --auto-drop"),
            ThreadLine::Switch(Err(OPEN_USAGE.to_string()))
        );
    }

    #[test]
    fn main_takes_no_arguments() {
        assert_eq!(
            parse_thread_args(" main "),
            ThreadLine::Switch(Ok(SwitchRequest::Main))
        );
        assert_eq!(
            parse_thread_args("main side"),
            ThreadLine::Switch(Err(MAIN_USAGE.to_string()))
        );
    }

    #[test]
    fn no_subcommand_or_a_bare_name_gets_the_general_usage() {
        for line in ["", "  ", "auth", "Merge auth"] {
            assert_eq!(
                parse_thread_args(line),
                ThreadLine::Switch(Err(thread_usage())),
                "{line:?}"
            );
        }
    }

    #[test]
    fn subcommand_words_are_not_reserved_as_thread_names() {
        for sub in ["ls", "drop", "switch", "merge", "park", "pull"] {
            let name = ThreadRef::parse(sub).unwrap();
            assert_eq!(
                parse_thread_args(&format!("switch {sub}")),
                ThreadLine::Switch(Ok(SwitchRequest::Thread(name.clone())))
            );
            assert_eq!(op(&format!("park {sub}")), Ok(ThreadOp::Park(name)));
        }
    }

    #[test]
    fn a_thread_chat_refuses_the_main_only_ops_with_a_hint_and_main_allows_them() {
        for (op, sub) in [
            (ThreadOp::Pull(auth()), "pull"),
            (ThreadOp::Park(auth()), "park"),
            (ThreadOp::Revive(auth()), "revive"),
            (ThreadOp::Drop(auth()), "drop"),
            (merge(false), "merge"),
            (merge(true), "merge"),
        ] {
            assert_eq!(
                op_refusal(true, &op),
                Some(format!(
                    "/thread {sub} runs in main's chat. Run /thread main, then /thread {sub} <name>."
                ))
            );
            assert_eq!(op_refusal(false, &op), None);
        }
    }

    #[test]
    fn ls_and_open_are_never_refused() {
        for op in [
            ThreadOp::Ls { merged: false },
            ThreadOp::Ls { merged: true },
            open(None),
        ] {
            assert_eq!(op_refusal(true, &op), None);
            assert_eq!(op_refusal(false, &op), None);
        }
    }

    #[test]
    fn only_an_answer_decides_the_drop() {
        assert_eq!(drop_answer(Some(true)), Ok(true));
        assert_eq!(drop_answer(Some(false)), Ok(false));
        let aborted = drop_answer(None).unwrap_err();
        assert!(aborted.starts_with("drop aborted"), "{aborted}");
    }

    #[test]
    fn the_drop_question_names_the_thread_and_that_it_cannot_be_undone() {
        let question = drop_question(&ThreadLabel::of(&auth_id()));
        assert!(question.contains("auth"), "{question}");
        assert!(question.contains("cannot be undone"), "{question}");
        assert!(question.ends_with("[y/n] "), "{question}");
    }

    #[test]
    fn the_revived_message_names_the_thread() {
        assert_eq!(
            revived_message(&ThreadLabel::of(&auth_id())),
            "revived thread auth"
        );
    }

    #[test]
    fn the_view_posted_message_names_the_thread_and_keeps_the_report() {
        assert_eq!(
            view_posted_message(&ThreadLabel::of(&auth_id()), "[thread auth · view]\nblock"),
            "posted thread auth's memory view to main's log.\n[thread auth · view]\nblock"
        );
    }

    #[test]
    fn the_parked_message_names_the_thread_and_the_way_back() {
        assert_eq!(
            parked_message(&ThreadLabel::of(&auth_id()), &auth_id()),
            "parked thread auth; `ralph thread revive auth` opens it again"
        );
    }

    #[test]
    fn close_takes_at_most_one_flag_and_no_name() {
        for (line, flag) in [
            ("close", None),
            (" close --merge ", Some(AutoMode::Merge)),
            ("close --drop", Some(AutoMode::Drop)),
        ] {
            assert_eq!(
                parse_thread_args(line),
                ThreadLine::Close(Ok(flag)),
                "{line}"
            );
        }
        for line in [
            "close --merge --drop",
            "close --drop --drop",
            "close --force",
            "close --auto-merge",
            "close side",
            "close side --merge",
        ] {
            assert_eq!(
                parse_thread_args(line),
                ThreadLine::Close(Err(CLOSE_USAGE.to_string())),
                "{line}"
            );
        }
    }

    #[test]
    fn split_args_keeps_a_quoted_name() {
        assert_eq!(
            split_args(r#"open "auth fix" --model haiku"#),
            Ok(vec![
                "open".to_string(),
                "auth fix".to_string(),
                "--model".to_string(),
                "haiku".to_string(),
            ])
        );
        assert_eq!(
            split_args(r#"park "say \"hi\"""#),
            Ok(vec!["park".to_string(), r#"say "hi""#.to_string()])
        );
        assert!(split_args(r#"park "unclosed"#).is_err());
    }

    #[test]
    fn unquoted_spaced_name_is_refused() {
        let err = op("park auth fix").unwrap_err();
        assert!(
            err.contains(r#"quote a name with spaces: /thread park "auth fix""#),
            "{err}"
        );
    }
}
