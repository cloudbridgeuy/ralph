use super::*;

fn merge_result(outcome: &str, expected: &str) {
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    let hold = "*) printf 'call\\n' >> \"$D/curator-ready\"; n=0; while [ ! -e \"$D/curator-release\" ] && [ \"$n\" -lt 200 ]; do sleep 0.05; n=$((n + 1)); done;";
    let stub = STUB.replace("*) cat >/dev/null;", &format!("{hold} cat >/dev/null;"));
    let stub = match outcome {
        "refusal" => stub.replace("ok #t1:0", "uncited digest"),
        "failure" => stub.replace("cat >/dev/null; printf", "cat >/dev/null; exit 1; printf"),
        _ => stub,
    };
    fs::write(fixture.root().join("bin/claude"), stub).expect("curator stub");
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.press(&pty, "/thread merge auth\r");
    fixture.shows(&pty, "into main? 1 curator call");
    pty.keys().write_all(b"y\r").expect("answer");
    fixture.wait_for("the curator to start", |f| {
        f.root().join("curator-ready").exists().then_some(())
    });
    let end = Instant::now() + Duration::from_secs(3);
    let during = loop {
        let screen = fixture.visible(&pty.output);
        let status = screen.lines().next().unwrap_or_default();
        if (status.contains("WORK") && (1..=9).any(|n| status.contains(&format!("{n}s"))))
            || Instant::now() >= end
        {
            break screen;
        }
        sleep(POLL);
    };
    fs::write(fixture.root().join("curator-release"), "").expect("release curator");
    let end = Instant::now() + Duration::from_secs(3);
    let after = loop {
        let screen = fixture.visible(&pty.output);
        if screen.contains(expected) || Instant::now() >= end {
            break screen;
        }
        sleep(POLL);
    };
    let calls = fixture.read("curator-ready").lines().count();
    let expected_calls = if outcome == "refusal" { 3 } else { 1 };
    let status = during.lines().next().unwrap_or_default();
    let after_status = after.lines().next().unwrap_or_default();
    assert!(
        during.contains("merging auth (t1)…")
            && status.contains("WORK")
            && (1..=9).any(|n| status.contains(&format!("{n}s")))
            && !after_status.contains("WORK")
            && !after.contains("merging auth (t1)…")
            && after.contains(expected)
            && calls == expected_calls,
        "{outcome} curator calls: {calls}, expected {expected_calls}\nduring:\n{during}\nafter:\n{after}"
    );
}

#[test]
fn merge_success_shows_progress_and_result() {
    merge_result("success", "merged auth (t1) into main");
}

#[test]
fn merge_refusal_shows_progress_and_result() {
    merge_result("refusal", "thread auth was not merged:");
}

#[test]
fn merge_failure_shows_progress_and_result() {
    merge_result("failure", "thread auth was not merged:");
}
