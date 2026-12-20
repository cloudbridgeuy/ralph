use crate::chat_status::{truncate_to_width, Status, WorkerState};
use crate::chat_thread_id::ThreadLabel;
use crate::code_frame::Columns;
use crate::sanitize::strip_controls;
use crate::worker::shell_quote;
use serde::{Deserialize, Serialize};
use std::fmt;
use unicode_width::UnicodeWidthStr;

const MAX_ID_CHARS: usize = 32;
const NO_OUTPUT_PANE: &str = "no output pane";
const NOTICE_LEAD: &str = "―― ";
const NOTICE_RULE: &str = "―";
const NOTICE_END: &str = "――";
const FACTS_INDENT: &str = "   ";
const MIN_RULED: usize = 8;
pub const INFO_ONLY_IN_PANE: &str =
    "/info runs only in the prompt pane: ralph chat --connect <socket> --prompt";

const MOODS: [&str; 32] = [
    "amber", "bold", "brisk", "calm", "clever", "cosy", "crisp", "eager", "fair", "gentle", "glad",
    "happy", "hardy", "jolly", "keen", "kind", "lively", "lucky", "mellow", "merry", "neat",
    "nimble", "proud", "quick", "quiet", "sharp", "shy", "snug", "sunny", "swift", "warm", "witty",
];

