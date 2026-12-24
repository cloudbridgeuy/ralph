use super::clients::{write_frame, Writer};
use super::{Host, ServeLog};
use crate::chat::thread::{label_in, thread_dir};
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_socket::MAX_FRAME_BYTES;
use ralph_core::chat_thread::{config_root, ThreadId, ThreadLabel};
use ralph_core::serve_log::{Scope, ServeEvent};
use ralph_core::worker::{BlockedContent, WorkerId, BLOCKED_DIR};
use ralph_server::chat::serve_proto::{
    encode_frame, worker_blocked_pushes, Covered, PushEvent, ServerMsg, Standing, StandingAsk,
    StandingBlock, WorkerBlockedMap,
};
use std::path::PathBuf;
use std::sync::PoisonError;
use std::time::Instant;

pub(super) fn facts(pushes: &[PushEvent]) -> Vec<(SessionKey, WorkerId, Option<String>)> {
    pushes
        .iter()
        .filter_map(|push| match push {
            PushEvent::Blocked {
                thread,
                worker,
                content,
                ..
            } => Some((
                thread.clone().map_or(SessionKey::Main, SessionKey::Thread),
                worker.clone(),
                content.as_ref().map(|content| content.tool.clone()),
            )),
            _ => None,
        })
        .collect()
}

pub(super) fn emit(log: ServeLog, facts: Vec<(SessionKey, WorkerId, Option<String>)>) {
    for (key, worker, tool) in facts {
        let event = match &tool {
            Some(tool) => ServeEvent::Blocked(&worker, tool),
            None => ServeEvent::Settled(&worker),
        };
        log.emit(Scope::Session(key), event);
    }
}

fn thread_of(key: &SessionKey) -> Option<ThreadId> {
    match key {
        SessionKey::Main => None,
        SessionKey::Thread(name) => Some(name.clone()),
    }
}

pub(super) fn poll_blocked(
    seen: &mut WorkerBlockedMap,
    draining_since: Option<Instant>,
    stores: &[(SessionKey, PathBuf)],
    label_of: &dyn Fn(&ThreadId) -> ThreadLabel,
) -> Vec<PushEvent> {
    let (now, _) = read_blocked(stores);
    advance(seen, draining_since.is_some(), now, label_of)
}

fn advance(
    seen: &mut WorkerBlockedMap,
    draining: bool,
    now: WorkerBlockedMap,
    label_of: &dyn Fn(&ThreadId) -> ThreadLabel,
) -> Vec<PushEvent> {
    if draining {
        return Vec::new();
    }
    let pushes = worker_blocked_pushes(seen, &now, label_of);
    *seen = now;
    pushes
}

fn read_blocked(stores: &[(SessionKey, PathBuf)]) -> (WorkerBlockedMap, Vec<String>) {
    let mut blocked = WorkerBlockedMap::new();
    let mut unlisted = Vec::new();
    for (key, store) in stores {
        let thread = thread_of(key);
        let Ok(entries) = std::fs::read_dir(store.join(BLOCKED_DIR)) else {
            continue;
        };
        for entry in entries.flatten() {
            let parsed = std::fs::read_to_string(entry.path())
                .ok()
                .and_then(|marker| serde_json::from_str::<BlockedContent>(&marker).ok());
            if let Some(content) = parsed {
                let name = entry.file_name().to_string_lossy().into_owned();
                match WorkerId::parse(&name) {
                    Ok(worker) => {
                        blocked.insert((thread.clone(), worker), content);
                    }
                    Err(error) => {
                        let session = thread.as_ref().map_or("main", ThreadId::as_str);
                        unlisted.push(format!(
                            "blocked marker {name} in {session} is not listed: {error}"
                        ));
                    }
                }
            }
        }
    }
    (blocked, unlisted)
}

fn standing(
    now: WorkerBlockedMap,
    stores: &[(SessionKey, PathBuf)],
    label_of: &dyn Fn(&ThreadId) -> ThreadLabel,
    held: &dyn Fn(&SessionKey) -> Vec<BlockedContent>,
) -> Standing {
    let mut standing = Standing::default();
    for (key, _) in stores {
        let thread = thread_of(key);
        let asks = held(key).into_iter().map(|content| StandingAsk {
            thread: thread.clone(),
            content,
        });
        standing.asks.extend(asks);
        standing.covered.push(Covered {
            label: thread.as_ref().map(label_of),
            thread,
        });
    }
    for ((thread, worker), content) in now {
        standing.blocked.push(StandingBlock {
            thread,
            worker,
            content,
        });
    }
    standing
}

