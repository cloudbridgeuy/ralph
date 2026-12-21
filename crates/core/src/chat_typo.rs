use crate::chat_command::leading_command;
use crate::chat_help::{topic_names, Command};
use crate::chat_mute::UNMUTE;
use std::ops::Range;
use strsim::osa_distance;

const LONG_NAME: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Command,
    Topic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typo {
    kind: Kind,
    line: String,
    word: Range<usize>,
    near: Vec<&'static str>,
}

impl Typo {
    pub fn command(line: &str) -> Option<Self> {
        let word = leading_command(line)?;
        let near = nearest(&line[word.clone()], command_names());
        (!near.is_empty()).then(|| Self {
            kind: Kind::Command,
            line: line.to_string(),
            word,
            near,
        })
    }

    pub fn topic(line: &str) -> Option<Self> {
        let line = line.trim_end();
        let words = Command::Help.args(line)?.trim_start();
        if words.is_empty() || words.contains(char::is_whitespace) {
            return None;
        }
        let topic = bare(words);
        Some(Self {
            kind: Kind::Topic,
            line: line.to_string(),
            word: line.len() - topic.len()..line.len(),
            near: nearest(topic, topic_names()),
        })
    }

    pub fn names_skill(&self, skills: &[String]) -> bool {
        self.kind == Kind::Command && skills.iter().any(|skill| skill == bare(self.typed()))
    }

    pub fn notice(&self) -> String {
        let unknown = match self.kind {
            Kind::Command => "Unknown command",
            Kind::Topic => "No help topic",
        };
        let hint = match self.near.as_slice() {
            [] => format!("Topics: {}", topic_names().collect::<Vec<_>>().join(", ")),
            near => format!("Did you mean {}?", near.join(" or ")),
        };
        let enter = self.fix().map_or("", |_| "Enter runs the corrected line. ");
        format!(
            "{unknown} {}. {hint}\n{enter}To send it as typed, start it with //.",
            self.typed()
        )
    }

    pub fn draft(&self) -> String {
        let mut line = self.line.clone();
        if let Some(name) = self.fix() {
            line.replace_range(self.word.clone(), name);
        }
        line
    }

    pub fn into_line(self) -> String {
        self.line
    }

    fn typed(&self) -> &str {
        &self.line[self.word.clone()]
    }

    fn fix(&self) -> Option<&'static str> {
        match self.near.as_slice() {
            [name] => Some(name),
            _ => None,
        }
    }
}

pub fn escaped(line: &str) -> Option<&str> {
    let rest = line
        .strip_prefix('/')
        .filter(|rest| rest.starts_with('/'))?;
    let word = &rest[leading_command(rest)?];
    let known = command_names().any(|name| name == word);
    (known || Typo::command(rest).is_some()).then_some(rest)
}

fn command_names() -> impl Iterator<Item = &'static str> {
    Command::ALL.into_iter().map(Command::name).chain([UNMUTE])
}

