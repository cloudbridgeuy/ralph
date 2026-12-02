use super::*;
use crate::chat_thread::ThreadLabel;
use crate::chat_thread::{AutoMode, Merged, Parked};
use crate::chat_thread_auto::RefusalReason;

fn name(text: &str) -> ThreadId {
    ThreadId::parse(text).unwrap()
}

fn label(text: &str) -> ThreadLabel {
    ThreadLabel::parse(text).unwrap()
}

fn meta(auto: Option<AutoMode>) -> ThreadMeta {
    ThreadMeta {
        name: None,
        base: 1,
        created: "t".to_string(),
        merged: None,
        parked: None,
        auto,
        model: None,
        closed: false,
        refused: None,
    }
}

fn refusal(message: &str) -> Refusal {
    Refusal {
        reason: RefusalReason::new(message),
    }
}

fn states(threads: &[(ThreadId, ThreadMeta)]) -> Vec<(String, MergeState)> {
    merge_threads(threads)
        .into_iter()
        .map(|thread| (thread.name.as_str().to_string(), thread.state))
        .collect()
}

#[test]
fn closed_threads_come_before_open_ones() {
    let closed = ThreadMeta {
        closed: true,
        ..meta(Some(AutoMode::Merge))
    };
    let refused = ThreadMeta {
        refused: Some(refusal("curator said no")),
        ..meta(Some(AutoMode::Merge))
    };
    let open = meta(Some(AutoMode::Merge));
    let threads = [
        (name("a-open"), open.clone()),
        (name("b-refused"), refused),
        (name("c-closed"), closed.clone()),
        (name("d-closed"), closed),
        (name("e-open"), open),
    ];
    let order: Vec<String> = states(&threads).into_iter().map(|(name, _)| name).collect();
    assert_eq!(
        order,
        ["c-closed", "d-closed", "b-refused", "a-open", "e-open"]
    );
}

#[test]
fn only_unsettled_auto_merge_threads_show_on_the_stage() {
    let merge = meta(Some(AutoMode::Merge));
    let merged = ThreadMeta {
        merged: Some(Merged {
            at: "t".to_string(),
            digest: "d".to_string(),
            landed: None,
        }),
        ..merge.clone()
    };
    let parked = ThreadMeta {
        parked: Some(Parked {
            at: "t".to_string(),
        }),
        ..merge.clone()
    };
    let both = ThreadMeta {
        closed: true,
        refused: Some(refusal("no")),
        ..merge.clone()
    };
    let threads = [
        (name("plain"), meta(None)),
        (name("merged"), merged),
        (name("parked"), parked),
        (name("both"), both),
        (name("live"), merge),
    ];
    assert_eq!(
        states(&threads),
        [
            ("both".to_string(), MergeState::Closed),
            ("live".to_string(), MergeState::Open)
        ]
    );
}

#[test]
fn an_auto_drop_thread_is_never_on_the_stage() {
    let closed_drop = ThreadMeta {
        closed: true,
        ..meta(Some(AutoMode::Drop))
    };
    assert!(merge_threads(&[(name("gone"), closed_drop)]).is_empty());
}

#[test]
fn the_turn_text_gives_the_first_line_of_a_refusal() {
    let threads = [
        MergeThread {
            name: label("foo"),
            state: MergeState::Refused(refusal("curator refused\nsecond line")),
        },
        MergeThread {
            name: label("ctrl-q"),
            state: MergeState::Open,
        },
    ];
    assert_eq!(
        turn_line(&threads).as_deref(),
        Some("threads: foo auto-merge refused, kept (curator refused); ctrl-q auto-merge open")
    );
}

fn labelled(id: &str, text: Option<&str>) -> (ThreadId, ThreadMeta) {
    (
        name(id),
        ThreadMeta {
            name: text.map(label),
            ..meta(Some(AutoMode::Merge))
        },
    )
}

#[test]
fn the_row_and_the_turn_line_show_the_label_not_the_id() {
    let merges = merge_threads(&[labelled("t7", Some("login-rework"))]);
    assert_eq!(merges[0].name.as_str(), "login-rework");
    assert_eq!(
        turn_line(&merges).as_deref(),
        Some("threads: login-rework auto-merge open")
    );
}

#[test]
fn a_thread_without_a_name_shows_its_id() {
    let merges = merge_threads(&[labelled("t7", None)]);
    assert_eq!(
        turn_line(&merges).as_deref(),
        Some("threads: t7 auto-merge open")
    );
}
