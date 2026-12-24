use crate::render::{render_markdown, render_spec_html};
use crate::route::{error, json_ok, ApiRequest, ApiResponse};

pub(crate) const MAX_BODY: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyPlan {
    Skip,
    Read(usize),
    TooLarge,
}

pub(crate) fn plan_body(declared: Option<usize>, accepts: bool) -> BodyPlan {
    match declared {
        Some(length) if length > MAX_BODY => BodyPlan::TooLarge,
        _ if !accepts => BodyPlan::Skip,
        Some(0) => BodyPlan::Skip,
        Some(length) => BodyPlan::Read(length),
        None => BodyPlan::Read(MAX_BODY + 1),
    }
}

pub(crate) fn exceeds_cap(read: usize) -> bool {
    read > MAX_BODY
}

pub(crate) fn read_outcome(body: Vec<u8>, failed: bool) -> (Vec<u8>, bool) {
    if exceeds_cap(body.len()) {
        (Vec::new(), true)
    } else if failed {
        (Vec::new(), false)
    } else {
        (body, false)
    }
}

pub(crate) fn reject_oversize(request: &ApiRequest) -> Option<ApiResponse> {
    (request.body_too_large || exceeds_cap(request.body.len())).then(|| error(413, "too large"))
}

fn is_json(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|value| value.split(';').next())
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case("application/json"))
}

enum RenderPayload {
    Markdown(String),
    Spec(String),
}

fn parse_payload(body: &[u8]) -> Option<RenderPayload> {
    let mut value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let map = value.as_object_mut()?;
    match (map.remove("markdown"), map.remove("spec")) {
        (Some(serde_json::Value::String(md)), None) => Some(RenderPayload::Markdown(md)),
        (None, Some(serde_json::Value::String(spec))) => Some(RenderPayload::Spec(spec)),
        _ => None,
    }
}

pub(crate) fn render(request: &ApiRequest) -> ApiResponse {
    if !is_json(request.content_type.as_deref()) {
        return error(415, "unsupported media type");
    }
    match parse_payload(&request.body) {
        Some(RenderPayload::Markdown(markdown)) => {
            json_ok(serde_json::json!({ "html": render_markdown(&markdown) }))
        }
        Some(RenderPayload::Spec(spec)) => match render_spec_html(&spec) {
            Ok(html) => json_ok(serde_json::json!({ "html": html })),
            Err(_) => error(400, "bad request"),
        },
        None => error(400, "bad request"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(body: Vec<u8>, body_too_large: bool) -> ApiRequest {
        ApiRequest {
            method: "POST".to_string(),
            path: "/x".to_string(),
            query: String::new(),
            host: None,
            authorization: None,
            cookies: vec![],
            body,
            content_type: None,
            body_too_large,
        }
    }

    #[test]
    fn the_body_plan_follows_the_declared_length_and_acceptance() {
        for (declared, accepts, plan) in [
            (Some(0), true, BodyPlan::Skip),
            (Some(MAX_BODY), true, BodyPlan::Read(MAX_BODY)),
            (Some(MAX_BODY + 1), true, BodyPlan::TooLarge),
            (Some(usize::MAX), true, BodyPlan::TooLarge),
            (None, true, BodyPlan::Read(MAX_BODY + 1)),
            (Some(10), false, BodyPlan::Skip),
            (Some(MAX_BODY), false, BodyPlan::Skip),
            (Some(MAX_BODY + 1), false, BodyPlan::TooLarge),
            (None, false, BodyPlan::Skip),
        ] {
            assert_eq!(
                plan_body(declared, accepts),
                plan,
                "{declared:?} accepts: {accepts}"
            );
        }
    }

    #[test]
    fn a_read_keeps_its_bytes_unless_it_failed_or_is_over_the_cap() {
        let at_cap = vec![1; MAX_BODY];
        let over_cap = vec![0; MAX_BODY + 1];
        for (name, body, failed, outcome) in [
            ("clean", vec![1, 2], false, (vec![1, 2], false)),
            ("clean at the cap", at_cap.clone(), false, (at_cap, false)),
            (
                "clean over the cap",
                over_cap.clone(),
                false,
                (vec![], true),
            ),
            ("failed under the cap", vec![0; 10], true, (vec![], false)),
            ("failed over the cap", over_cap, true, (vec![], true)),
        ] {
            assert!(read_outcome(body, failed) == outcome, "{name}");
        }
    }

    #[test]
    fn declared_or_read_oversize_is_413_json() {
        for (name, oversize) in [
            ("declared", request(vec![], true)),
            ("read", request(vec![0; MAX_BODY + 1], false)),
        ] {
            let response = reject_oversize(&oversize).unwrap();
            assert_eq!(response.status, 413, "{name}");
            assert_eq!(response.body, br#"{"error":"too large"}"#, "{name}");
        }
    }

    fn json_request(content_type: Option<&str>, body: &[u8]) -> ApiRequest {
        let mut req = request(body.to_vec(), false);
        req.content_type = content_type.map(str::to_string);
        req
    }

    #[test]
    fn only_application_json_with_any_case_or_charset_is_json() {
        for (value, json) in [
            (Some("application/json"), true),
            (Some("Application/JSON"), true),
            (Some("application/json; charset=utf-8"), true),
            (Some("application/json;charset=UTF-8"), true),
            (Some("text/plain"), false),
            (Some("application/jsonx"), false),
            (Some("application/json5"), false),
            (Some(""), false),
            (None, false),
        ] {
            assert_eq!(is_json(value), json, "{value:?}");
        }
    }

    #[test]
    fn only_a_single_text_field_parses() {
        for (body, markdown) in [
            (&br##"{"markdown":"# a","extra":1}"##[..], Some("# a")),
            (br#"{"markdown":""}"#, Some("")),
            (b"", None),
            (b"nope", None),
            (b"[]", None),
            (b"{}", None),
            (br#"{"other":"x"}"#, None),
            (br#"{"markdown":null}"#, None),
            (br#"{"markdown":5}"#, None),
            (br#"{"markdown":["x"]}"#, None),
            (br#"{"markdown":"a","spec":"b"}"#, None),
            (b"{\"markdown\":\"\xff\"}", None),
        ] {
            let name = String::from_utf8_lossy(body);
            match parse_payload(body) {
                Some(RenderPayload::Markdown(found)) => {
                    assert_eq!(Some(found.as_str()), markdown, "{name}");
                }
                Some(RenderPayload::Spec(_)) => panic!("{name} parsed as a spec"),
                None => assert_eq!(markdown, None, "{name}"),
            }
        }
    }

    #[test]
    fn render_checks_content_type_before_body() {
        let response = render(&json_request(Some("text/plain"), b"nope"));
        assert_eq!(response.status, 415);
        assert_eq!(response.body, br#"{"error":"unsupported media type"}"#);
    }
}
