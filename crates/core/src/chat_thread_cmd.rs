use crate::chat_help::Command;
use crate::chat_spec::Keyword;
use crate::chat_switch::SwitchTarget;
use crate::chat_thread::{AutoMode, ThreadName};
use crate::chat_thread_model::validate_thread_model;

pub const VIEW_FLAG: &str = "--view";
const VIEW_ALIAS: &str = "--rebase";
const LS_USAGE: &str = "usage: /thread ls takes no arguments.";
const CLOSE_USAGE: &str = "usage: /thread close [--merge | --drop] closes this thread's chat and asks main to merge or drop it; with no flag the stored choice is kept, else merge; run it in a thread's chat.";
pub const CLOSE_IN_MAIN: &str = "/thread close runs in a thread's chat. usage: /thread close [--merge | --drop]. In main, use /thread merge <name> or /thread drop <name>.";
const MAIN_USAGE: &str = "usage: /thread main takes no arguments and switches this chat to main.";
const SWITCH_USAGE: &str =
    "usage: /thread switch <name> switches this chat to thread <name>; /thread main returns to main.";
const PARK_USAGE: &str =
    "usage: /thread park <name> stops thread <name> from opening; run it in main's chat.";
const PULL_USAGE: &str =
    "usage: /thread pull <name> moves thread <name> to main's end; run it in main's chat.";
const REVIVE_USAGE: &str =
    "usage: /thread revive <name> lets parked thread <name> open again; run it in main's chat.";
const OPEN_USAGE: &str =
    "usage: /thread open <name> [--auto-merge | --auto-drop] [--model <model>] opens thread <name> in a new Rex block next to this chat; --auto-merge or --auto-drop (one at most) finishes it on its own; --model <model> (sonnet, opus, haiku or claude-*) sets the model its chat runs on.";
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
}

impl Keyword for OpenFlag {
    const ALL: &'static [Self] = &[OpenFlag::AutoMerge, OpenFlag::AutoDrop, OpenFlag::Model];

