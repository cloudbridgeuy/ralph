#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub space: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tab {
    Nothing,
    Insert { line: String, at: usize },
    List(Vec<String>),
}

pub fn tab(line: &str, choices: &[Choice]) -> Tab {
    let Some(first) = choices.first() else {
        return Tab::Nothing;
    };
    let Some(typed) = line.get(first.start..first.end) else {
        return Tab::Nothing;
    };
    if let [only] = choices {
        let space = if only.space { " " } else { "" };
        return insert(line, first, &format!("{}{space}", only.text));
    }
    let shared = shared_start(choices);
    if shared.len() > typed.len() {
        return insert(line, first, shared);
    }
    Tab::List(choices.iter().map(|choice| choice.text.clone()).collect())
}

fn insert(line: &str, span: &Choice, text: &str) -> Tab {
    Tab::Insert {
        line: format!("{}{text}{}", &line[..span.start], &line[span.end..]),
        at: span.start + text.len(),
    }
}

fn shared_start(choices: &[Choice]) -> &str {
    let first = choices[0].text.as_str();
    let end = first
        .char_indices()
        .map(|(at, ch)| at + ch.len_utf8())
        .take_while(|&end| {
            choices
                .iter()
                .all(|choice| choice.text.get(..end) == Some(&first[..end]))
        })
        .last()
        .unwrap_or(0);
    &first[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(start: usize, end: usize, text: &str) -> Choice {
        Choice {
            start,
            end,
            text: text.into(),
            space: true,
        }
    }

    #[test]
    fn one_choice_replaces_the_word_and_adds_a_space() {
        assert_eq!(
            tab("/th", &[choice(0, 3, "/thread")]),
            Tab::Insert {
                line: "/thread ".into(),
                at: 8
            }
        );
    }

    #[test]
    fn one_choice_keeps_the_text_after_the_word() {
        assert_eq!(
            tab("/thread sw x", &[choice(8, 10, "switch")]),
            Tab::Insert {
                line: "/thread switch  x".into(),
                at: 15
            }
        );
    }

    #[test]
    fn several_choices_grow_the_word_to_their_shared_start() {
        let choices = [choice(15, 16, "scratch"), choice(15, 16, "scrap")];
        assert_eq!(
            tab("/thread switch s", &choices),
            Tab::Insert {
                line: "/thread switch scra".into(),
                at: 19
            }
        );
    }

    #[test]
    fn several_choices_with_nothing_more_in_common_are_listed() {
        let choices = [choice(15, 15, "main"), choice(15, 15, "scratch")];
        assert_eq!(
            tab("/thread switch ", &choices),
            Tab::List(vec!["main".into(), "scratch".into()])
        );
    }

    #[test]
    fn no_choice_changes_nothing() {
        assert_eq!(tab("hello", &[]), Tab::Nothing);
    }
}
