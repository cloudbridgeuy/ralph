use super::*;

const SENTINEL: &str = "PRIVATE-THOUGHT-J7Q";
const TRIGGER: &str = "THINKTURN";

fn local(fixture: &Fixture) -> Result<(Reaped, Pty), Box<dyn std::error::Error>> {
    let store = fixture.root().join("local-store");
    fs::create_dir(&store)?;
    let pty = Pty::open();
    let mut child = command(
        fixture.root(),
        &["chat", "--store", &store.to_string_lossy()],
    );
    child.env("NO_COLOR", "1").env("TERM", "xterm-256color");
    pty.attach(&mut child);
    let child = Reaped(child.spawn()?);
    fixture.wait_for("local prompt", |_| pty.prompts().then_some(()));
    Ok((child, pty))
}

fn rail(screen: &str) -> Vec<&str> {
    screen
        .lines()
        .filter_map(|line| {
            let start = line
                .find("┄ thinking")
                .or_else(|| line.find("  │ PRIVATE-THOUGHT-J7Q"))?;
            Some(line[start..].trim_end_matches('\r'))
        })
        .collect()
}

#[test]
fn thinking_stub_matches_local_and_connected_without_leaks(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::start();
    let (_local, local_pty) = local(&fixture)?;
    fixture.enter(&local_pty, TRIGGER, REPLY);
    let local_screen = fixture.screen(&local_pty.output);
    let (connected, remote_pty) = fixture.attach_with(
        Pty::open(),
        &[],
        &[("NO_COLOR", "1"), ("TERM", "xterm-256color")],
    );
    fixture.enter(&remote_pty, TRIGGER, REPLY);
    let remote_screen = fixture.screen(&remote_pty.output);
    assert_eq!(
        rail(&local_screen),
        ["┄ thinking", "  │ PRIVATE-THOUGHT-J7Q"]
    );
    assert_eq!(rail(&remote_screen), rail(&local_screen));
    for pty in [&local_pty, &remote_pty] {
        let bytes = pty.output.lock().map_err(|_| "poisoned output")?;
        let raw = String::from_utf8_lossy(&bytes);
        assert!(
            raw.replace("\r\n", "\n")
                .contains("┄ thinking\n  │ PRIVATE-THOUGHT-J7Q"),
            "{raw}"
        );
        for prefix in ["\x1b[2;3m", "\x1b[3;2m", "\x1b[2m\x1b[3m", "\x1b[3m\x1b[2m"] {
            assert!(!raw.contains(&format!("{prefix}┄ thinking")), "{raw}");
        }
    }
    for store in ["store", "local-store"] {
        fixture.wait_for("stored reply", |f| {
            f.read(&format!("{store}/log.jsonl"))
                .contains(REPLY)
                .then_some(())
        });
        for file in ["log.jsonl", "tree.jsonl"] {
            assert!(!fixture.read(&format!("{store}/{file}")).contains(SENTINEL));
        }
    }
    for pty in [&local_pty, &remote_pty] {
        let from = pty.output.lock().map_err(|_| "poisoned output")?.len();
        fixture.enter(pty, "/rerender", REPLY);
        assert!(!fixture.screen_from(&pty.output, from).contains(SENTINEL));
        fixture.enter(pty, "follow-up", REPLY);
    }
    assert!(!fixture.read("turns.log").contains(SENTINEL));
    drop(connected);
    Ok(())
}

#[test]
fn thinking_off_keeps_reply_without_live_thought() {
    let fixture = Fixture::start_with("[chat]\nthinking = \"off\"\n");
    let (_child, pty) = fixture.attach_with(
        Pty::open(),
        &[],
        &[("NO_COLOR", "1"), ("TERM", "xterm-256color")],
    );
    fixture.enter(&pty, TRIGGER, REPLY);
    let screen = fixture.screen(&pty.output);
    assert!(!screen.contains(SENTINEL));
    assert!(!screen.contains("┄ thinking"));
}

#[test]
fn thinking_stdout_pipe_keeps_reply_without_thought() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::start();
    let pty = Pty::open();
    let path = fixture.root().join("piped.out");
    let mut child = command(
        fixture.root(),
        &["chat", "--connect", &fixture.socket.to_string_lossy()],
    );
    child.env("NO_COLOR", "1").env("TERM", "xterm-256color");
    pty.attach(&mut child);
    child.stdout(File::create(&path)?);
    let _child = Reaped(child.spawn()?);
    fixture.wait_for("pipe client prompt", |_| pty.prompts().then_some(()));
    pty.keys().write_all(format!("{TRIGGER}\r").as_bytes())?;
    fixture.wait_for("pipe reply", |f| {
        f.read("piped.out").contains(REPLY).then_some(())
    });
    let output = fixture.read("piped.out");
    assert!(!output.contains(SENTINEL));
    assert!(!output.contains("┄ thinking"));
    assert!(!fixture.screen(&pty.output).contains(SENTINEL));
    Ok(())
}
