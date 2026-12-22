use super::connection::permit_open;
use super::{drive, step, Host, POISONED};
use crate::chat::thread::close::{close_update, record_close};
use crate::chat::thread::settle::{curator, settle_one};
use crate::chat::thread::{label_in, thread_dir, thread_workers, write_meta};
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_status::Listed;
use ralph_core::chat_thread::{config_root, AutoMode, ThreadId, ThreadLabel};
use ralph_core::chat_thread_auto::{CloseEvent, PendingClose};
use ralph_core::serve_close::{CloseId, Consent};
use ralph_core::serve_log::{Failure, Scope, ServeEvent};
use ralph_core::serve_supervisor::{Effect, Input, Supervisor};
use ralph_server::chat::fork::read_meta;
use ralph_server::chat::serve_proto::ServerMsg;
use std::path::Path;
use std::sync::Mutex;

pub(super) type Reply = (ServerMsg, Vec<Effect>);

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Settlement {
    pub name: ThreadId,
    pub id: CloseId,
    pub consent: Consent,
}

pub(super) fn close_thread(host: &Host, name: &ThreadId, flag: Option<AutoMode>) -> Reply {
    let main = config_root(&host.store_dir);
    let reply = blocking(|| {
        match gate(&host.supervisor, &main, name, flag, || {
            thread_workers(&main, name)
        }) {
            Ok(auto) => finish(host, &main, name, auto),
            Err(reply) => reply,
        }
    })
    .unwrap_or_else(|message| failed(&host.supervisor, &main, name, message));
    if matches!(reply.0, ServerMsg::CloseAsk { .. }) {
        host.log.emit(
            Scope::Session(SessionKey::Thread(name.clone())),
            ServeEvent::CloseOffered,
        );
    } else if matches!(reply.0, ServerMsg::Error { .. }) {
        host.log.emit(
            Scope::Session(SessionKey::Thread(name.clone())),
            ServeEvent::Failed(Failure::Close),
        );
    }
    reply
}

pub(super) fn settle_thread(host: &Host, request: Settlement) -> Reply {
    let main = config_root(&host.store_dir);
    let name = request.name.clone();
    blocking(|| {
        settle(
            &host.supervisor,
            &main,
            request,
            &mut curator(&main),
            &|name| thread_workers(&main, name),
        )
    })
    .unwrap_or_else(|message| {
        let after = step(&host.supervisor, &main, Input::Settled(name)).unwrap_or_default();
        (ServerMsg::Error { message }, after)
    })
}

fn blocking<T: Send>(work: impl FnOnce() -> T + Send) -> Result<T, String> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("serve-close".into())
            .spawn_scoped(scope, work)
            .map_err(|e| e.to_string())?
            .join()
            .map_err(|_| "ralph serve: the close stopped unexpectedly".to_string())
    })
}

fn failed(supervisor: &Mutex<Supervisor>, main: &Path, name: &ThreadId, message: String) -> Reply {
    let after = step(supervisor, main, Input::CloseFailed(name.clone())).unwrap_or_default();
    (ServerMsg::Error { message }, after)
}

#[allow(
    clippy::result_large_err,
    reason = "the refusal is the reply the connection sends, built once"
)]
fn gate(
    supervisor: &Mutex<Supervisor>,
    main: &Path,
    name: &ThreadId,
    flag: Option<AutoMode>,
    running_of: impl FnOnce() -> Vec<Listed>,
) -> Result<AutoMode, Reply> {
    let refuse = |message: String| (ServerMsg::Error { message }, Vec::new());
    step(supervisor, main, Input::CloseThread(name.clone()))
        .and_then(|effects| permit_open(&effects))
        .map_err(refuse)?;
    prepare(main, name, flag, running_of).map_err(|message| failed(supervisor, main, name, message))
}

fn prepare(
    main: &Path,
    name: &ThreadId,
    flag: Option<AutoMode>,
    running_of: impl FnOnce() -> Vec<Listed>,
) -> Result<AutoMode, String> {
    let dir = thread_dir(main, name);
    if let Some(meta) = close_update(&dir, Some(name), flag, running_of)? {
        write_meta(&dir, &meta).map_err(|e| format!("could not store the close choice: {e}"))?;
    }
    read_meta(&dir)
        .map_err(|e| format!("could not close thread {name}: {e}"))?
        .auto
        .ok_or_else(|| format!("thread {} has no close choice", label_in(&dir, name)))
}

fn finish(host: &Host, main: &Path, name: &ThreadId, auto: AutoMode) -> Reply {
    let marked = drive(host, vec![Effect::Close(SessionKey::Thread(name.clone()))])
        .map_err(|e| e.to_string())
        .and_then(|()| record_close(main, name, CloseEvent::Switched, chrono::Utc::now()))
        .and_then(|()| {
            step(
                &host.supervisor,
                main,
                Input::CloseMarked {
                    name: name.clone(),
                    auto,
                },
            )
        });
    match marked {
        Ok(effects) => offered(main, effects),
        Err(message) => failed(&host.supervisor, main, name, message),
    }
}

