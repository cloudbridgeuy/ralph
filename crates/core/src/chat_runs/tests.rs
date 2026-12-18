use super::*;
use crate::chat_hold::HoldFilter;
use crate::chat_status::{route_input, EmptySubmit};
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
        "/thread ls --merged",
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
    let turn = [
        "hello",
        "/inbox",
        "/inbox next",
        "/inbox 2",
        "/send-it ship it",
        "/send-it edit",
        "/send-it go",
    ];
    let client = [
        "",
        "/stage bogus",
        "/thread bogus",
        "/thread drop",
        "/thread switch",
        "/thread close bogus words",
        "/answer w1",
        "!!ls",
        "/diff",
        "/diff main",
        "/view x.md",
        "/rerender",
        "/help",
    ];
    let refused = ["/nudge", "/nudge w1"];
    assert_eq!(misplaced(&command, Runs::Command), []);
    assert_eq!(misplaced(&own_frame, Runs::OwnFrame), []);
    assert_eq!(misplaced(&turn, Runs::Turn), []);
    assert_eq!(misplaced(&client, Runs::Client), []);
    assert_eq!(misplaced(&refused, Runs::Refused), []);
    assert_eq!(
        runs(&Route::Hold(HoldFilter::Source("w1".into()))),
        Runs::Turn
    );
}

#[test]
fn reading_results_land_in_the_output_pane_and_choices_stay_in_the_prompt_pane() {
    let output = [
        "/inbox list",
        "/inbox peek 1",
        "/watch",
        "/schedule",
        "/workers",
        "/workers w1",
        "/workers costs",
        "/config",
        "/thread ls",
        "/stage",
        "/stage raw",
        "/send-it status",
        "/send-it templates",
        "/diff",
        "/view x.md",
        "/rerender",
        "/help",
        "/help send-it",
    ];
    let prompt = [
        "hello",
        "/inbox drop 1",
        "/watch stop w1",
        "/schedule cancel w1",
        "/stage add owed x",
        "/thread open side",
        "/thread drop side",
        "/thread switch side",
        "/send-it go",
        "/send-it off",
        "/answer w1 yes",
        "!!ls",
        "/mute",
    ];
    let landing = |lines: &[&'static str], place: Lands| {
        lines
            .iter()
            .filter(|line| lands(&typed(line)) != place)
            .copied()
            .collect::<Vec<_>>()
    };
    assert_eq!(landing(&output, Lands::Output), Vec::<&str>::new());
    assert_eq!(landing(&prompt, Lands::Prompt), Vec::<&str>::new());
}
