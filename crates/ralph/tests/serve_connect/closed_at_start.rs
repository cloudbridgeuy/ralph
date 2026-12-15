use super::*;

const QUESTION: &str = "merge ralph-server (t7) into main? 1 curator call, up to 3 [y/n]";
pub(super) const RESUMED: &str = "codex session w1 resumed";

const CODEX: &str = r#"#!/bin/sh
D="$(dirname "$0")/.."
reply() { printf '{"id":%s,"result":%s}\n' "$id" "$1"; }
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) reply '{"userAgent":"ralph/0.164.0 (stub)"}';;
    *'"method":"account/read"'*) reply '{"account":{},"requiresOpenaiAuth":false}';;
    *'"method":"model/list"'*) reply '{"data":[]}';;
    *'"method":"thread/resume"'*)
      while [ ! -e "$D/release" ]; do sleep 0.05; done
      printf '%s\n' '{"method":"mcpServer/startupStatus/updated","params":{"name":"ralph-worker","status":"ready"}}'
      reply '{"thread":{"id":"s1"}}';;
  esac
done
"#;

pub(super) struct LocalChat {
    _child: Reaped,
    pub(super) pty: Pty,
    pub(super) root: PathBuf,
    _dir: tempfile::TempDir,
}

impl LocalChat {
    fn start() -> Self {
        Self::start_with(
            json!({
                "name": "ralph-server", "base": 0, "created": "2026-01-01T00:00:00Z",
                "auto": "merge", "closed": true
            }),
            |_| (),
        )
    }

    pub(super) fn start_with(meta: Value, prepare: impl FnOnce(&Path)) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().canonicalize().expect("real path");
        let store = root.join("store");
        for sub in [
            "bin",
            "home",
            "config",
            "repo",
            "store/inbox",
            "store/codex-session",
            "store/threads/t7",
        ] {
            fs::create_dir_all(root.join(sub)).expect("fixture dir");
        }
        fs::write(
            root.join("config/config.toml"),
            "[workers]\nshell = \"none\"\n",
        )
        .expect("config");
        for (name, text) in [("claude", STUB), ("codex", CODEX)] {
            let stub = root.join("bin").join(name);
            fs::write(&stub, text).expect("stub");
            fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).expect("stub mode");
        }
        let session = json!({
            "session_id": "s1", "cwd": root.join("repo"),
            "inbox": store.join("inbox"), "store": store
        });
        fs::write(store.join("codex-session/w1"), session.to_string()).expect("session");
        fs::write(store.join("threads/t7/thread.json"), meta.to_string()).expect("meta");
        prepare(&root);
        let pty = Pty::open();
        let mut chat = command(&root, &["chat", "--store", &store.to_string_lossy()]);
        pty.attach(&mut chat);
        Self {
            _child: Reaped(chat.spawn().expect("spawn chat")),
            pty,
            root,
            _dir: dir,
        }
    }

    pub(super) fn screen(&self) -> String {
        let bytes = self.pty.output.lock().map(|bytes| bytes.clone());
        strip_escapes(&String::from_utf8_lossy(&bytes.unwrap_or_default()))
    }

    pub(super) fn shows_after(&self, mark: &str, expect: &str) {
        wait_until(
            &format!("{expect:?} after the last {mark:?}"),
            &self.root,
            || {
                let screen = self.screen();
                let (_, after) = screen.rsplit_once(mark)?;
                after.contains(expect).then_some(())
            },
        );
    }

    fn asked(&self, times: usize) {
        wait_until(&format!("question {times}"), &self.root, || {
            (self.screen().matches(QUESTION).count() == times).then_some(())
        });
    }

    pub(super) fn press(&self, keys: &str) {
        self.pty.keys().write_all(keys.as_bytes()).expect("keys");
    }

    fn closed(&self) -> bool {
        read(&self.root, "store/threads/t7/thread.json").contains("\"closed\"")
    }

    pub(super) fn release_codex(&self) {
        fs::write(self.root.join("release"), "").expect("release");
    }
}

#[test]
fn a_session_resumed_during_the_closed_thread_question_leaves_it_on_screen() {
    let chat = LocalChat::start();
    chat.asked(1);
    chat.release_codex();
    chat.shows_after(RESUMED, QUESTION);
    assert!(chat.closed());
    chat.press("n\r");
    chat.shows_after(QUESTION, "kept ralph-server (t7)");
    assert!(!chat.closed());
}

#[test]
fn a_bare_enter_at_the_closed_thread_question_asks_again() {
    let chat = LocalChat::start();
    chat.asked(1);
    chat.press("\r");
    chat.asked(2);
    assert!(chat.closed());
    chat.press("n\r");
    chat.shows_after(QUESTION, "kept ralph-server (t7)");
    assert!(!chat.closed());
}

#[test]
fn a_bare_enter_at_the_close_question_over_connect_asks_again() {
    let question = "merge auth (t1) into main? 1 curator call, up to 3 [y/n]";
    let mut fixture = Fixture::start();
    fixture.talk_in_a_thread();
    let (_child, pty) = fixture.attach();
    fixture.enter(&pty, "/thread switch auth", "attached to");
    fixture.enter(&pty, "/thread close", question);
    pty.keys().write_all(b"\r").expect("bare enter");
    fixture.wait_for("the second question", |f| {
        (f.screen(&pty.output).matches(question).count() == 2).then_some(())
    });
    fixture.enter(&pty, "n", "kept auth (t1)");
    assert!(!fixture.merged());
}
