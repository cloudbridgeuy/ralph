use super::*;

const FIRST: &str = "FIRSTPARA-ZK9Q is done.";
const SECOND: &str = "SECONDPARA-ZK9Q is done.";
const OTHER: &str = "OTHERPARA-ZK9Q is done.";
const RESTARTED: &str = "the model started this reply again; the text above is not part of it";

const PARTIAL_STUB: &str = r#"#!/bin/sh
D="$(dirname "$0")/.."
case " $* " in *" --version "*) printf '%s\n' "2.1.0 (Claude Code)"; exit 0;; esac
case " $* " in
  *"--input-format stream-json"*) ;;
  *) cat >/dev/null; printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"ok #t1:0"}]}}' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}'; exit 0;;
esac
case " $* " in
  *" --include-partial-messages "*) event() { printf '{"type":"stream_event","event":%s}\n' "$1"; };;
  *) event() { :; };;
esac
start() { event '{"type":"message_start","message":{"id":"'"$1"'"}}'; }
delta() { event '{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"'"$1"'"}}'; }
stop() { event '{"type":"content_block_stop","index":0}'; event '{"type":"message_stop"}'; }
while IFS= read -r line; do
  case "$line" in *'"type":"user"'*) ;; *) continue;; esac
  id=m1; first='FIRSTPARA-ZK9Q is done.'
  start m1
  delta 'FIRSTPARA-ZK9Q is'; delta ' done.\n\nSECONDPARA'
  while [ ! -e "$D/release" ]; do sleep 0.05; done
  case "$line" in *SAMEAGAIN*) stop; id=m2;; *OTHERAGAIN*) stop; id=m2; first='OTHERPARA-ZK9Q is done.';; esac
  if [ "$id" = m2 ]; then start m2; delta "$first"'\n\nSECONDPARA'; fi
  delta '-ZK9Q is done.'
  printf '%s\n' '{"type":"assistant","message":{"id":"'"$id"'","content":[{"type":"text","text":"'"$first"'\n\nSECONDPARA-ZK9Q is done."}]}}'
  stop
  printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0}'
done
"#;

fn fixture() -> Fixture {
    let fixture = Fixture::start();
    let stub = fixture.root().join("bin/claude");
    fs::write(&stub, PARTIAL_STUB).expect("stub");
    fixture
}

fn local(fixture: &Fixture) -> (Reaped, Pty) {
    let store = fixture.root().join("local-store");
    fs::create_dir(&store).expect("store");
    let pty = Pty::open();
    let mut chat = command(
        fixture.root(),
        &["chat", "--store", &store.to_string_lossy()],
    );
    pty.attach(&mut chat);
    let chat = Reaped(chat.spawn().expect("spawn chat"));
    fixture.wait_for("local prompt", |_| pty.prompts().then_some(()));
    (chat, pty)
}

fn replies(fixture: &Fixture, store: &str) -> Vec<String> {
    fixture
        .read(&format!("{store}/log.jsonl"))
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|row| row["role"] == "assistant")
        .filter_map(|row| row["text"].as_str().map(str::to_string))
        .collect()
}

fn shows_block_by_block(fixture: &Fixture, pty: &Pty, store: &str) {
    fixture.enter(pty, "hello", FIRST);
    assert!(!fixture.screen(&pty.output).contains("SECONDPARA"));
    assert!(replies(fixture, store).is_empty());
    let screen = finish(fixture, pty, store);
    assert_eq!(screen.matches(FIRST).count(), 1, "{screen}");
    assert_eq!(screen.matches(SECOND).count(), 1, "{screen}");
    assert_eq!(replies(fixture, store), [format!("{FIRST}\n\n{SECOND}")]);
}

fn finish(fixture: &Fixture, pty: &Pty, store: &str) -> String {
    fs::write(fixture.root().join("release"), "").expect("release");
    fixture.wait_for("the stored reply", |f| {
        (!replies(f, store).is_empty() && pty.prompts()).then_some(())
    });
    fixture.screen(&pty.output)
}

#[test]
fn the_first_paragraph_is_on_screen_while_the_reply_is_still_written() {
    let fixture = fixture();
    let (_chat, pty) = local(&fixture);
    shows_block_by_block(&fixture, &pty, "local-store");
}

#[test]
fn a_connected_client_sees_the_same_blocks_once() {
    let fixture = fixture();
    let (_client, pty) = fixture.attach();
    shows_block_by_block(&fixture, &pty, "store");
}

#[test]
fn a_connected_client_sees_a_restarted_reply_once_or_after_a_warning() {
    for (message, reply, warnings) in [("SAMEAGAIN", FIRST, 0), ("OTHERAGAIN", OTHER, 1)] {
        let fixture = fixture();
        let (_client, pty) = fixture.attach();
        fixture.enter(&pty, message, FIRST);
        let screen = finish(&fixture, &pty, "store");
        assert_eq!(screen.matches(RESTARTED).count(), warnings, "{screen}");
        for text in [FIRST, reply, SECOND] {
            assert_eq!(screen.matches(text).count(), 1, "{screen}");
        }
        assert_eq!(replies(&fixture, "store"), [format!("{reply}\n\n{SECOND}")]);
    }
}
