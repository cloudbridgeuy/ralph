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
