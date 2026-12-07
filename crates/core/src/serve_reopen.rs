use crate::chat_thread::ThreadMeta;

#[derive(Debug, PartialEq, Eq)]
pub enum Startup {
    Reopen { model: Option<String> },
    StayShut,
}

pub fn startup(meta: ThreadMeta) -> Startup {
    if meta.closed || meta.parked.is_some() || meta.merged.is_some() {
        Startup::StayShut
    } else {
        Startup::Reopen { model: meta.model }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decide(rest: &str) -> Startup {
        let text = format!(r#"{{"base":0,"created":"t"{rest}}}"#);
        startup(serde_json::from_str(&text).unwrap())
    }

    fn reopen(model: Option<&str>) -> Startup {
        Startup::Reopen {
            model: model.map(str::to_string),
        }
    }

    #[test]
    fn an_open_thread_reopens_with_its_model() {
        assert_eq!(decide(""), reopen(None));
        assert_eq!(decide(r#","model":"haiku""#), reopen(Some("haiku")));
        assert_eq!(decide(r#","auto":"merge""#), reopen(None));
    }

    #[test]
    fn a_refused_thread_reopens() {
        assert_eq!(decide(r#","refused":{"reason":"x"}"#), reopen(None));
    }

    #[test]
    fn a_closed_parked_or_merged_thread_stays_shut() {
        for rest in [
            r#","closed":true"#,
            r#","parked":{"at":"t"}"#,
            r#","merged":{"at":"t","digest":"d"}"#,
        ] {
            assert_eq!(decide(rest), Startup::StayShut, "{rest}");
        }
    }
}