fn nearest(typed: &str, names: impl Iterator<Item = &'static str>) -> Vec<&'static str> {
    let close: Vec<(usize, &'static str)> = names
        .filter_map(|name| closeness(bare(typed), bare(name)).map(|distance| (distance, name)))
        .collect();
    let least = close.iter().map(|(distance, _)| *distance).min();
    close
        .into_iter()
        .filter(|(distance, _)| Some(*distance) == least)
        .map(|(_, name)| name)
        .collect()
}

fn bare(name: &str) -> &str {
    name.strip_prefix('/').unwrap_or(name)
}

fn closeness(typed: &str, name: &str) -> Option<usize> {
    let shorter = typed.chars().count().min(name.chars().count());
    let limit = if shorter >= LONG_NAME { 2 } else { 1 };
    let distance = osa_distance(typed, name);
    ((1..=limit).contains(&distance) && same_start(typed, name)).then_some(distance)
}

fn same_start(typed: &str, name: &str) -> bool {
    let start = |text: &str| {
        let mut chars = text.chars();
        (chars.next(), chars.next())
    };
    let ((a, b), (c, d)) = (start(typed), start(name));
    a == c || (a, b) == (d, c)
}

#[cfg(test)]
mod tests {
    use super::{command_names, Typo};
    use crate::chat_help::topic_names;
    use crate::chat_local::CommandRecord;
    use crate::chat_runs::{runs, Runs};
    use crate::chat_status::{route_input, EmptySubmit, Route};
    use std::collections::BTreeSet;

    fn typo(line: &str) -> Typo {
        Typo::command(line).unwrap_or_else(|| panic!("{line:?} is not close to a command"))
    }

    #[test]
    fn a_close_command_name_is_refused_with_the_fix() {
        let typo = typo("/thred");
        assert_eq!(typo.draft(), "/thread");
        assert_eq!(
            typo.notice(),
            "Unknown command /thred. Did you mean /thread?\nEnter runs the corrected line. To send it as typed, start it with //."
        );
    }

    #[test]
    fn the_fix_keeps_the_arguments() {
        assert_eq!(typo("/thred ls").draft(), "/thread ls");
        assert_eq!(
            typo("/wokrers  costs /wokrers").draft(),
            "/workers  costs /wokrers"
        );
    }

    #[test]
    fn a_tie_lists_every_name_and_keeps_the_line() {
        let typo = typo("/inbo 2");
        assert_eq!(typo.draft(), "/inbo 2");
        assert_eq!(
            typo.notice(),
            "Unknown command /inbo. Did you mean /inbox or /info?\nTo send it as typed, start it with //."
        );
    }

    #[test]
    fn a_short_name_allows_one_edit() {
        for (line, near) in [
            ("/hlep", "/help"),
            ("/recal", "/recall"),
            ("/anwser", "/answer"),
            ("/awnser", "/answer"),
            ("/unmtue", "/unmute"),
        ] {
            assert_eq!(typo(line).draft(), near, "{line}");
        }
        for line in ["/recap", "/stats", "/viewer", "/reader"] {
            assert_eq!(Typo::command(line), None, "{line}");
        }
    }

    #[test]
    fn a_different_first_letter_is_not_close() {
        for line in ["/batch", "/review", "/fold", "/patch"] {
            assert_eq!(Typo::command(line), None, "{line}");
        }
    }

    #[test]
    fn swapped_first_letters_are_close() {
        for (line, near) in [
            ("/idff", "/diff"),
            ("/ohld", "/hold"),
            ("/htread", "/thread"),
        ] {
            assert_eq!(typo(line).draft(), near, "{line}");
        }
    }

    fn route(line: &str) -> Route {
        route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new())
    }

    fn assert_sent(line: &str) {
        assert_eq!(route(line), Route::Send(line.to_string()), "{line:?}");
    }

    #[test]
    fn a_double_slash_sends_the_line_with_one_slash() {
        for (line, sent) in [
            ("//thred ls", "/thred ls"),
            ("//thread ls", "/thread ls"),
            ("//unmute", "/unmute"),
            ("//help thred", "/help thred"),
        ] {
            assert_eq!(route(line), Route::Send(sent.to_string()), "{line}");
        }
    }

    #[test]
    fn a_comment_line_is_not_changed() {
        for line in ["// note", "//TODO", "//tmp/x", "///thred"] {
            assert_sent(line);
        }
    }

    #[test]
    fn a_path_is_sent() {
        assert_sent("/tmp/x");
        assert_sent("/thred/x");
    }

    #[test]
    fn a_lone_slash_is_sent() {
        assert_sent("/");
    }

    #[test]
    fn harness_commands_are_sent() {
        for line in [
            "/compact", "/review", "/recap", "/stats", "/context", "/batch",
        ] {
            assert_sent(line);
        }
    }

    #[test]
    fn an_unknown_name_with_no_close_match_is_sent() {
        assert_sent("/foo");
    }

    #[test]
    fn a_configured_skill_is_sent() {
        assert_sent("/shaping the plan");
    }

    #[test]
    fn only_the_first_word_is_checked() {
        assert_sent("look at this\n/thred");
        assert_sent("run /thred ls");
    }

    #[test]
    fn a_help_sentence_is_sent() {
        assert_sent("/help me fix the build");
    }

    #[test]
    fn every_real_command_still_routes_as_before() {
        for name in command_names() {
            assert!(!matches!(route(name), Route::Send(_)), "{name}");
        }
    }

    fn refused(line: &str) -> Typo {
        match route(line) {
            Route::Mistyped(typo) => typo,
            other => panic!("{line:?} was not refused: {other:?}"),
        }
    }

    #[test]
    fn a_close_help_topic_is_refused_with_the_fix() {
        for (line, draft) in [
            ("/help thred", "/help thread"),
            ("/help /thred", "/help /thread"),
            ("/help  key", "/help  keys"),
        ] {
            assert_eq!(refused(line).draft(), draft, "{line}");
        }
        assert_eq!(
            refused("/help thred").notice(),
            "No help topic thred. Did you mean thread?\nEnter runs the corrected line. To send it as typed, start it with //."
        );
    }

    #[test]
    fn an_unknown_help_word_lists_the_topics() {
        let typo = refused("/help zzz");
        assert_eq!(typo.draft(), "/help zzz");
        let topics = topic_names().collect::<Vec<_>>().join(", ");
        assert_eq!(
            typo.notice(),
            format!("No help topic zzz. Topics: {topics}\nTo send it as typed, start it with //.")
        );
    }

    #[test]
    fn a_multi_line_message_keeps_every_line() {
        assert_eq!(
            refused("/thred ls\nsecond\nthird").draft(),
            "/thread ls\nsecond\nthird"
        );
    }

    #[test]
    fn a_skill_close_to_a_command_is_sent() {
        let skills = ["threads".to_string()];
        assert_eq!(
            route("/threads now").allowing(&skills),
            Route::Send("/threads now".to_string())
        );
        for line in ["/thred now", "/help threads"] {
            assert_eq!(route(line).allowing(&skills), route(line), "{line}");
            assert!(matches!(route(line), Route::Mistyped(_)), "{line}");
        }
    }

    #[test]
    fn a_refused_line_runs_mid_turn_and_never_waits_in_the_queue() {
        let route = route("/thred ls");
        assert!(route.runs_mid_turn());
        assert_eq!(runs(&route), Runs::Client);
    }

    #[test]
    fn a_refused_line_leaves_no_chat_record() {
        let line = "/thred ls";
        assert_eq!(
            CommandRecord::for_route(&route(line), line).row("output"),
            None
        );
    }
}