fn fitted(standing: Standing) -> ServerMsg {
    let reply = ServerMsg::Standing(standing);
    let length = encode_frame(u64::MAX, &reply).len();
    if length <= MAX_FRAME_BYTES {
        return reply;
    }
    ServerMsg::Error {
        message: format!(
            "{length} byte standing reply is over the {MAX_FRAME_BYTES} byte frame limit"
        ),
    }
}

fn standing_now(
    seen: &mut WorkerBlockedMap,
    draining: bool,
    stores: &[(SessionKey, PathBuf)],
    label_of: &dyn Fn(&ThreadId) -> ThreadLabel,
    held: &dyn Fn(&SessionKey) -> Vec<BlockedContent>,
) -> (Standing, Vec<String>, Vec<PushEvent>) {
    let (now, unlisted) = read_blocked(stores);
    let pushes = advance(seen, draining, now.clone(), label_of);
    let standing = standing(now, stores, label_of, held);
    (standing, unlisted, pushes)
}

pub(super) fn standing_reply(host: &Host, writer: &Writer) -> ServerMsg {
    let root = config_root(&host.store_dir);
    let sessions = &host.sessions;
    let mut seen = host.blocked.lock().unwrap_or_else(PoisonError::into_inner);
    let (standing, unlisted, pushes) = standing_now(
        &mut seen,
        host.draining(),
        &sessions.stores(),
        &|id| label_in(&thread_dir(&root, id), id),
        &|key| {
            sessions
                .get(key)
                .map(|open| open.gate.held())
                .unwrap_or_default()
        },
    );
    let observed = facts(&pushes);
    pushes.into_iter().for_each(|push| {
        host.clients.push_event(push);
    });
    drop(seen);
    emit(host.log, observed);
    for text in unlisted {
        host.log.emit(Scope::Serve, ServeEvent::Warned(&text));
        if write_frame(writer, 0, &ServerMsg::Notice { text })
            .is_err_and(|e| !super::clients::reported(&e))
        {
            host.log
                .emit(Scope::Serve, ServeEvent::Warned("notice not sent"));
        }
    }
    fitted(standing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn content(request_id: &str) -> BlockedContent {
        BlockedContent {
            request_id: request_id.into(),
            tool: "Bash".into(),
            summary: "ls".into(),
            options: Vec::new(),
            pending: Vec::new(),
        }
    }

    fn mark(store: &Path, name: &str, content: &BlockedContent) {
        let dir = store.join(BLOCKED_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), serde_json::to_string(content).unwrap()).unwrap();
    }

    fn side() -> ThreadId {
        ThreadId::parse("side").unwrap()
    }

    #[test]
    fn standing_holds_markers_and_held_asks_of_open_sessions() {
        let root = tempfile::tempdir().unwrap();
        let (main, thread) = (root.path().join("main"), root.path().join("side"));
        mark(&thread, "w1", &content("r1"));
        let stores = [
            (SessionKey::Main, main),
            (SessionKey::Thread(side()), thread),
        ];
        let held = |key: &SessionKey| match key {
            SessionKey::Main => vec![content("a1")],
            SessionKey::Thread(_) => Vec::new(),
        };
        let expected = Standing {
            covered: vec![
                Covered {
                    thread: None,
                    label: None,
                },
                Covered {
                    thread: Some(side()),
                    label: Some(ThreadLabel::of(&side())),
                },
            ],
            blocked: vec![StandingBlock {
                thread: Some(side()),
                worker: WorkerId::parse("w1").unwrap(),
                content: content("r1"),
            }],
            asks: vec![StandingAsk {
                thread: None,
                content: content("a1"),
            }],
        };
        let (now, unlisted) = read_blocked(&stores);
        assert_eq!(
            (standing(now, &stores, &ThreadLabel::of, &held), unlisted),
            (expected, Vec::new())
        );
    }

    #[test]
    fn a_marker_with_a_bad_worker_name_is_reported() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().to_path_buf();
        mark(&store, "not_a_worker", &content("r1"));
        let stores = [(SessionKey::Main, store)];
        let (now, unlisted) = read_blocked(&stores);
        let standing = standing(now, &stores, &ThreadLabel::of, &|_| Vec::new());
        assert_eq!(
            (standing.blocked, unlisted),
            (
                Vec::new(),
                vec![
                    "blocked marker not_a_worker in main is not listed: Worker id \'not_a_worker\' may only use letters, digits and dashes."
                        .to_string()
                ]
            )
        );
    }

    #[test]
    fn a_draining_serve_pushes_no_settled_frame_for_markers_still_on_disk() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().to_path_buf();
        mark(&store, "w1", &content("r1"));
        let open = [(SessionKey::Main, store.clone())];
        let mut seen = WorkerBlockedMap::new();
        let serving = poll_blocked(&mut seen, None, &open, &ThreadLabel::of);
        assert_eq!(serving.len(), 1);
        let draining = poll_blocked(&mut seen, Some(Instant::now()), &[], &ThreadLabel::of);
        let frames: Vec<_> = draining
            .iter()
            .map(|frame| serde_json::to_value(frame).unwrap())
            .collect();
        assert!(store.join(BLOCKED_DIR).join("w1").exists());
        assert_eq!(frames, Vec::<serde_json::Value>::new());
    }

    fn frames(pushes: &[PushEvent]) -> Vec<serde_json::Value> {
        pushes
            .iter()
            .map(|frame| serde_json::to_value(frame).unwrap())
            .collect()
    }

    fn pushed(worker: &str, content: Option<BlockedContent>) -> Vec<serde_json::Value> {
        frames(&[PushEvent::Blocked {
            thread: None,
            label: None,
            worker: WorkerId::parse(worker).unwrap(),
            content,
        }])
    }

    fn reply(
        seen: &mut WorkerBlockedMap,
        draining: bool,
        store: &Path,
    ) -> (Standing, Vec<PushEvent>) {
        let stores = [(SessionKey::Main, store.to_path_buf())];
        let (standing, _, pushes) =
            standing_now(seen, draining, &stores, &ThreadLabel::of, &|_| Vec::new());
        (standing, pushes)
    }

    fn poll(seen: &mut WorkerBlockedMap, store: &Path) -> Vec<serde_json::Value> {
        let stores = [(SessionKey::Main, store.to_path_buf())];
        frames(&poll_blocked(seen, None, &stores, &ThreadLabel::of))
    }

    fn settle(store: &Path, name: &str) {
        std::fs::remove_file(store.join(BLOCKED_DIR).join(name)).unwrap();
    }

    #[test]
    fn a_block_listed_in_a_standing_reply_is_pushed_settled_when_its_marker_goes() {
        let root = tempfile::tempdir().unwrap();
        mark(root.path(), "w1", &content("r1"));
        let mut seen = WorkerBlockedMap::new();
        reply(&mut seen, false, root.path());
        settle(root.path(), "w1");
        assert_eq!(poll(&mut seen, root.path()), pushed("w1", None));
    }

    #[test]
    fn a_block_listed_in_a_standing_reply_is_not_pushed_again_by_the_next_poll() {
        let root = tempfile::tempdir().unwrap();
        mark(root.path(), "w1", &content("r1"));
        let mut seen = WorkerBlockedMap::new();
        reply(&mut seen, false, root.path());
        assert_eq!(
            poll(&mut seen, root.path()),
            Vec::<serde_json::Value>::new()
        );
    }

    #[test]
    fn a_standing_reply_pushes_a_block_raised_since_the_last_poll_to_every_client() {
        let root = tempfile::tempdir().unwrap();
        mark(root.path(), "w1", &content("r1"));
        let (_, pushes) = reply(&mut WorkerBlockedMap::new(), false, root.path());
        assert_eq!(frames(&pushes), pushed("w1", Some(content("r1"))));
    }

    #[test]
    fn a_standing_reply_pushes_settled_for_a_block_gone_since_the_last_poll() {
        let root = tempfile::tempdir().unwrap();
        mark(root.path(), "w1", &content("r1"));
        let mut seen = WorkerBlockedMap::new();
        poll(&mut seen, root.path());
        settle(root.path(), "w1");
        let (_, pushes) = reply(&mut seen, false, root.path());
        assert_eq!(frames(&pushes), pushed("w1", None));
    }

    #[test]
    fn a_draining_standing_reply_pushes_nothing_and_keeps_the_seen_map() {
        let root = tempfile::tempdir().unwrap();
        mark(root.path(), "w1", &content("r1"));
        let mut seen = WorkerBlockedMap::new();
        poll(&mut seen, root.path());
        let before = seen.clone();
        settle(root.path(), "w1");
        let (standing, pushes) = reply(&mut seen, true, root.path());
        assert_eq!(
            (standing.blocked, frames(&pushes), seen),
            (Vec::new(), Vec::new(), before)
        );
    }

    #[test]
    fn a_standing_reply_over_the_frame_limit_is_an_error() {
        let huge = Standing {
            asks: vec![StandingAsk {
                thread: None,
                content: content(&"x".repeat(MAX_FRAME_BYTES)),
            }],
            ..Standing::default()
        };
        assert!(matches!(fitted(huge), ServerMsg::Error { .. }));
    }
}