const ANIMALS: [&str; 32] = [
    "badger", "beaver", "bison", "crane", "dove", "falcon", "finch", "gecko", "heron", "ibis",
    "koala", "lark", "lemur", "llama", "lynx", "marten", "mole", "moose", "newt", "otter", "owl",
    "panda", "pika", "puffin", "quail", "raven", "robin", "seal", "stork", "swan", "tapir", "wren",
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PairId(String);

impl PairId {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
        let dashed = raw.starts_with('-') || raw.ends_with('-');
        let fits = (1..=MAX_ID_CHARS).contains(&raw.len());
        if fits && !dashed && raw.chars().all(|c| plain(c) || c == '-') {
            Ok(Self(raw.to_string()))
        } else {
            Err(format!(
                "pair id '{raw}' must be 1 to {MAX_ID_CHARS} lowercase letters, digits and dashes, \
                 with no dash at either end"
            ))
        }
    }

    pub fn generate(seed: u64) -> Self {
        let pick = |words: &[&'static str], seed: u64| words[(seed % words.len() as u64) as usize];
        Self(format!(
            "{}-{}",
            pick(&MOODS, seed),
            pick(&ANIMALS, seed / MOODS.len() as u64)
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PairId {
    type Error = String;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::parse(&raw)
    }
}

impl From<PairId> for String {
    fn from(id: PairId) -> Self {
        id.0
    }
}

impl fmt::Display for PairId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairRole {
    Prompt,
    Output,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairSeat {
    pub id: PairId,
    pub role: PairRole,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairFacts {
    pub id: PairId,
    pub outputs: usize,
}

pub fn refusal<'a>(
    mut taken: impl Iterator<Item = &'a PairSeat>,
    wanted: &PairSeat,
) -> Option<String> {
    let clashes = wanted.role == PairRole::Prompt && taken.any(|seat| seat == wanted);
    clashes.then(|| {
        format!(
            "pair {} is already in use by another prompt pane. Pass --pair <id> to choose another.",
            wanted.id
        )
    })
}

pub fn facts<'a>(others: impl Iterator<Item = &'a PairSeat>, own: &PairSeat) -> Option<PairFacts> {
    let output = PairSeat {
        id: own.id.clone(),
        role: PairRole::Output,
    };
    (own.role == PairRole::Prompt).then(|| PairFacts {
        id: own.id.clone(),
        outputs: others.filter(|seat| **seat == output).count(),
    })
}

pub fn leader<'a, T>(
    mut seats: impl Iterator<Item = (&'a PairSeat, T)>,
    own: &PairSeat,
) -> Option<T> {
    let prompt = PairSeat {
        id: own.id.clone(),
        role: PairRole::Prompt,
    };
    (own.role == PairRole::Output)
        .then(|| seats.find_map(|(seat, held)| (*seat == prompt).then_some(held)))
        .flatten()
}

pub fn no_prompt_pane(id: &PairId) -> String {
    format!(
        "no prompt pane has pair {id}. Start one with: ralph chat --connect <socket> --prompt --pair {id}"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Followed {
    First,
    Switched,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Main,
    Thread(ThreadLabel),
}

impl Place {
    pub fn of(thread: Option<ThreadLabel>) -> Self {
        thread.map_or(Self::Main, Self::Thread)
    }

    fn name(&self) -> &str {
        match self {
            Self::Main => "main",
            Self::Thread(label) => label.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Came {
    First,
    From(Place),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "turn", rename_all = "snake_case")]
pub enum LastTurn {
    None,
    Running,
    Done { sent: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerCount {
    pub running: usize,
    pub blocked: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadFacts {
    pub last: LastTurn,
    pub workers: WorkerCount,
    pub unread: usize,
}

pub struct Arrival<'a> {
    pub pair: &'a PairId,
    pub at: &'a Place,
    pub came: &'a Came,
    pub facts: Option<&'a ThreadFacts>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrivalNotice {
    pub place: String,
    pub origin: Option<String>,
    pub fill: usize,
    pub tail: Option<String>,
    pub facts: Option<String>,
}

impl ArrivalNotice {
    pub fn plain(&self) -> String {
        self.styled(str::to_string, str::to_string)
    }

    pub fn styled(&self, place: impl Fn(&str) -> String, rule: impl Fn(&str) -> String) -> String {
        let mut out = place(&self.place);
        if self.fill > 0 {
            out = format!("{}{out}", rule(NOTICE_LEAD));
            if let Some(origin) = &self.origin {
                out = format!("{out} {origin}");
            }
            out = format!("{out} {}", rule(&NOTICE_RULE.repeat(self.fill)));
            if let Some(tail) = &self.tail {
                out = format!("{out} {tail} {}", rule(NOTICE_END));
            }
        }
        match &self.facts {
            Some(facts) => format!("{out}\n{facts}"),
            None => out,
        }
    }
}

pub fn arrival_notice(arrival: &Arrival<'_>, width: Columns) -> ArrivalNotice {
    let width = usize::from(width.0);
    let place = arrival.at.name();
    let facts = arrival
        .facts
        .and_then(facts_line)
        .map(|line| clipped(&format!("{FACTS_INDENT}{line}"), width));
    let bare = ArrivalNotice {
        place: clipped(place, width),
        origin: None,
        fill: 0,
        tail: None,
        facts,
    };
    if width < MIN_RULED {
        return bare;
    }
    let origin = match arrival.came {
        Came::First => None,
        Came::From(from) => Some(format!("← {}", from.name())),
    };
    let tail = match arrival.came {
        Came::First => format!("following {}", arrival.pair),
        Came::From(_) => arrival.pair.to_string(),
    };
    let tries = [(origin.clone(), Some(tail)), (origin, None), (None, None)];
    let fitted = tries.into_iter().find_map(|(origin, tail)| {
        let used = header_width(place, origin.as_deref(), tail.as_deref());
        (used < width).then(|| ArrivalNotice {
            place: place.to_string(),
            origin,
            fill: width - used,
            tail,
            ..bare.clone()
        })
    });
    fitted.unwrap_or_else(|| {
        let room = width - header_width("", None, None) - 1;
        ArrivalNotice {
            place: clipped(place, room),
            fill: 1,
            ..bare
        }
    })
}

pub fn thread_facts(status: &Status, last: LastTurn) -> ThreadFacts {
    let count = |kept: fn(&WorkerState) -> bool| status.workers.iter().filter(|w| kept(w)).count();
    ThreadFacts {
        last,
        workers: WorkerCount {
            running: count(WorkerState::is_running),
            blocked: count(WorkerState::is_blocked),
        },
        unread: status.unread,
    }
}

fn header_width(place: &str, origin: Option<&str>, tail: Option<&str>) -> usize {
    let lead = NOTICE_LEAD.width() + place.width() + 1;
    let origin = origin.map_or(0, |origin| origin.width() + 1);
    let tail = tail.map_or(0, |tail| tail.width() + NOTICE_END.width() + 2);
    lead + origin + tail
}

fn facts_line(facts: &ThreadFacts) -> Option<String> {
    let plural = |count: usize| if count == 1 { "" } else { "s" };
    let turn = match &facts.last {
        LastTurn::None => None,
        LastTurn::Running => Some("turn running".to_string()),
        LastTurn::Done { sent } => Some(format!("last turn done: \"{}\"", one_line(sent))),
    };
    let WorkerCount { running, blocked } = facts.workers;
    let parts: Vec<String> = turn
        .into_iter()
        .chain((running > 0).then(|| format!("{running} worker{}", plural(running))))
        .chain((blocked > 0).then(|| format!("{blocked} blocked")))
        .chain((facts.unread > 0).then(|| format!("{} unread", facts.unread)))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn one_line(text: &str) -> String {
    strip_controls(text).replace(['\n', '\t'], " ")
}

fn clipped(text: &str, width: usize) -> String {
    match text.width() <= width {
        true => text.to_string(),
        false if width == 0 => String::new(),
        false => format!("{}…", truncate_to_width(text, width - 1)),
    }
}

pub fn status_segment(id: &PairId, facts: Option<&PairFacts>) -> String {
    match attached_outputs(id, facts) == Some(0) {
        true => format!("pair {id} · {NO_OUTPUT_PANE}"),
        false => format!("pair {id}"),
    }
}

pub fn attached_outputs(id: &PairId, facts: Option<&PairFacts>) -> Option<usize> {
    facts
        .filter(|facts| facts.id == *id)
        .map(|facts| facts.outputs)
}

pub fn output_toast(was: Option<usize>, now: Option<usize>) -> Option<String> {
    let news = match (was, now) {
        (None, Some(0)) => NO_OUTPUT_PANE,
        (Some(1..), Some(0)) => "output pane left",
        _ => return None,
    };
    Some(format!("{news} · /info for the command"))
}

pub struct PairInfo<'a> {
    pub id: &'a PairId,
    pub target: &'a str,
    pub facts: Option<&'a PairFacts>,
    pub thread: Option<&'a str>,
}

pub fn info_text(info: &PairInfo<'_>) -> String {
    let id = info.id;
    let attached = match attached_outputs(id, info.facts) {
        None => "unknown".to_string(),
        Some(0) => "no".to_string(),
        Some(count) => format!("yes ({count})"),
    };
    format!(
        "pair: {id}\n\
         output pane: ralph chat --connect {} --output --follow {id}\n\
         output pane attached: {attached}\n\
         thread: {}",
        shell_quote(info.target),
        info.thread.unwrap_or("main")
    )
}

pub fn left_line(id: &PairId) -> String {
    format!("prompt `{id}` left")
}

pub fn presence_line(id: &PairId, was: Option<bool>, present: bool) -> Option<String> {
    match (was, present) {
        (None, false) => Some(format!(
            "waiting for prompt `{id}`. Start one with: ralph chat --connect <socket> --prompt --pair {id}"
        )),
        (Some(true), false) => Some(left_line(id)),
        _ => None,
    }
}

pub fn only_prompt(prompts: &[PairId]) -> Result<PairId, String> {
    match prompts {
        [only] => Ok(only.clone()),
        [] => Err(
            "no prompt pane is connected. Start one with --prompt, or pass --follow <id>."
                .to_string(),
        ),
        several => Err(format!(
            "several prompt panes are connected: {}. Pass --follow <id> to choose one.",
            several
                .iter()
                .map(PairId::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionKind {
    YesNo,
    YesNoAlways,
}

pub fn pending_hint(kind: QuestionKind) -> &'static str {
    match kind {
        QuestionKind::YesNo => "answer pending: y/n (? shows the question)",
        QuestionKind::YesNoAlways => "answer pending: y/n/a (? shows the question)",
    }
}

pub fn asks_again(typed: &str) -> bool {
    typed.trim() == "?"
}

pub fn answer_line(answer: Option<&str>) -> String {
    match answer.map(str::trim) {
        Some("") => "answered with an empty line".to_string(),
        Some(given) => format!("answered: {given}"),
        None => "not answered".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_status::{WorkerActivity, WorkerState};
    use crate::chat_thread_id::ThreadLabel;
    use crate::workers_view::RowState;
    use std::collections::BTreeSet;
    use unicode_width::UnicodeWidthStr;

    fn id(raw: &str) -> PairId {
        PairId::parse(raw).unwrap()
    }

    fn seat(raw: &str, role: PairRole) -> PairSeat {
        PairSeat { id: id(raw), role }
    }

    #[test]
    fn a_generated_id_is_two_readable_words_and_parses() {
        assert_eq!(PairId::generate(0).as_str(), "amber-badger");
        assert_eq!(PairId::generate(3 + 32 * 19).as_str(), "calm-otter");
        let ids: BTreeSet<PairId> = (0..1024).map(PairId::generate).collect();
        assert_eq!(ids.len(), 1024);
        for generated in ids {
            assert_eq!(PairId::parse(generated.as_str()), Ok(generated.clone()));
            assert_eq!(generated.as_str().split('-').count(), 2);
        }
        assert_eq!(PairId::generate(u64::MAX), PairId::generate(1023));
    }

    #[test]
    fn an_id_is_lowercase_letters_digits_and_inner_dashes() {
        for good in ["a", "calm-otter", "desk-2", &"a".repeat(32)] {
            assert_eq!(PairId::parse(good).map(String::from), Ok(good.to_string()));
        }
        for bad in ["", "-a", "a-", "Calm", "a b", "a\u{1b}[2J", &"a".repeat(33)] {
            let error = PairId::parse(bad).unwrap_err();
            assert!(error.contains("lowercase letters, digits and dashes"));
        }
    }

    #[test]
    fn an_id_off_the_wire_is_parsed() {
        assert_eq!(serde_json::to_string(&id("desk-2")).unwrap(), "\"desk-2\"");
        assert_eq!(
            serde_json::from_str::<PairId>("\"desk-2\"").unwrap(),
            id("desk-2")
        );
        assert!(serde_json::from_str::<PairId>("\"Desk 2\"").is_err());
    }

    #[test]
    fn only_a_second_prompt_pane_on_one_id_is_refused() {
        let taken = [
            seat("calm-otter", PairRole::Prompt),
            seat("calm-otter", PairRole::Output),
            seat("shy-wren", PairRole::Output),
        ];
        let refused = refusal(taken.iter(), &seat("calm-otter", PairRole::Prompt)).unwrap();
        assert!(refused.starts_with("pair calm-otter is already in use"));
        for free in [
            seat("calm-otter", PairRole::Output),
            seat("shy-wren", PairRole::Prompt),
            seat("keen-lynx", PairRole::Prompt),
        ] {
            assert_eq!(refusal(taken.iter(), &free), None, "{free:?}");
        }
    }

    #[test]
    fn a_prompt_pane_counts_the_output_panes_on_its_id() {
        let others = [
            seat("calm-otter", PairRole::Output),
            seat("calm-otter", PairRole::Output),
            seat("shy-wren", PairRole::Output),
            seat("shy-wren", PairRole::Prompt),
        ];
        let count = |own: PairSeat| facts(others.iter(), &own).map(|facts| facts.outputs);
        assert_eq!(count(seat("calm-otter", PairRole::Prompt)), Some(2));
        assert_eq!(count(seat("keen-lynx", PairRole::Prompt)), Some(0));
        assert_eq!(count(seat("calm-otter", PairRole::Output)), None);
    }

    #[test]
    fn the_status_segment_warns_only_when_it_knows_nobody_follows() {
        let own = id("calm-otter");
        let with = |outputs| PairFacts {
            id: own.clone(),
            outputs,
        };
        assert_eq!(
            status_segment(&own, Some(&with(0))),
            "pair calm-otter · no output pane"
        );
        assert_eq!(status_segment(&own, Some(&with(1))), "pair calm-otter");
        assert_eq!(status_segment(&own, None), "pair calm-otter");
        let stale = PairFacts {
            id: id("shy-wren"),
            outputs: 0,
        };
        assert_eq!(status_segment(&own, Some(&stale)), "pair calm-otter");
    }

    #[test]
    fn a_toast_says_when_the_pane_starts_alone_or_its_last_output_pane_leaves() {
        assert_eq!(
            output_toast(None, Some(0)).as_deref(),
            Some("no output pane · /info for the command")
        );
        assert_eq!(
            output_toast(Some(2), Some(0)).as_deref(),
            Some("output pane left · /info for the command")
        );
        for (was, now) in [
            (None, None),
            (None, Some(1)),
            (Some(0), Some(0)),
            (Some(0), Some(1)),
            (Some(2), Some(1)),
            (Some(1), None),
        ] {
            assert_eq!(output_toast(was, now), None, "{was:?} -> {now:?}");
        }
    }

    #[test]
    fn info_names_the_pair_the_output_pane_command_whether_one_follows_and_the_thread() {
        let own = id("calm-otter");
        let facts = |outputs| PairFacts {
            id: own.clone(),
            outputs,
        };
        let info = |facts: Option<&PairFacts>, thread: Option<&str>| {
            info_text(&PairInfo {
                id: &own,
                target: "/tmp/my serve.sock",
                facts,
                thread,
            })
        };
        assert_eq!(
            info(Some(&facts(0)), None),
            "pair: calm-otter\n\
             output pane: ralph chat --connect '/tmp/my serve.sock' --output --follow calm-otter\n\
             output pane attached: no\n\
             thread: main"
        );
        let two = info(Some(&facts(2)), Some("auth"));
        assert!(two.contains("output pane attached: yes (2)\n"), "{two}");
        assert!(two.ends_with("thread: auth"), "{two}");
        let stale = PairFacts {
            id: id("shy-wren"),
            outputs: 3,
        };
        for unknown in [None, Some(&stale)] {
            let shown = info(unknown, None);
            assert!(shown.contains("output pane attached: unknown\n"), "{shown}");
        }
    }

    #[test]
    fn an_output_seat_finds_what_the_prompt_seat_on_its_id_holds() {
        let seats = [
            (seat("shy-wren", PairRole::Prompt), "wren"),
            (seat("calm-otter", PairRole::Output), "other output"),
            (seat("calm-otter", PairRole::Prompt), "otter"),
        ];
        let led = |own: PairSeat| leader(seats.iter().map(|(seat, held)| (seat, *held)), &own);
        assert_eq!(led(seat("calm-otter", PairRole::Output)), Some("otter"));
        assert_eq!(led(seat("shy-wren", PairRole::Output)), Some("wren"));
        assert_eq!(led(seat("keen-lynx", PairRole::Output)), None);
        assert_eq!(led(seat("calm-otter", PairRole::Prompt)), None);
    }

    #[test]
    fn a_follow_with_no_prompt_pane_is_refused_by_the_name_of_the_id() {
        let refused = no_prompt_pane(&id("keen-lynx"));
        assert!(refused.starts_with("no prompt pane has pair keen-lynx"));
        assert!(refused.contains("--prompt --pair keen-lynx"));
    }

    fn auth() -> Place {
        Place::Thread(ThreadLabel::parse("auth").unwrap())
    }

    fn notice(at: &Place, came: &Came, facts: Option<&ThreadFacts>, width: u16) -> ArrivalNotice {
        let pair = id("calm-otter");
        let arrival = Arrival {
            pair: &pair,
            at,
            came,
            facts,
        };
        arrival_notice(&arrival, Columns(width))
    }

    fn waiting(last: LastTurn, running: usize, blocked: usize, unread: usize) -> ThreadFacts {
        ThreadFacts {
            last,
            workers: WorkerCount { running, blocked },
            unread,
        }
    }

    fn done(sent: &str) -> LastTurn {
        LastTurn::Done { sent: sent.into() }
    }

    fn rules(count: usize) -> String {
        "―".repeat(count)
    }

    #[test]
    fn an_arrival_names_the_thread_where_it_came_from_and_the_pair() {
        let shown = notice(&auth(), &Came::From(Place::Main), None, 64);
        assert_eq!(shown.place, "auth");
        assert_eq!(shown.origin.as_deref(), Some("← main"));
        assert_eq!(shown.tail.as_deref(), Some("calm-otter"));
        assert_eq!(shown.facts, None);
        let expected = format!("―― auth ← main {} calm-otter ――", rules(35));
        assert_eq!(shown.plain(), expected);
        assert_eq!(shown.plain().width(), 64);
        let back = notice(&Place::Main, &Came::From(auth()), None, 64).plain();
        assert!(back.starts_with("―― main ← auth ―"), "{back}");
    }

    #[test]
    fn a_first_follow_says_following_and_has_no_origin() {
        let shown = notice(&Place::Main, &Came::First, None, 64);
        assert_eq!(shown.origin, None);
        assert_eq!(shown.tail.as_deref(), Some("following calm-otter"));
        let expected = format!("―― main {} following calm-otter ――", rules(32));
        assert_eq!(shown.plain(), expected);
    }

    #[test]
    fn a_quiet_thread_or_missing_facts_has_no_facts_line() {
        let quiet = waiting(LastTurn::None, 0, 0, 0);
        for facts in [None, Some(&quiet)] {
            let shown = notice(&auth(), &Came::From(Place::Main), facts, 64);
            assert_eq!(shown.facts, None);
            assert!(!shown.plain().contains('\n'));
        }
    }

    #[test]
    fn a_running_turn_is_named_and_a_done_turn_quotes_what_was_sent() {
        let busy = waiting(LastTurn::Running, 2, 1, 3);
        let shown = notice(&auth(), &Came::From(Place::Main), Some(&busy), 64);
        assert_eq!(
            shown.facts.as_deref(),
            Some("   turn running · 2 workers · 1 blocked · 3 unread")
        );
        let header = format!("―― auth ← main {} calm-otter ――", rules(35));
        let expected = format!("{header}\n   turn running · 2 workers · 1 blocked · 3 unread");
        assert_eq!(shown.plain(), expected);
        let ended = waiting(done("bump the proto version"), 0, 0, 3);
        let back = notice(&Place::Main, &Came::From(auth()), Some(&ended), 64);
        assert_eq!(
            back.facts.as_deref(),
            Some("   last turn done: \"bump the proto version\" · 3 unread")
        );
    }

    #[test]
    fn zero_workers_and_zero_unread_are_left_out() {
        let line = |facts: ThreadFacts| notice(&auth(), &Came::First, Some(&facts), 64).facts;
        assert_eq!(
            line(waiting(LastTurn::None, 0, 0, 2)).as_deref(),
            Some("   2 unread")
        );
        assert_eq!(
            line(waiting(LastTurn::None, 1, 0, 0)).as_deref(),
            Some("   1 worker")
        );
        assert_eq!(
            line(waiting(LastTurn::Running, 0, 0, 0)).as_deref(),
            Some("   turn running")
        );
    }

    #[test]
    fn a_narrow_pane_drops_the_pair_then_the_origin_then_clips_the_name() {
        let at = |width| notice(&auth(), &Came::From(Place::Main), None, width).plain();
        assert_eq!(at(30), format!("―― auth ← main {} calm-otter ――", rules(1)));
        assert_eq!(at(29), format!("―― auth ← main {}", rules(14)));
        assert_eq!(at(16), format!("―― auth ← main {}", rules(1)));
        assert_eq!(at(15), format!("―― auth {}", rules(7)));
        assert_eq!(at(9), format!("―― auth {}", rules(1)));
        assert_eq!(at(8), format!("―― au… {}", rules(1)));
        assert_eq!(at(7), "auth");
        assert_eq!(at(3), "au…");
        let busy = waiting(LastTurn::Running, 2, 0, 0);
        let narrow = notice(&auth(), &Came::From(Place::Main), Some(&busy), 24);
        assert_eq!(narrow.facts.as_deref(), Some("   turn running · 2 wor…"));
    }

    #[test]
    fn no_notice_line_is_wider_than_the_pane() {
        let long = Place::Thread(ThreadLabel::parse(&"long-thread-name-".repeat(4)).unwrap());
        let busy = waiting(done(&"sent text ".repeat(12)), 12, 3, 40);
        for width in 1..=120u16 {
            for came in [Came::First, Came::From(auth())] {
                for at in [&long, &Place::Main] {
                    let shown = notice(at, &came, Some(&busy), width).plain();
                    let mut lines = shown.lines();
                    let header = lines.next().unwrap_or_default();
                    match width {
                        8.. => assert_eq!(header.width(), usize::from(width), "{shown}"),
                        _ => assert!(header.width() <= usize::from(width), "{shown}"),
                    }
                    for line in lines {
                        assert!(line.width() <= usize::from(width), "{width}: {line}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_label_or_sent_text_loses_its_controls() {
        assert!(ThreadLabel::parse("au\u{1b}[2Jth").is_err());
        let sent = waiting(done("hi\u{1b}[2J\nthere\tyou"), 0, 0, 0);
        let shown = notice(&auth(), &Came::First, Some(&sent), 64);
        assert_eq!(
            shown.facts.as_deref(),
            Some("   last turn done: \"hi[2J there you\"")
        );
    }

    #[test]
    fn thread_facts_count_running_and_blocked_workers_and_skip_gone_ones() {
        let worker = |state| WorkerState {
            id: "w".into(),
            state,
        };
        let status = Status {
            unread: 3,
            workers: vec![
                worker(RowState::Live(WorkerActivity::Running)),
                worker(RowState::Live(WorkerActivity::Permission)),
                worker(RowState::Live(WorkerActivity::Idle)),
                worker(RowState::Gone),
            ],
            ..Status::default()
        };
        assert_eq!(
            thread_facts(&status, LastTurn::Running),
            waiting(LastTurn::Running, 2, 1, 3)
        );
        assert_eq!(
            serde_json::to_value(waiting(done("hi"), 2, 1, 3)).unwrap(),
            serde_json::json!({
                "last": {"turn": "done", "sent": "hi"},
                "workers": {"running": 2, "blocked": 1},
                "unread": 3
            })
        );
    }

    #[test]
    fn an_output_pane_waits_for_its_prompt_pane_and_says_when_it_leaves() {
        let own = id("calm-otter");
        let waiting = presence_line(&own, None, false).unwrap();
        assert!(waiting.starts_with("waiting for prompt `calm-otter`"));
        assert_eq!(
            presence_line(&own, Some(true), false),
            Some("prompt `calm-otter` left".to_string())
        );
        for (was, present) in [(None, true), (Some(true), true), (Some(false), false)] {
            assert_eq!(presence_line(&own, was, present), None, "{was:?} {present}");
        }
        assert_eq!(presence_line(&own, Some(false), true), None);
    }

    #[test]
    fn an_output_pane_alone_takes_the_only_prompt_pane_and_names_the_choices() {
        assert_eq!(only_prompt(&[id("one")]), Ok(id("one")));
        assert!(only_prompt(&[])
            .unwrap_err()
            .starts_with("no prompt pane is connected"));
        let several = only_prompt(&[id("one"), id("two")]).unwrap_err();
        assert!(
            several.contains("one, two") && several.contains("--follow"),
            "{several}"
        );
    }

    #[test]
    fn a_question_has_a_one_line_hint_and_an_answer_has_a_line() {
        assert_eq!(
            pending_hint(QuestionKind::YesNo),
            "answer pending: y/n (? shows the question)"
        );
        assert_eq!(
            pending_hint(QuestionKind::YesNoAlways),
            "answer pending: y/n/a (? shows the question)"
        );
        assert!(asks_again("?"));
        assert!(asks_again(" ?\n"));
        assert!(!asks_again("n"));
        assert_eq!(answer_line(Some("n\n")), "answered: n");
        assert_eq!(answer_line(Some(" ")), "answered with an empty line");
        assert_eq!(answer_line(None), "not answered");
    }
}
