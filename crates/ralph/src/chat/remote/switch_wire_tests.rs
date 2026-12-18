use super::*;
use ralph_core::chat_status::{route_input, EmptySubmit, Route};
use ralph_server::chat::serve_proto::ThreadRequest;
use ralph_server::chat::serve_proto::{decode_frame, encode_frame};
use std::collections::BTreeSet;

#[test]
fn switch_creation_flags_survive_client_routing_and_wire() {
    let request = |line: &str| {
        let route = route_input(line, 0, &EmptySubmit::default(), &BTreeSet::new());
        thread_request(&route, Consent::No).unwrap().unwrap()
    };
    let plain = request("/thread switch fresh").into_request();
    for flag in ["--model sonnet", "--auto-merge", "--auto-drop"] {
        let line = format!("/thread switch fresh {flag}");
        let route = route_input(&line, 0, &EmptySubmit::default(), &BTreeSet::new());
        let Route::Switch {
            parsed: Ok(parsed), ..
        } = &route
        else {
            panic!("expected switch");
        };
        let command = thread_request(&route, Consent::No).unwrap().unwrap();
        assert_eq!(
            attached_after(None, &command),
            Some(ThreadRef::parse("fresh").unwrap())
        );
        let encoded = encode_frame(1, &command);
        let decoded = decode_frame::<ThreadCmd>(&encoded).unwrap().body;
        assert_eq!(
            decoded.into_request(),
            ThreadRequest::Attach(parsed.clone())
        );
        assert_ne!(command.into_request(), plain);
    }
}
