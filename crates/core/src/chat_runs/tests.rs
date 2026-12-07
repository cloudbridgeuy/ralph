use super::*;
use crate::chat_hold::HoldFilter;
use crate::chat_status::{route_input, EmptySubmit};
use crate::inbox::Selection;
use std::collections::BTreeSet;

fn typed(line: &str) -> Route {
    route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new())
}

fn misplaced<'a>(lines: &[&'a str], place: Runs) -> Vec<(&'a str, Runs)> {
    lines
        .iter()
        .map(|line| (*line, runs(&typed(line))))
        .filter(|(_, found)| *found != place)
        .collect()
}

#[test]
fn every_route_says_where_it_runs() {
    let command = [
        "/inbox list",
        "/inbox peek 1",
        "/inbox drop 1",
        "/inbox bogus words",
        "/watch",
        "/watch bogus",
        "/watch start gh run watch",
        "/watch stop w1",
        "/schedule",
        "/schedule bogus",
        "/schedule cancel t1",
        "/stage add owed x",
        "/stage done s1",
        "/stage edit s1 y",
        "/thread ls",
        "/read #1",
        "/read",
        "/zoom #1",
        "/recall x",
        "/search x",
        "/rules",
        "/rules bogus",
        "/workers",
        "/workers w1",
        "/workers costs",
        "@w1 hi",
        "/config",
    ];
    let own_frame = [
        "/stage",
        "/stage raw",
        "/thread switch fix",
        "/thread main",
        "/thread open fix",
        "/thread pull fix",
        "/thread park fix",
        "/thread revive fix",
        "/thread drop fix",
        "/thread merge fix",
        "/thread merge fix --view",
        "/thread close",
        "/answer w1 r1 once",
        "/send-it status",
        "/send-it off",
        "/send-it templates",
        "/send-it save n",
    ];
    let turn = ["hello", "/send-it ship it", "/send-it edit", "/send-it go"];
    let client = [
        "",
        "/stage bogus",
        "/thread bogus",
        "/thread drop",
        "/thread switch",
        "/thread close bogus words",
        "/answer w1",
    ];
    let refused = [
        "!!ls",
        "/inbox",
        "/inbox next",
        "/diff",
        "/diff main",
        "/hold",
        "/nudge",
        "/nudge w1",
        "/view x.md",
        "/rerender",
        "/help",
    ];
    assert_eq!(misplaced(&command, Runs::Command), []);
    assert_eq!(misplaced(&own_frame, Runs::OwnFrame), []);
    assert_eq!(misplaced(&turn, Runs::Turn), []);
    assert_eq!(misplaced(&client, Runs::Client), []);
    assert_eq!(misplaced(&refused, Runs::Refused), []);
    assert_eq!(
        runs(&Route::Hold(HoldFilter::Source("w1".into()))),
        Runs::Refused
    );
    assert_eq!(runs(&Route::ReadInbox(Selection::All)), Runs::Refused);
}
