use super::*;

fn within(limit: Duration, check: impl Fn() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if check() {
            return true;
        }
        sleep(POLL);
    }
    check()
}

#[test]
fn a_prompt_pane_draws_while_its_thread_is_mid_turn() {
    let fixture = Fixture::start();
    std::thread::scope(|scope| {
        let turn = json!({"type": "send", "target": "attached", "text": "HOLDTURN"});
        let turn = scope.spawn(|| fixture.frame(turn));
        fixture.turn_starts("HOLDTURN");
        let (_child, pty) = fixture.spawn_prompt_pane(&["--pair", "busy-zq"]);
        let drawn = within(Duration::from_secs(8), || {
            fixture
                .screen(&pty.output)
                .contains("watching main: HOLDTURN")
        });
        let screen = fixture.screen(&pty.output);
        fs::write(fixture.root().join("release"), "").expect("release");
        turn.join().expect("turn");
        assert!(drawn, "{screen}");
    });
}

#[test]
fn tab_in_a_prompt_pane_completes_a_slash_command() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&["--pair", "tab-zq"]);
    fixture.press(&pty, "/thread sw\t");
    let completed = within(Duration::from_secs(5), || {
        fixture.screen(&pty.output).contains("/thread switch")
    });
    assert!(completed, "{}", fixture.screen(&pty.output));
}

fn inbox_drop_completion_fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("temp dir");
    Fixture::prepare(dir.path(), "");
    let inbox = Inbox::new(dir.path().join("store").join(INBOX_DIR));
    for n in 0..5 {
        let report: Report = serde_json::from_value(json!({
            "worker": format!("worker-{n}"), "at": "2026-01-01T00:00:00Z",
            "status": "done", "text": "REPORT"
        }))
        .expect("report");
        inbox.post(&report, 1).expect("post report");
        inbox.ledger().expect("ingest report");
        if n == 1 {
            inbox
                .drain(
                    ralph_core::inbox::Selection::All,
                    ralph_core::inbox_history::Fate::Dropped,
                )
                .expect("retire first two reports");
        }
    }
    let ids: Vec<String> = inbox
        .ledger()
        .expect("current ledger")
        .entries()
        .iter()
        .map(|entry| entry.id.to_string())
        .collect();
    assert_eq!(ids, ["3", "4", "5"]);
    Fixture::start_prepared(dir, &[])
}

fn inbox_drop_completion_menu(fixture: &Fixture, pty: &Pty) {
    fixture.press(pty, "/inbox drop ");
    fixture.shows(pty, "/inbox drop");
    fixture.press(pty, "\t");
    let menu = || {
        let screen = fixture.visible(&pty.output);
        let words: Vec<String> = screen
            .lines()
            .skip_while(|line| !line.contains("/inbox drop"))
            .skip(1)
            .flat_map(str::split_whitespace)
            .map(|word| word.trim_start_matches('>').to_string())
            .collect();
        (screen, words)
    };
    let offered = within(Duration::from_secs(5), || {
        let (_, words) = menu();
        words.iter().any(|word| word == "--all")
            && (1..=3).all(|position| words.contains(&position.to_string()))
    });
    let (screen, words) = menu();
    assert!(
        offered,
        "completion menu did not offer --all and positions 1 through 3: {screen}"
    );
    for invalid in 4..=5 {
        assert!(
            !words.contains(&invalid.to_string()),
            "completion included a report id instead of a position: {invalid}: {screen}"
        );
    }
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn inbox_drop_completion_over_connect_offers_live_positions_and_all() {
    let fixture = inbox_drop_completion_fixture();
    let (_child, pty) = fixture.attach_as("xterm-256color");
    inbox_drop_completion_menu(&fixture, &pty);
}

#[test]
fn inbox_drop_completion_in_prompt_pane_offers_live_positions_and_all() {
    let fixture = inbox_drop_completion_fixture();
    let (_child, pty) = fixture.prompt_pane(&["--pair", "inbox-drop-completion"]);
    inbox_drop_completion_menu(&fixture, &pty);
}