fn offered(main: &Path, effects: Vec<Effect>) -> Reply {
    let (offers, after): (Vec<_>, Vec<_>) = effects
        .into_iter()
        .partition(|effect| matches!(effect, Effect::Offer(_)));
    match offers.into_iter().next() {
        Some(Effect::Offer(offer)) => {
            let label = read_meta(&thread_dir(main, &offer.name)).map_or_else(
                |_| ThreadLabel::of(&offer.name),
                |meta| meta.label(&offer.name),
            );
            (
                ServerMsg::CloseAsk {
                    name: label,
                    thread: offer.name,
                    auto: offer.auto,
                    id: offer.id,
                },
                after,
            )
        }
        _ => (
            ServerMsg::Error {
                message: POISONED.to_string(),
            },
            after,
        ),
    }
}

fn settle(
    supervisor: &Mutex<Supervisor>,
    main: &Path,
    request: Settlement,
    curate: &mut impl FnMut(&ThreadId, &str) -> Result<String, String>,
    running_of: &impl Fn(&ThreadId) -> Vec<Listed>,
) -> Reply {
    let Settlement { name, id, consent } = request;
    let granted =
        step(supervisor, main, Input::Consent { name, id, consent }).and_then(|effects| {
            permit_open(&effects)?;
            effects
                .into_iter()
                .find_map(|effect| match effect {
                    Effect::Settle(offer, consent) => Some((offer, consent)),
                    _ => None,
                })
                .ok_or_else(|| POISONED.to_string())
        });
    let (offer, consent) = match granted {
        Ok(granted) => granted,
        Err(message) => return (ServerMsg::Error { message }, Vec::new()),
    };
    let answer = match consent {
        Consent::Yes => "y",
        Consent::No => "n",
    };
    let close = PendingClose {
        name: offer.name.clone(),
        label: label_in(&thread_dir(main, &offer.name), &offer.name),
        auto: offer.auto,
    };
    let message = settle_one(
        main,
        &close,
        &mut |_| Some(answer.to_string()),
        curate,
        running_of,
    );
    let after = step(supervisor, main, Input::Settled(offer.name)).unwrap_or_default();
    (ServerMsg::Done { message }, after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::thread::ensure;
    use ralph_core::chat_memory::Role;
    use ralph_server::chat::memory::Store;
    use std::path::PathBuf;

    fn side() -> ThreadId {
        ThreadId::parse("side").unwrap()
    }

    fn forked() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        Store::new(main.clone())
            .append(Role::User, "main one")
            .unwrap();
        ensure(&main, &side()).unwrap();
        Store::new(thread_dir(&main, &side()))
            .append(Role::User, "thread one")
            .unwrap();
        (root, main)
    }

    fn open_supervisor() -> Mutex<Supervisor> {
        let (mut supervisor, _) = Supervisor::start();
        supervisor.step(Input::Open(SessionKey::Thread(side())));
        Mutex::new(supervisor)
    }

    fn running() -> Vec<Listed> {
        vec![Listed::headless(
            "w1",
            ralph_core::worker::HarnessId::Claude,
        )]
    }

    fn offer(supervisor: &Mutex<Supervisor>, main: &Path) -> CloseId {
        let auto = gate(supervisor, main, &side(), Some(AutoMode::Merge), Vec::new)
            .ok()
            .unwrap();
        record_close(main, &side(), CloseEvent::Switched, chrono::Utc::now()).unwrap();
        let effects = step(supervisor, main, Input::CloseMarked { name: side(), auto }).unwrap();
        let Some(Effect::Offer(offer)) = effects.into_iter().next() else {
            panic!("no offer");
        };
        offer.id
    }

    fn answer(
        supervisor: &Mutex<Supervisor>,
        main: &Path,
        id: CloseId,
        running_of: &impl Fn(&ThreadId) -> Vec<Listed>,
    ) -> String {
        let request = Settlement {
            name: side(),
            id,
            consent: Consent::Yes,
        };
        let curate = &mut |_: &ThreadId, _: &str| Ok("done #side:0".to_string());
        match settle(supervisor, main, request, curate, running_of).0 {
            ServerMsg::Done { message } => message,
            _ => panic!("not a done frame"),
        }
    }

    fn auth_work() -> (tempfile::TempDir, PathBuf) {
        let (root, main) = forked();
        let dir = thread_dir(&main, &side());
        let mut meta = read_meta(&dir).unwrap();
        meta.name = Some(ThreadLabel::parse("Auth work").unwrap());
        write_meta(&dir, &meta).unwrap();
        (root, main)
    }

    fn refusal(supervisor: &Mutex<Supervisor>, main: &Path, input: Input) -> String {
        permit_open(&step(supervisor, main, input).unwrap()).unwrap_err()
    }

    fn settled(supervisor: &Mutex<Supervisor>, main: &Path, id: CloseId) -> String {
        let request = Settlement {
            name: side(),
            id,
            consent: Consent::Yes,
        };
        let curate = &mut |_: &ThreadId, _: &str| Ok(String::new());
        match settle(supervisor, main, request, curate, &|_| Vec::new()).0 {
            ServerMsg::Error { message } => message,
            _ => panic!("not an error frame"),
        }
    }

    #[test]
    fn a_settle_with_no_close_waiting_names_the_label() {
        let (_root, main) = auth_work();
        let supervisor = open_supervisor();
        let id = offer(&supervisor, &main);
        step(&supervisor, &main, Input::Settled(side())).unwrap();
        assert_eq!(
            settled(&supervisor, &main, id),
            "thread Auth work has no close waiting"
        );
    }

    #[test]
    fn a_stale_settle_names_the_label() {
        let (_root, main) = auth_work();
        let supervisor = open_supervisor();
        let stale = offer(&supervisor, &main);
        step(&supervisor, &main, Input::Settled(side())).unwrap();
        step(&supervisor, &main, Input::Open(SessionKey::Thread(side()))).unwrap();
        step(&supervisor, &main, Input::CloseThread(side())).unwrap();
        let auto = AutoMode::Merge;
        step(
            &supervisor,
            &main,
            Input::CloseMarked { name: side(), auto },
        )
        .unwrap();
        assert_eq!(
            settled(&supervisor, &main, stale),
            "thread Auth work has a newer close"
        );
    }

    #[test]
    fn a_send_to_a_closing_thread_names_the_label() {
        let (_root, main) = auth_work();
        let supervisor = open_supervisor();
        offer(&supervisor, &main);
        assert_eq!(
            refusal(&supervisor, &main, Input::Send(SessionKey::Thread(side()))),
            "thread Auth work is closing"
        );
    }

    #[test]
    fn a_busy_thread_refusal_names_the_label() {
        let (_root, main) = auth_work();
        let supervisor = open_supervisor();
        let send = || Input::Send(SessionKey::Thread(side()));
        step(&supervisor, &main, send()).unwrap();
        assert_eq!(
            refusal(&supervisor, &main, send()),
            "thread Auth work is busy"
        );
    }

    #[test]
    fn an_unopened_thread_refusal_names_the_label() {
        let (_root, main) = auth_work();
        let supervisor = Mutex::new(Supervisor::start().0);
        assert_eq!(
            refusal(&supervisor, &main, Input::Send(SessionKey::Thread(side()))),
            "thread Auth work is not open"
        );
    }

    #[test]
    fn a_second_open_refusal_names_the_label() {
        let (_root, main) = auth_work();
        let supervisor = open_supervisor();
        assert_eq!(
            refusal(&supervisor, &main, Input::Open(SessionKey::Thread(side()))),
            "thread Auth work is already open"
        );
    }

    #[test]
    fn an_idle_cancel_refusal_names_the_label() {
        let (_root, main) = auth_work();
        let supervisor = open_supervisor();
        assert_eq!(
            refusal(
                &supervisor,
                &main,
                Input::Cancel(SessionKey::Thread(side()))
            ),
            "thread Auth work is not running a turn"
        );
    }

    #[test]
    fn a_close_with_a_running_worker_leaves_the_session_open() {
        let (_root, main) = forked();
        let supervisor = open_supervisor();
        let gated = gate(&supervisor, &main, &side(), Some(AutoMode::Merge), running);
        let Err((ServerMsg::Error { message }, _)) = gated else {
            panic!("the gate let a running worker through");
        };
        assert!(message.contains("w1"), "{message}");
        let mut held = supervisor.lock().unwrap();
        assert!(!held.settling());
        let key = SessionKey::Thread(side());
        assert_eq!(held.step(Input::Send(key.clone())), vec![Effect::Run(key)]);
        assert!(!read_meta(&thread_dir(&main, &side())).unwrap().closed);
    }

    #[test]
    fn a_yes_merges_with_a_fake_digest_and_records_it_in_main() {
        let (_root, main) = forked();
        let supervisor = open_supervisor();
        let id = offer(&supervisor, &main);
        let log_before = Store::new(main.clone()).log_len().unwrap();
        let message = answer(&supervisor, &main, id, &|_| Vec::new());
        assert!(message.contains("done #side:0"), "{message}");
        let merged = read_meta(&thread_dir(&main, &side())).unwrap().merged;
        assert_eq!(merged.unwrap().digest, "done #side:0");
        assert_eq!(Store::new(main).log_len().unwrap(), log_before + 1);
        assert!(!supervisor.lock().unwrap().settling());
    }

    #[test]
    fn a_refused_settlement_keeps_the_thread_and_names_the_command() {
        let (_root, main) = forked();
        let supervisor = open_supervisor();
        let id = offer(&supervisor, &main);
        let message = answer(&supervisor, &main, id, &|_| running());
        assert!(message.contains("ralph thread merge side"), "{message}");
        let meta = read_meta(&thread_dir(&main, &side())).unwrap();
        assert!(meta.merged.is_none());
        assert!(meta.refused.is_some());
        assert!(!supervisor.lock().unwrap().settling());
    }
}
