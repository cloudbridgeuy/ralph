use crate::stream::{OutputTokensDetails, Usage};
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FxUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

pub fn fx_usage(raw: FxUsage) -> Result<Usage, &'static str> {
    let input_tokens = raw
        .input_tokens
        .checked_sub(raw.cache_read_tokens.unwrap_or(0))
        .ok_or("fx cache read tokens exceed input tokens")?;
    if raw
        .reasoning_tokens
        .is_some_and(|tokens| tokens > raw.output_tokens)
    {
        return Err("fx reasoning tokens exceed output tokens");
    }
    Ok(Usage {
        input_tokens,
        output_tokens: raw.output_tokens,
        cache_read_input_tokens: raw.cache_read_tokens,
        cache_creation_input_tokens: None,
        cache_creation: None,
        output_tokens_details: raw
            .reasoning_tokens
            .map(|thinking_tokens| OutputTokensDetails {
                thinking_tokens: Some(thinking_tokens),
            }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::{ContentBlock, StreamEvent, TerminalReason};
    use crate::worker::{AgyEvent, AgyStream, StopReason};
    use serde_json::json;

    #[test]
    fn fx_usage_checks_cache_math_and_omits_malformed_totals() {
        for (raw, input, output, cache, reasoning) in [
            (
                json!({"inputTokens":13278,"outputTokens":411,"cacheReadTokens":4155,"reasoningTokens":274}),
                9123,
                411,
                Some(4155),
                Some(274),
            ),
            (
                json!({"inputTokens":7042,"outputTokens":52,"cacheReadTokens":4913,"reasoningTokens":33}),
                2129,
                52,
                Some(4913),
                Some(33),
            ),
            (
                json!({"inputTokens":10,"outputTokens":0}),
                10,
                0,
                None,
                None,
            ),
            (
                json!({"inputTokens":10,"outputTokens":1,"cacheReadTokens":0,"reasoningTokens":0}),
                10,
                1,
                Some(0),
                Some(0),
            ),
        ] {
            let usage = fx_usage(serde_json::from_value(raw).unwrap()).unwrap();
            assert_eq!(
                (
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.cache_read_input_tokens
                ),
                (input, output, cache)
            );
            assert_eq!(
                usage.output_tokens_details.and_then(|d| d.thinking_tokens),
                reasoning
            );
            assert_eq!(usage.cache_creation_input_tokens, None);
        }
        for raw in [
            json!({}),
            json!({"inputTokens":1}),
            json!({"inputTokens":-1,"outputTokens":1}),
            json!({"inputTokens":1.5,"outputTokens":1}),
            json!({"inputTokens":"1","outputTokens":1}),
            json!({"inputTokens":1,"outputTokens":1,"cacheReadTokens":"bad"}),
        ] {
            assert!(serde_json::from_value::<FxUsage>(raw).is_err());
        }
        for raw in [
            json!({"inputTokens":1,"outputTokens":1,"cacheReadTokens":2}),
            json!({"inputTokens":1,"outputTokens":1,"reasoningTokens":2}),
        ] {
            assert!(fx_usage(serde_json::from_value(raw).unwrap()).is_err());
        }
    }

    #[test]
    fn fx_finish_flushes_text_preserves_usage_and_unknown_cost() {
        let mut stream = AgyStream::for_model("fx-model");
        let events = stream.events(&AgyEvent::Update(
            &json!({"sessionUpdate":"agent_message_chunk","content":{"text":"partial"}}),
        ));
        assert_eq!(events.len(), 1);
        let usage = fx_usage(serde_json::from_value(json!({"inputTokens":7042,"outputTokens":52,"cacheReadTokens":4913,"reasoningTokens":33})).unwrap()).unwrap();
        let events = stream.finish(StopReason::EndTurn, Some(usage.clone()));
        let [StreamEvent::Assistant(message), StreamEvent::Result(result)] = events.as_slice()
        else {
            panic!("{events:?}")
        };
        assert_eq!(
            message.message.content,
            vec![ContentBlock::Text {
                text: "partial".into()
            }]
        );
        assert_eq!(result.usage, Some(usage));
        assert_eq!(result.get_cost_usd(), None);
        assert_eq!(result.terminal_reason, Some(TerminalReason::EndTurn));
        let events = AgyStream::for_model("fx-model").finish(StopReason::Cancelled, None);
        assert!(
            matches!(&events[..], [StreamEvent::System(_), StreamEvent::Result(result)] if result.usage.is_none())
        );
    }
}
