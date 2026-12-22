use crate::chat::editor::edited_draft;
use ralph_core::chat_pane::{Event, ToastLine};

pub(super) fn run(argv: &[String], prefill: &str) -> Vec<Event> {
    match edited_draft(argv, prefill) {
        Ok(draft) => vec![Event::EditorClosed(draft)],
        Err(error) => failure(format!("editor failed: {error}")),
    }
}

pub(super) fn failure(text: String) -> Vec<Event> {
    std::iter::once(Event::EditorClosed(None))
        .chain(ToastLine::first_line(&text).map(Event::Passing))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_draft::{editor_prefill, Draft};
    use ralph_core::chat_pane::{step, Effect, Event, Pane, Size};
    use std::time::Instant;

    fn stub(line: &str) -> Vec<String> {
        ["sh", "-c", &format!("echo '{line}' >> \"$1\""), "sh"]
            .map(String::from)
            .to_vec()
    }

    #[test]
    fn ctrl_g_runs_the_editor_and_sets_the_edited_draft() {
        let now = Instant::now();
        let pane = Pane::new(Size {
            columns: 80,
            rows: 24,
        });
        let (pane, effects) = step(pane, Event::OpenEditor, now);
        assert_eq!(effects, [Effect::Suspend]);
        let events = run(&stub("added"), &editor_prefill("reply", "mine\n"));
        let effects: Vec<Effect> = events
            .into_iter()
            .fold((pane, Vec::new()), |(pane, mut all), event| {
                let (pane, effects) = step(pane, event, now);
                all.extend(effects);
                (pane, all)
            })
            .1;
        assert_eq!(
            effects,
            [
                Effect::SetDraft(Draft::parse("mine\nadded").unwrap()),
                Effect::Draw
            ]
        );
    }

    #[test]
    fn a_failing_editor_keeps_the_draft_and_says_why() {
        let events = run(&["false".to_string()], "x");
        assert_eq!(events[0], Event::EditorClosed(None));
        assert!(matches!(&events[1], Event::Passing(text) if text.as_str().contains("editor")));
    }
}
