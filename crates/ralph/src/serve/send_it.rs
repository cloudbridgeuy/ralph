use ralph_core::chat_process::SessionKey;
use ralph_server::chat::send_it::Screen;
use ralph_server::chat::serve_proto::ServerMsg;
use ralph_server::chat::session::{At, PeerUid, Reply};

#[derive(Default)]
pub(super) struct Shown(Option<(SessionKey, String)>);

impl Shown {
    pub(super) fn at(&self, key: &SessionKey, width: usize, peer_uid: PeerUid) -> At<'_> {
        At {
            shown_plan: self
                .0
                .as_ref()
                .filter(|(shown, _)| shown == key)
                .map(|(_, hash)| hash.as_str()),
            typed_at_prompt: true,
            width,
            peer_uid,
        }
    }

    pub(super) fn update(&mut self, key: &SessionKey, shown: Option<Option<String>>) {
        if let Some(hash) = shown {
            self.0 = hash.map(|hash| (key.clone(), hash));
        }
    }

    pub(super) fn screen(&mut self, key: &SessionKey, screen: Screen) -> ServerMsg {
        self.update(key, Some(screen.shown.clone()));
        ServerMsg::Screen(screen.into())
    }

    pub(super) fn reply(&mut self, key: &SessionKey, reply: Reply) -> ServerMsg {
        self.update(key, reply.shown);
        ServerMsg::Screen(reply.screen.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_send_it::{Limits, Seen, VerifyMode};
    use ralph_server::chat::send_it::SendIt;
    use ralph_server::chat::session::PeerUid;
    use serde_json::json;
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::Arc;

    const LIMITS: Limits = Limits {
        max_turns: 3,
        max_usd: 1.0,
        verify: VerifyMode::Off,
    };

    fn proposed(dir: &Path) -> SendIt {
        let send_it = SendIt::new(dir, LIMITS, Arc::new(|_| {})).unwrap();
        send_it
            .propose(&json!({
                "goal": "ship GUZ-1",
                "steps": [{"do": "run the checks", "criterion": {"kind": "check_passes", "command": "cargo xtask lint"}}]
            }))
            .unwrap();
        send_it
    }

    fn go(send_it: &SendIt, shown: &Shown) -> bool {
        let seen = Seen {
            last: &HashMap::new(),
            running: &[],
        };
        let at = shown.at(&SessionKey::Main, 80, PeerUid(4242));
        send_it.go(&at, &seen).1.is_some()
    }

    #[test]
    fn a_go_for_a_plan_this_connection_never_saw_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        assert!(!go(&send_it, &Shown::default()));
        assert_eq!(send_it.load().unwrap().unwrap().approved, None);
    }

    #[test]
    fn a_second_same_uid_connection_can_go_after_it_shows_the_plan() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        let first = Shown::default();
        let mut second = Shown::default();
        second.update(&SessionKey::Main, Some(send_it.status(80).shown));
        assert!(!go(&send_it, &first));
        assert!(go(&send_it, &second));
    }

    #[test]
    fn a_plan_shown_for_one_session_does_not_count_for_another() {
        let dir = tempfile::tempdir().unwrap();
        let send_it = proposed(dir.path());
        let mut shown = Shown::default();
        let side = SessionKey::Thread(ralph_core::chat_thread::ThreadName::parse("side").unwrap());
        shown.update(&side, Some(send_it.status(80).shown));
        assert!(!go(&send_it, &shown));
        shown.update(&SessionKey::Main, Some(send_it.status(80).shown));
        shown.update(&SessionKey::Main, Some(None));
        assert!(!go(&send_it, &shown));
    }
}
