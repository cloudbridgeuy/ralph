use ralph_core::tour::{check, BriefNotice, CheckedBundle, Evidence, SourceFile};
use serde_json::{json, Value};

fn sample_evidence() -> Evidence {
    Evidence {
        before: "3831ba5b".into(),
        after: "8418b831".into(),
        files: vec![
            SourceFile {
                path: "crates/ralph/src/chat/pane/run.rs".into(),
                before: Some(
                    concat!(
                        "                    self.pane.hint = None;\n",
                        "separator one\n",
                        "            if self.pane.hint.is_some() {\n"
                    )
                    .into(),
                ),
                after: Some(
                    concat!(
                        "                    Event::AskedInReader(kind)\n",
                        "separator one\n",
                        "            if self.pane.question_was_relayed() {\n"
                    )
                    .into(),
                ),
            },
            SourceFile {
                path: "crates/core/src/chat_pane/machine.rs".into(),
                before: Some(
                    concat!(
                        "        Event::Asked(kind) => {\n",
                        "separator two\n",
                        "separator three\n"
                    )
                    .into(),
                ),
                after: Some(
                    concat!(
                        "        Event::Asked(kind) | Event::AskedInReader(kind) => {\n",
                        "separator two\n",
                        "                    pane.kept.open(None);\n",
                        "                    QuestionLocation::Reader\n",
                        "separator three\n",
                        "                pane.question_location = None;\n"
                    )
                    .into(),
                ),
            },
            SourceFile {
                path: "crates/ralph/tests/serve_connect/prompt_pane.rs".into(),
                before: Some("separator four\n".into()),
                after: Some(
                    concat!(
                        "separator four\n",
                        "        f.read(\"received.log\").contains(\"deny\").then_some(())\n"
                    )
                    .into(),
                ),
            },
        ],
        log_ids: vec![1, 2],
        brief: BriefNotice::Used,
    }
}

fn sample_story() -> Value {
    let run = "crates/ralph/src/chat/pane/run.rs";
    let machine = "crates/core/src/chat_pane/machine.rs";
    json!({
        "setup": {"title":"Escape made a decision disappear", "passage":"You're working without an output pane. A permission question opens over your draft. You press Escape to check what you wrote. The reader closes and the prompt looks idle, although the worker is still waiting. The shell erased the hint as soon as it opened the reader. Why erase it in the first place?", "path":run, "hunk":1, "before":{"first":1,"lines":["                    self.pane.hint = None;\n"]}, "after":{"first":1,"lines":["                    Event::AskedInReader(kind)\n"]}},
        "middle": [
            {"title":"One hint had two jobs", "passage":"Press `?` to read the question again. The shell used the hint to decide whether to forward that key to the output pane. Simply keeping the hint would send a local request out through the answer channel. We need to remember where the question appeared. Who knows that when it arrives?", "path":run, "hunk":2, "before":{"first":3,"lines":["            if self.pane.hint.is_some() {\n"]}, "after":{"first":3,"lines":["            if self.pane.question_was_relayed() {\n"]}},
            {"title":"Tell the pane where to look", "passage":"The shell already knows whether another pane showed the question. It can pass that fact along when it asks the prompt to display it. Both events now reach the same place that sets the pending hint. Only one needs a reader.", "path":machine, "hunk":1, "before":{"first":1,"lines":["        Event::Asked(kind) => {\n"]}, "after":{"first":1,"lines":["        Event::Asked(kind) | Event::AskedInReader(kind) => {\n"]}},
            {"title":"Keep the question within reach", "passage":"For you, the pane opens the reader and remembers that the question lives here. Escape can hide the details while the footer still tells you how to answer. Now `?` can reopen those details locally. When should that reminder go away?", "path":machine, "hunk":2, "before":null, "after":{"first":3,"lines":["                    pane.kept.open(None);\n", "                    QuestionLocation::Reader\n"]}},
            {"title":"The answer ends the wait", "passage":"When an answer arrives, the pane clears the location alongside the hint and closes the reader. The next question starts fresh. There's still a practical test. Can you dismiss the reader, see your choices and actually refuse?", "path":machine, "hunk":3, "before":null, "after":{"first":6,"lines":["                pane.question_location = None;\n"]}}
        ],
        "conclusion": {"card":{"title":"Follow the refusal to the worker", "passage":"Yes. The terminal test failed before the fix and passed afterward. It checks the footer after Escape, types `n` and sees the denial arrive. A separate test shows that `?` sends nothing locally.", "path":"crates/ralph/tests/serve_connect/prompt_pane.rs", "hunk":1, "before":null, "after":{"first":2,"lines":["        f.read(\"received.log\").contains(\"deny\").then_some(())\n"]}}, "now":"The denial reaches the worker.", "tests":[1,2], "gap":"These checks don't establish what happens if the output pane disconnects mid-question.", "risk":"That's the risk I'd check next, because the saved location could go stale."}
    })
}

#[test]
fn checked_sample_round_trips() {
    let story = sample_story();
    let checked = check(&story.to_string(), &sample_evidence()).expect("sample checks");
    let encoded = checked.encode();
    let decoded = CheckedBundle::decode(&encoded).expect("sample decodes");
    let first: Value = serde_json::from_str(&encoded).expect("encoded JSON");
    let second: Value = serde_json::from_str(&decoded.encode()).expect("reencoded JSON");
    assert_eq!(first["story"], story);
    assert_eq!(first, second);
}
