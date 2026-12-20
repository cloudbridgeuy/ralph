use crate::wire::usage::{CacheTier, CacheWrite, Usage};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgyUsage {
    pub total: u64,
    pub input: u64,
    pub output: u64,
    pub read: Option<u64>,
    pub write: Option<u64>,
    pub thought: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgyReconciled {
    pub usage: Usage,
    pub inconsistent: bool,
}

pub fn agy_turn_usage(raw: &AgyUsage) -> Option<AgyReconciled> {
    let read = raw.read.unwrap_or(0);
    let write = raw.write.unwrap_or(0);
    let thought = raw.thought.unwrap_or(0);
    if raw.total == 0
        && raw.input == 0
        && raw.output == 0
        && read == 0
        && write == 0
        && thought == 0
    {
        return None;
    }
    let mut candidates = Vec::new();
    let inclusive_input = raw
        .input
        .checked_sub(read)
        .and_then(|n| n.checked_sub(write));
    for input in [inclusive_input, Some(raw.input)].into_iter().flatten() {
        for output in [
            (thought <= raw.output).then_some(raw.output),
            raw.output.checked_add(thought),
        ]
        .into_iter()
        .flatten()
        {
            let total = input
                .checked_add(read)
                .and_then(|n| n.checked_add(write))
                .and_then(|n| n.checked_add(output));
            if total == Some(raw.total) && !candidates.contains(&(input, output)) {
                candidates.push((input, output));
            }
        }
    }
    let (input, output, inconsistent) = match candidates.as_slice() {
        [(input, output)] => (*input, *output, false),
        many if many.contains(&(raw.input, raw.output)) => (raw.input, raw.output, false),
        _ => (raw.input, raw.output.max(thought), true),
    };
    Some(AgyReconciled {
        usage: Usage {
            input_uncached: input,
            cache_read: read,
            cache_writes: if write == 0 {
                vec![]
            } else {
                vec![CacheWrite {
                    tier: CacheTier::Unspecified,
                    tokens: write,
                }]
            },
            output,
            reasoning: raw.thought,
            other: vec![],
        },
        inconsistent,
    })
}

pub fn agy_meta_turn_usage(meta: &serde_json::Map<String, serde_json::Value>) -> Option<AgyUsage> {
    let usage = meta.get("antigravity")?.get("turnUsage")?;
    Some(AgyUsage {
        total: usage["totalTokens"].as_u64()?,
        input: usage["inputTokens"].as_u64()?,
        output: usage["outputTokens"].as_u64()?,
        read: usage["cachedReadTokens"].as_u64(),
        write: usage["cachedWriteTokens"].as_u64(),
        thought: usage["thoughtTokens"].as_u64(),
    })
}

pub fn agy_update_turn_usage(update: &serde_json::Value) -> Option<AgyUsage> {
    if update["sessionUpdate"].as_str() != Some("usage_update") {
        return None;
    }
    agy_meta_turn_usage(update.get("_meta")?.as_object()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::StreamEvent;
    use crate::worker::{agy_stream_events, AgyEvent, StopReason};

    #[test]
    fn agy_done_keeps_ambiguous_and_inconsistent_usage() {
        let ambiguous = AgyUsage {
            total: 130,
            input: 100,
            output: 20,
            read: Some(10),
            write: None,
            thought: Some(10),
        };
        let inconsistent = AgyUsage {
            total: 999,
            input: 100,
            output: 20,
            read: Some(30),
            write: Some(10),
            thought: Some(5),
        };
        let reconciled_ambiguous = agy_turn_usage(&ambiguous).expect("ambiguous must reconcile");
        assert!(!reconciled_ambiguous.inconsistent);
        let reconciled_inconsistent =
            agy_turn_usage(&inconsistent).expect("inconsistent must still record");
        assert!(reconciled_inconsistent.inconsistent);

        for (raw, expected_read, expected_write, expected_thought) in
            [(&ambiguous, 10, 0, 10), (&inconsistent, 30, 10, 5)]
        {
            let events = agy_stream_events(&AgyEvent::Done {
                stop_reason: StopReason::EndTurn,
                usage: Some(raw),
            });
            let [StreamEvent::Result(result)] = events.as_slice() else {
                panic!("{events:?}");
            };
            let usage = result
                .usage
                .as_ref()
                .expect("ambiguous or inconsistent agy usage must not be dropped");
            assert_eq!(usage.input_tokens, 100);
            assert_eq!(usage.output_tokens, 20);
            assert_eq!(usage.cache_read_input_tokens, Some(expected_read));
            assert_eq!(usage.cache_creation_input_tokens, Some(expected_write));
            assert_eq!(
                usage
                    .output_tokens_details
                    .as_ref()
                    .and_then(|d| d.thinking_tokens),
                Some(expected_thought)
            );
        }
    }
}
