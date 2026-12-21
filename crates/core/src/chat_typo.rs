use crate::chat_command::leading_command;
use crate::chat_help::Command;
use crate::chat_mute::UNMUTE;
use std::ops::Range;
use strsim::osa_distance;

const LONG_NAME: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typo {
    line: String,
    word: Range<usize>,
    near: Vec<&'static str>,
}

impl Typo {
    pub fn command(line: &str) -> Option<Self> {
        let word = leading_command(line)?;
        let near = nearest(&line[word.clone()], command_names());
        (!near.is_empty()).then(|| Self {
            line: line.to_string(),
            word,
            near,
        })
    }

    pub fn notice(&self) -> String {
        let word = &self.line[self.word.clone()];
        let near = self.near.join(" or ");
        let enter = self.fix().map_or("", |_| "Enter runs the corrected line. ");
        format!(
            "Unknown command {word}. Did you mean {near}?\n{enter}To send it as typed, start it with //."
        )
    }

    pub fn draft(&self) -> String {
        let mut line = self.line.clone();
        if let Some(name) = self.fix() {
            line.replace_range(self.word.clone(), name);
        }
        line
    }

    fn fix(&self) -> Option<&'static str> {
        match self.near.as_slice() {
            [name] => Some(name),
            _ => None,
        }
    }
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
    use super::Typo;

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
}