    fn word(self) -> &'static str {
        match self {
            OpenFlag::AutoMerge => "--auto-merge",
            OpenFlag::AutoDrop => "--auto-drop",
            OpenFlag::Model => "--model",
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadOp {
    Ls,
    Open(OpenOpts),
    Pull(ThreadName),
    Park(ThreadName),
    Revive(ThreadName),
    Drop(ThreadName),
    Merge { name: ThreadName, view: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenOpts {
    pub name: ThreadName,
    pub auto: Option<AutoMode>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadLine {
    Switch(Result<SwitchTarget, String>),
    Op(Result<ThreadOp, String>),
    Close(Result<Option<AutoMode>, String>),
}

pub fn parse_thread_args(args: &str) -> ThreadLine {
    let words: Vec<&str> = args.split_whitespace().collect();
    let found = words
        .split_first()
        .and_then(|(word, rest)| ThreadSub::parse(word).map(|sub| (sub, rest)));
    let Some((sub, rest)) = found else {
        return ThreadLine::Switch(Err(thread_usage()));
    };
    match sub {
        ThreadSub::Close => ThreadLine::Close(parse_close(rest)),
        ThreadSub::Ls if rest.is_empty() => ThreadLine::Op(Ok(ThreadOp::Ls)),
        ThreadSub::Ls => ThreadLine::Op(Err(LS_USAGE.to_string())),
        ThreadSub::Main if rest.is_empty() => ThreadLine::Switch(Ok(SwitchTarget::Main)),
        ThreadSub::Main => ThreadLine::Switch(Err(MAIN_USAGE.to_string())),
        ThreadSub::Switch => {
            ThreadLine::Switch(one_name(rest, SWITCH_USAGE).map(SwitchTarget::Thread))
        }
        ThreadSub::Open => ThreadLine::Op(parse_open(rest)),
        ThreadSub::Pull => ThreadLine::Op(one_name(rest, PULL_USAGE).map(ThreadOp::Pull)),
        ThreadSub::Park => ThreadLine::Op(one_name(rest, PARK_USAGE).map(ThreadOp::Park)),
        ThreadSub::Revive => ThreadLine::Op(one_name(rest, REVIVE_USAGE).map(ThreadOp::Revive)),
        ThreadSub::Drop => ThreadLine::Op(one_name(rest, DROP_USAGE).map(ThreadOp::Drop)),
        ThreadSub::Merge => ThreadLine::Op(parse_merge(rest)),
    }
}

pub fn op_refusal(in_thread: bool, op: &ThreadOp) -> Option<String> {
    match op {
        ThreadOp::Ls | ThreadOp::Open(_) => None,
        ThreadOp::Pull(_) => in_thread.then(|| main_only("pull")),
        ThreadOp::Park(_) => in_thread.then(|| main_only("park")),
        ThreadOp::Revive(_) => in_thread.then(|| main_only("revive")),
        ThreadOp::Drop(_) => in_thread.then(|| main_only("drop")),
        ThreadOp::Merge { .. } => in_thread.then(|| main_only("merge")),
    }
}

fn thread_usage() -> String {
    format!(
        "usage: /thread <close [--merge | --drop] | ls | open <name> | switch <name> | main | pull <name> | park <name> | revive <name> | drop <name> | merge <name> [{VIEW_FLAG}]>"
    )
}

fn merge_usage() -> String {
    format!(
        "usage: /thread merge <name> [{VIEW_FLAG}] merges thread <name> into a digest in main's log; {VIEW_FLAG} posts its memory view to main's log with no model call and no confirmation; run it in main's chat."
    )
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
    let view = flags.iter().any(|flag| match flag {
        MergeFlag::View => true,
    });
    match (flags.len(), rest.as_slice()) {
        (0 | 1, [word]) => ThreadName::parse(word)
            .map(|name| ThreadOp::Merge { name, view })
            .map_err(|e| format!("{e}\n{}", merge_usage())),
        _ => Err(merge_usage()),
    }
}

fn parse_open(words: &[&str]) -> Result<ThreadOp, String> {
    let mut auto = None;
    let mut model = None;
    let mut names = Vec::new();
    let mut words = words.iter().copied();
    while let Some(word) = words.next() {
        let mode = match OpenFlag::parse(word) {
            Some(OpenFlag::Model) => {
                let value = words.next().ok_or_else(|| OPEN_USAGE.to_string())?;
                validate_thread_model(value).map_err(|e| format!("{e}\n{OPEN_USAGE}"))?;
                if model.replace(value.to_string()).is_some() {
                    return Err(OPEN_USAGE.to_string());
                }
                continue;
            }
            Some(OpenFlag::AutoMerge) => AutoMode::Merge,
            Some(OpenFlag::AutoDrop) => AutoMode::Drop,
            None if word.starts_with("--") => return Err(OPEN_USAGE.to_string()),
            None => {
                names.push(word);
                continue;
            }
        };
        if auto.replace(mode).is_some() {
            return Err(OPEN_USAGE.to_string());
        }
    }
    one_name(&names, OPEN_USAGE).map(|name| ThreadOp::Open(OpenOpts { name, auto, model }))
}

fn one_name(words: &[&str], usage: &str) -> Result<ThreadName, String> {
    match words {
        [word] => ThreadName::parse(word).map_err(|e| format!("{e}\n{usage}")),
        _ => Err(usage.to_string()),
    }
}

pub fn view_posted_message(name: &ThreadName, report: &str) -> String {
    format!("posted thread {name}'s memory view to main's log.\n{report}")
}

pub fn merge_posted_message(name: &ThreadName, digest: &str) -> String {
    format!("merged thread {name}; the digest is in main's log\n{digest}")
}

pub fn parked_message(name: &ThreadName) -> String {
    format!("parked thread {name}; `ralph thread revive {name}` opens it again")
}

pub fn revived_message(name: &ThreadName) -> String {
    format!("revived thread {name}")
}

pub fn drop_question(name: &ThreadName) -> String {
    format!("Drop thread {name}? This deletes its folder and cannot be undone. [y/n] ")
}

pub fn drop_answer(answer: Option<bool>) -> Result<bool, String> {
    answer.ok_or_else(|| "drop aborted; the command stays in the prompt.".to_string())
}

pub const QUEUED_SWITCH_NOTICE: &str = "queued: runs when the turn ends.";

pub fn mid_turn_refusal(op: &ThreadOp) -> Option<String> {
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

pub fn merging_notice(name: &ThreadName) -> String {
    format!("merging {name} (one paid curator call, up to 3 if the digest is refused)...")
}

pub fn merge_question(name: &ThreadName) -> String {
    format!(
        "Merge thread {name} into main? This makes one paid curator call, and up to 3 if the digest is refused. [y/n] "
    )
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

    fn auth() -> ThreadName {
        ThreadName::parse("auth").unwrap()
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
    fn ls_takes_no_arguments() {
        assert_eq!(op(" ls "), Ok(ThreadOp::Ls));
        assert_eq!(op("ls auth"), Err(LS_USAGE.to_string()));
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
            assert_eq!(op(&format!("{sub} auth now")), Err(usage.to_string()));
            let bad = op(&format!("{sub} Bad_Name")).unwrap_err();
            assert!(bad.starts_with("'Bad_Name' is not a thread name."), "{bad}");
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
            assert_eq!(op(&format!("{sub} auth now")), Err(usage.to_string()));
            let bad = op(&format!("{sub} Bad_Name")).unwrap_err();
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
            auto: None,
            model: Some(model.to_string()),
        })
    }

    #[test]
    fn open_takes_a_model_before_or_after_the_name_and_with_an_auto_flag() {
        for line in ["open auth --model haiku", "open --model haiku auth"] {
            assert_eq!(op(line), Ok(open_with_model("haiku")), "{line}");
        }
        assert_eq!(
            op("open auth --auto-drop --model claude-haiku-4-5"),
            Ok(ThreadOp::Open(OpenOpts {
                name: auth(),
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
            "open auth --model gpt-5",
            "open auth --model claude-",
        ] {
            let err = op(line).unwrap_err();
            assert!(err.ends_with(OPEN_USAGE), "{line}: {err}");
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
            "open auth other --auto-merge",
        ] {
            assert_eq!(op(line), Err(OPEN_USAGE.to_string()), "{line}");
        }
    }

    #[test]
    fn open_refuses_no_name_two_names_or_a_bad_name_with_usage() {
        let usage = OPEN_USAGE;
        assert_eq!(op("open"), Err(usage.to_string()));
        assert_eq!(op("open auth now"), Err(usage.to_string()));
        let bad = op("open Bad_Name").unwrap_err();
        assert!(bad.starts_with("'Bad_Name' is not a thread name."), "{bad}");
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
            "merge auth other",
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
        let bad = op("merge Bad_Name").unwrap_err();
        assert!(bad.starts_with("'Bad_Name' is not a thread name."), "{bad}");
    }

    #[test]
    fn switch_takes_one_thread_name_and_never_main() {
        assert_eq!(
            parse_thread_args("switch auth"),
            ThreadLine::Switch(Ok(SwitchTarget::Thread(auth())))
        );
        for line in ["switch", "switch a b", "switch Bad_Name", "switch main"] {
            let ThreadLine::Switch(Err(err)) = parse_thread_args(line) else {
                panic!("{line}: not a switch refusal");
            };
            assert!(err.ends_with(SWITCH_USAGE), "{line}: {err}");
        }
    }

    #[test]
    fn main_takes_no_arguments() {
        assert_eq!(
            parse_thread_args(" main "),
            ThreadLine::Switch(Ok(SwitchTarget::Main))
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
            let name = ThreadName::parse(sub).unwrap();
            assert_eq!(
                parse_thread_args(&format!("switch {sub}")),
                ThreadLine::Switch(Ok(SwitchTarget::Thread(name.clone())))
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
        for op in [ThreadOp::Ls, open(None)] {
            assert_eq!(op_refusal(true, &op), None);
            assert_eq!(op_refusal(false, &op), None);
        }
    }

    #[test]
    fn the_merge_question_names_the_thread_the_cost_and_the_answer_keys() {
        let question = merge_question(&auth());
        assert!(question.contains("auth"), "{question}");
        assert!(question.contains("curator"), "{question}");
        assert!(question.ends_with("[y/n] "), "{question}");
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
        let question = drop_question(&auth());
        assert!(question.contains("auth"), "{question}");
        assert!(question.contains("cannot be undone"), "{question}");
        assert!(question.ends_with("[y/n] "), "{question}");
    }

    #[test]
    fn the_revived_message_names_the_thread() {
        assert_eq!(revived_message(&auth()), "revived thread auth");
    }

    #[test]
    fn the_view_posted_message_names_the_thread_and_keeps_the_report() {
        assert_eq!(
            view_posted_message(&auth(), "[thread auth · view]\nblock"),
            "posted thread auth's memory view to main's log.\n[thread auth · view]\nblock"
        );
    }

    #[test]
    fn the_merge_posted_message_names_the_thread_and_keeps_the_digest() {
        assert_eq!(
            merge_posted_message(&auth(), "[digest] Picked x. #auth:0"),
            "merged thread auth; the digest is in main's log\n[digest] Picked x. #auth:0"
        );
    }

    #[test]
    fn the_parked_message_names_the_thread_and_the_way_back() {
        assert_eq!(
            parked_message(&auth()),
            "parked thread auth; `ralph thread revive auth` opens it again"
        );
    }

    #[test]
    fn the_merging_notice_names_the_thread_and_the_retry_cost() {
        let notice = merging_notice(&auth());
        assert!(notice.contains("auth"), "{notice}");
        assert!(
            notice.contains("up to 3 if the digest is refused"),
            "{notice}"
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
}
