use super::connection::resolve_attach;
use super::open::attach;
use super::Host;
use ralph_core::chat_pair::PairId;
use ralph_core::chat_process::SessionKey;
use ralph_core::chat_switch::SwitchRequest;
use ralph_server::chat::serve_proto::{ServerMsg, SteerRefused, SteerTo};

pub(super) fn reply(host: &Host, pair: &PairId, to: SteerTo) -> ServerMsg {
    match steer(host, pair, to) {
        Ok(key) => ServerMsg::Done {
            message: format!("attached to {key}"),
        },
        Err(refused) => ServerMsg::SteerRefused { refused },
    }
}

fn steer(host: &Host, pair: &PairId, to: SteerTo) -> Result<SessionKey, SteerRefused> {
    let req = SwitchRequest::from(to);
    let not_attached = |reason| SteerRefused::NotAttached { reason };
    let key = resolve_attach(&host.store_dir, host.harness(), req.clone()).map_err(not_attached)?;
    attach(host, &key, &req).map_err(not_attached)?;
    host.clients.steer(pair, key.clone())?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_pair::{PairId, PairRole, PairSeat};
    use ralph_core::chat_process::SessionKey;
    use ralph_core::chat_thread::ThreadRef;
    use ralph_core::serve_supervisor::Supervisor;
    use ralph_server::chat::serve_proto::{hello_reply, SteerRefused, SteerTo, VERSION};
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_steer_that_attach_refuses_leaves_the_seat() {
        let dir = tempfile::tempdir().unwrap();
        let (supervisor, _) = Supervisor::start();
        let host = Host::over(dir.path().to_path_buf(), supervisor);
        let sink: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let hello = hello_reply(VERSION);
        let pair = PairId::parse("calm-otter").unwrap();
        let seat = |role| PairSeat {
            id: pair.clone(),
            role,
        };
        let prompt = host.clients.greet(&(sink.clone() as _), 1, &hello).unwrap();
        let output = host.clients.greet(&(sink as _), 1, &hello).unwrap();
        host.clients
            .claim_pair(prompt, seat(PairRole::Prompt))
            .unwrap();
        host.clients
            .claim_pair(output, seat(PairRole::Output))
            .unwrap();
        let ghost = SteerTo::Thread {
            name: ThreadRef::parse("ghost").unwrap(),
        };
        assert!(matches!(
            steer(&host, &pair, ghost),
            Err(SteerRefused::NotAttached { .. })
        ));
        assert_eq!(host.clients.leader_session(output), Ok(SessionKey::Main));
    }
}
