use ralph_core::chat_stage::view::StageView;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageForm {
    View,
    Raw,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "form", rename_all = "snake_case")]
pub enum StageReply {
    View { view: Option<StageView> },
    Raw { turn_text: String },
}

#[cfg(test)]
mod tests {
    use super::super::{decode_frame, encode_frame, ClientMsg, ServerMsg};
    use super::*;
    use ralph_core::chat_stage::view::{Fact, Need};
    use ralph_core::chat_status::{WorkerActivity, WorkerState};
    use ralph_core::chat_thread::ThreadRef;
    use ralph_core::workers_view::RowState;

    fn view() -> StageView {
        StageView {
            thread: None,
            needs: vec![Need::Worker(WorkerState {
                id: "w1".to_string(),
                state: RowState::Live(WorkerActivity::Permission),
            })],
            open: Vec::new(),
            running: vec![Fact::Inbox(2)],
        }
    }

    #[test]
    fn a_stage_reply_survives_the_wire() {
        let reply = StageReply::View { view: Some(view()) };
        let line = encode_frame(
            7,
            &ServerMsg::Stage {
                reply: reply.clone(),
            },
        );
        let frame = decode_frame::<ServerMsg>(line.trim_end()).unwrap();
        let ServerMsg::Stage { reply: back } = frame.body else {
            panic!("not a stage frame");
        };
        assert_eq!(back, reply);
        let raw = StageReply::Raw {
            turn_text: "Stage: empty".to_string(),
        };
        let line = encode_frame(8, &ServerMsg::Stage { reply: raw.clone() });
        let ServerMsg::Stage { reply: back } =
            decode_frame::<ServerMsg>(line.trim_end()).unwrap().body
        else {
            panic!("not a stage frame");
        };
        assert_eq!(back, raw);
    }

    #[test]
    fn a_bad_thread_name_is_refused_on_the_wire() {
        let reply = StageReply::View { view: Some(view()) };
        let mut value = serde_json::to_value(&reply).unwrap();
        value["view"]["thread"] = serde_json::json!("bad\u{1b}name");
        let line = serde_json::to_string(&serde_json::json!({
            "v": super::super::VERSION,
            "id": 1,
            "body": {"type": "stage", "reply": value},
        }))
        .unwrap();
        assert!(decode_frame::<ServerMsg>(&line).is_err());
        let ok = ClientMsg::Stage {
            thread: Some(ThreadRef::parse("a").unwrap()),
            form: StageForm::Raw,
        };
        let line = encode_frame(2, &ok);
        assert_eq!(decode_frame::<ClientMsg>(line.trim_end()).unwrap().body, ok);
    }
}
