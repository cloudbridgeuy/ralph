use crate::chat_help::{topic_names, Command};
use crate::chat_hold::{word_completion, HoldCompletion};
use crate::chat_memory::Mode;
use crate::chat_send_it::SendItSub;
use crate::chat_stage::{Kind, StageVerb};
use crate::chat_status::{actionable_ids, HistoryFlag, InboxSub, WorkerState, WorkersSub};
use crate::chat_thread::{RowState, ThreadId};
use crate::chat_thread_cmd::{CloseFlag, LsFlag, MergeFlag, OpenFlag, ThreadSub};
use crate::chat_thread_id::ThreadRow;
use crate::chat_thread_model::THREAD_MODEL_ALIASES;
use crate::diff_command::{is_worker_id, DiffWord};
use crate::schedule_command::ScheduleSub;
use crate::tour::{command::Verb, saved::TourId};
use crate::watch_command::{WatchFlag, WatchSub};
use crate::worker_costs::views::View;
use crate::worker_costs::window::Window;
use std::collections::BTreeSet;
use std::ops::Range;

pub trait Keyword: Copy + 'static {
    const ALL: &'static [Self];

    fn word(self) -> &'static str;

    fn parse(word: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|keyword| keyword.word() == word)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecCompletion {
    pub span: Range<usize>,
    pub values: Vec<SpecValue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecValue {
    pub text: String,
    pub append_space: bool,
}

impl From<HoldCompletion> for SpecCompletion {
    fn from(found: HoldCompletion) -> Self {
        SpecCompletion {
            span: found.span,
            values: found
                .values
                .into_iter()
                .map(|text| SpecValue {
                    text,
                    append_space: false,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CompletionFacts<'a> {
    pub current: Option<&'a ThreadId>,
    pub threads: &'a [String],
    pub workers: &'a [WorkerState],
    pub tours: &'a [TourId],
    pub tour_workers: &'a [crate::worker::WorkerId],
    pub inbox_positions: &'a [crate::inbox::Position],
}

#[derive(Default)]
struct Offers {
    keywords: BTreeSet<String>,
    names: BTreeSet<String>,
}

impl Offers {
    fn keywords<'a>(words: impl IntoIterator<Item = &'a str>) -> Self {
        Offers {
            keywords: words.into_iter().map(str::to_string).collect(),
            ..Offers::default()
        }
    }

    fn names(names: impl IntoIterator<Item = String>) -> Self {
        Offers {
            names: names.into_iter().collect(),
            ..Offers::default()
        }
    }
}

pub fn completing_inbox_drop(before: &str) -> bool {
    before
        .rsplit_once(char::is_whitespace)
        .is_some_and(|(prefix, _)| {
            prefix
                .split_whitespace()
                .eq([Command::Inbox.name(), InboxSub::Drop.word()])
        })
}

pub fn spec_completions(
    line: &str,
    cursor: usize,
    facts: &CompletionFacts,
) -> Option<SpecCompletion> {
    let before = line.get(..cursor)?.trim_start();
    if !before.starts_with('/') {
        return None;
    }
    let partial = before
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or_default();
    let typed: Vec<&str> = before[..before.len() - partial.len()]
        .split_whitespace()
        .collect();
    let offers = match typed.split_first() {
        None => Offers::keywords(Command::ALL.map(Command::name)),
        Some((head, args)) => {
            let command = Command::ALL
                .into_iter()
                .find(|command| command.name() == *head)?;
            command_offers(command, args, partial, facts)
        }
    };
    let targets = offers.keywords.union(&offers.names).cloned().collect();
    let found = word_completion(partial, cursor, targets);
    let spaced = !line.get(cursor..)?.starts_with(char::is_whitespace);
    (!found.values.is_empty()).then(|| SpecCompletion {
        span: found.span,
        values: found
            .values
            .into_iter()
            .map(|text| SpecValue {
                append_space: spaced && offers.keywords.contains(&text),
                text,
            })
            .collect(),
    })
}

fn command_offers(
    command: Command,
    args: &[&str],
    partial: &str,
    facts: &CompletionFacts,
) -> Offers {
    match command {
        Command::Web => Offers::keywords(match args {
            [] => vec!["--tailscale", "--lan", "stop"],
            ["--tailscale"] => vec!["--lan"],
            ["--lan", _] => vec!["--tailscale"],
            _ => vec![],
        }),
        Command::Thread => thread_offers(args, partial, facts),
        Command::Inbox => match args {
            ["drop"] => {
                let mut offers = Offers::keywords(["--all"]);
                offers
                    .names
                    .extend(facts.inbox_positions.iter().map(ToString::to_string));
                offers
            }
            _ => first_word::<InboxSub>(args),
        },
        Command::Watch => watch_offers(args),
        Command::Schedule => first_word::<ScheduleSub>(args),
        Command::SendIt => first_word::<SendItSub>(args),
        Command::Stage => stage_offers(args),
        Command::Diff => diff_offers(args, facts),
        Command::Tour => match args {
            [] => every::<Verb>(),
            ["list"] => Offers::names(facts.tour_workers.iter().map(ToString::to_string)),
            ["open"] => Offers::names(facts.tours.iter().map(ToString::to_string)),
            ["delete"] => Offers {
                keywords: facts.tours.iter().map(ToString::to_string).collect(),
                ..Offers::default()
            },
            ["delete", id] if TourId::parse(id).is_ok() => Offers::names(["--yes".to_owned()]),
            ["worker"] => Offers::names(
                facts
                    .workers
                    .iter()
                    .filter(|worker| matches!(worker.state, crate::workers_view::RowState::Live(_)))
                    .filter(|worker| crate::worker::WorkerId::parse(&worker.id).is_ok())
                    .map(|worker| worker.id.clone()),
            ),
            _ => Offers::default(),
        },
        Command::Workers => workers_offers(args, facts),
        Command::Answer | Command::Open if args.is_empty() => {
            Offers::names(actionable_ids(facts.workers))
        }
        Command::Read => read_offers(args),
        Command::Search if !args.is_empty() => cursor_offers(args),
        Command::Rules if args.is_empty() => every::<HistoryFlag>(),
        Command::Help if args.is_empty() => Offers::keywords(topic_names()),
        Command::Help
        | Command::Hold
        | Command::Nudge
        | Command::Config
        | Command::View
        | Command::Rerender
        | Command::Answer
        | Command::Open
        | Command::Zoom
        | Command::Recall
        | Command::Search
        | Command::Rules
        | Command::Mute
        | Command::Info => Offers::default(),
    }
}

fn worker_ids<'a>(facts: &'a CompletionFacts) -> impl Iterator<Item = String> + 'a {
    facts.workers.iter().map(|worker| worker.id.clone())
}

fn every<K: Keyword>() -> Offers {
    Offers::keywords(K::ALL.iter().copied().map(K::word))
}

fn first_word<K: Keyword>(args: &[&str]) -> Offers {
    match args {
        [] => every::<K>(),
        _ => Offers::default(),
    }
}

fn watch_offers(args: &[&str]) -> Offers {
    let [word] = args else {
        return first_word::<WatchSub>(args);
    };
    match WatchSub::parse(word) {
        Some(WatchSub::Start) => every::<WatchFlag>(),
        Some(WatchSub::List | WatchSub::Stop) | None => Offers::default(),
    }
}

fn stage_offers(args: &[&str]) -> Offers {
    let [word] = args else {
        return first_word::<StageVerb>(args);
    };
    match StageVerb::parse(word) {
        Some(StageVerb::Add) => every::<Kind>(),
        Some(StageVerb::Raw | StageVerb::Done | StageVerb::Edit) | None => Offers::default(),
    }
}

fn diff_offers(args: &[&str], facts: &CompletionFacts) -> Offers {
    let Some((first, rest)) = args.split_first() else {
        return every::<DiffWord>();
    };
    match (DiffWord::parse(first), rest) {
        (Some(DiffWord::Worker), []) => Offers::names(worker_ids(facts)),
        (Some(DiffWord::Worker), [id]) if is_worker_id(id) => {
            let windows = DiffWord::ALL
                .iter()
                .copied()
                .filter(|word| word.window().is_some());
            Offers::keywords(windows.map(Keyword::word))
        }
        (Some(DiffWord::Worker | DiffWord::Now | DiffWord::Last | DiffWord::Ago) | None, _) => {
            Offers::default()
        }
    }
}

fn workers_offers(args: &[&str], facts: &CompletionFacts) -> Offers {
    let Some((first, rest)) = args.split_first() else {
        let mut offers = every::<WorkersSub>();
        offers.names.extend(worker_ids(facts));
        return offers;
    };
    match WorkersSub::parse(first) {
        Some(WorkersSub::Costs) => costs_offers(rest),
        None => Offers::default(),
    }
}

fn costs_offers(args: &[&str]) -> Offers {
    match args {
        [] => {
            let mut offers = every::<View>();
            offers.keywords.extend(every::<Window>().keywords);
            offers
        }
        [view] if View::parse(view).is_some() => every::<Window>(),
        _ => Offers::default(),
    }
}

fn read_offers(args: &[&str]) -> Offers {
    match args {
        [id] if HistoryFlag::parse(id).is_none() => {
            let mut offers = every::<Mode>();
            offers.keywords.extend(every::<HistoryFlag>().keywords);
            offers
        }
        [_, mode] if Mode::parse(mode).is_some() => cursor_offers(args),
        _ => Offers::default(),
    }
}

fn cursor_offers(args: &[&str]) -> Offers {
    if args.iter().any(|word| HistoryFlag::parse(word).is_some()) {
        Offers::default()
    } else {
        every::<HistoryFlag>()
    }
}

pub fn thread_completion_names(rows: &[ThreadRow], current: Option<&ThreadId>) -> Vec<String> {
    let open: Vec<&ThreadRow> = rows
        .iter()
        .filter(|row| row.state == RowState::Open)
        .collect();
    let mut names: Vec<String> = open
        .iter()
        .filter(|row| Some(&row.id) != current)
        .map(|row| {
            let matches = open.iter().filter(|other| other.label == row.label).count();
            if matches > 1 {
                row.id.to_string()
            } else if row.label.as_str().chars().any(char::is_whitespace) {
                let escaped = row
                    .label
                    .as_str()
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"");
                format!("\"{escaped}\"")
            } else {
                row.label.to_string()
            }
        })
        .collect();
    names.sort();
    names
}

fn thread_offers(args: &[&str], partial: &str, facts: &CompletionFacts) -> Offers {
    let Some((first, rest)) = args.split_first() else {
        let subs = ThreadSub::ALL.iter().copied().filter(|sub| {
            facts.current.is_some() || !matches!(sub, ThreadSub::Close | ThreadSub::Main)
        });
        return Offers::keywords(subs.map(Keyword::word));
    };
    match ThreadSub::parse(first) {
        Some(ThreadSub::Switch) if rest.is_empty() => {
            let current = facts.current.map(ThreadId::as_str);
            let others = facts
                .threads
                .iter()
                .filter(|name| Some(name.as_str()) != current);
            Offers::names(others.cloned())
        }
        Some(ThreadSub::Open) => open_offers(rest, partial),
        Some(ThreadSub::Merge) => merge_offers(rest, partial, facts),
        Some(ThreadSub::Close) if rest.is_empty() && facts.current.is_some() => {
            every::<CloseFlag>()
        }
        Some(ThreadSub::Ls) if rest.is_empty() => every::<LsFlag>(),
        Some(ThreadSub::Drop | ThreadSub::Park | ThreadSub::Pull)
            if rest.is_empty() && facts.current.is_none() =>
        {
            Offers::names(facts.threads.iter().cloned())
        }
        Some(
            ThreadSub::Switch
            | ThreadSub::Close
            | ThreadSub::Drop
            | ThreadSub::Ls
            | ThreadSub::Main
            | ThreadSub::Park
            | ThreadSub::Pull
            | ThreadSub::Revive
            | ThreadSub::Surf,
        )
        | None => Offers::default(),
    }
}

fn open_offers(args: &[&str], partial: &str) -> Offers {
    if args.last().and_then(|word| OpenFlag::parse(word)) == Some(OpenFlag::Model) {
        return Offers::keywords(THREAD_MODEL_ALIASES);
    }
    let mut used = Vec::new();
    let mut names = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match OpenFlag::parse(word) {
            Some(flag) => {
                used.push(flag);
                match flag {
                    OpenFlag::Model => {
                        words.next();
                    }
                    OpenFlag::AutoMerge | OpenFlag::AutoDrop | OpenFlag::New => {}
                }
            }
            None => names.push(*word),
        }
    }
    if !takes_flag(&names, partial) {
        return Offers::default();
    }
    let unused = OpenFlag::ALL
        .iter()
        .copied()
        .filter(|flag| !used.iter().any(|used| flag.excludes(*used)));
    Offers::keywords(unused.map(Keyword::word))
}

fn merge_offers(args: &[&str], partial: &str, facts: &CompletionFacts) -> Offers {
    let names: Vec<&str> = args
        .iter()
        .copied()
        .filter(|word| MergeFlag::typed(word).is_none())
        .collect();
    let takes_view = names.len() == args.len() && takes_flag(&names, partial);
    let flags = MergeFlag::ALL.iter().copied().filter(|_| takes_view);
    let mut offers = Offers::keywords(flags.map(Keyword::word));
    if names.is_empty() && facts.current.is_none() {
        offers.names.extend(facts.threads.iter().cloned());
    }
    offers
}

fn takes_flag(names: &[&str], partial: &str) -> bool {
    match names {
        [] => partial.starts_with('-'),
        [name] => !name.starts_with("--"),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
