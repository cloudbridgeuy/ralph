//! Cost and usage extraction from result events.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use super::events::{ModelTotals, ResultEvent, StreamEvent, Usage};
use super::types::{ModelName, TerminalReason};

/// Cost and usage statistics extracted from a result event.
///
/// Contains billing information and token usage metrics from Claude's final
/// result event. Used for tracking costs across iterations and sessions.
///
/// # Example
///
/// ```
/// use ralph_core::stream::{
///     extract_costs_from_events, ResultEvent, ResultSubtype, StreamEvent, Usage,
/// };
///
/// let events = vec![
///     StreamEvent::Result(ResultEvent {
///         subtype: Some(ResultSubtype::Success),
///         total_cost_usd: Some(0.226354),
///         cost_usd: None,
///         duration_ms: Some(40966),
///         duration_api_ms: None,
///         usage: Some(Usage {
///             input_tokens: 712,
///             output_tokens: 2971,
///             cache_read_input_tokens: Some(107476),
///             cache_creation_input_tokens: Some(12504),
///             ..Default::default()
///         }),
///         session_id: None,
///         num_turns: Some(3),
///         result: None,
///         terminal_reason: None,
///         model_usage: Default::default(),
///     }),
/// ];
///
/// let costs = extract_costs_from_events(&events);
/// assert!(costs.is_some());
/// let c = costs.unwrap();
/// assert_eq!(c.cost_usd, Some(0.226354));
/// assert_eq!(c.duration_ms, Some(40966));
/// assert!(c.usage.is_some());
/// let usage = c.usage.unwrap();
/// assert_eq!(usage.input_tokens, 712);
/// assert_eq!(usage.output_tokens, 2971);
/// ```
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct IterationCosts {
    /// Total cost in USD for this iteration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,

    /// Duration of the iteration in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,

    /// Token usage statistics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_reason: Option<TerminalReason>,

    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_usage: BTreeMap<ModelName, ModelTotals>,
}

impl IterationCosts {
    /// Create a new empty costs struct.
    pub fn new() -> Self {
        Self::default()
    }
}

impl ResultEvent {
    /// Extract cost and usage statistics from this result event.
    ///
    /// Creates an [`IterationCosts`] struct from the result event fields.
    /// The cost is extracted using [`ResultEvent::get_cost_usd`] which
    /// handles both `total_cost_usd` and `cost_usd` field names.
    ///
    /// # Returns
    ///
    /// An [`IterationCosts`] populated with cost, duration, and usage data
    /// from this result event.
    ///
    /// # Example
    ///
    /// ```
    /// use ralph_core::stream::{ResultEvent, ResultSubtype, Usage};
    ///
    /// let event = ResultEvent {
    ///     subtype: Some(ResultSubtype::Success),
    ///     total_cost_usd: Some(0.15),
    ///     cost_usd: None,
    ///     duration_ms: Some(30000),
    ///     duration_api_ms: None,
    ///     usage: Some(Usage {
    ///         input_tokens: 500,
    ///         output_tokens: 1500,
    ///         cache_read_input_tokens: Some(10000),
    ///         cache_creation_input_tokens: None,
    ///         ..Default::default()
    ///     }),
    ///     session_id: None,
    ///     num_turns: None,
    ///     result: None,
    ///     terminal_reason: None,
    ///     model_usage: Default::default(),
    /// };
    ///
    /// let costs = event.extract_costs();
    /// assert_eq!(costs.cost_usd, Some(0.15));
    /// assert_eq!(costs.duration_ms, Some(30000));
    /// assert!(costs.usage.is_some());
    /// let usage = costs.usage.unwrap();
    /// assert_eq!(usage.input_tokens, 500);
    /// assert_eq!(usage.output_tokens, 1500);
    /// ```
    pub fn extract_costs(&self) -> IterationCosts {
        IterationCosts {
            cost_usd: self.get_cost_usd(),
            duration_ms: self.duration_ms,
            usage: self.usage.clone(),
            context_tokens: None,
            terminal_reason: self.terminal_reason.clone(),
            model_usage: self.model_usage.clone(),
        }
    }
}

/// Extract costs and usage from a slice of stream events.
///
/// Searches for the first result event and extracts cost/usage data from it.
/// Returns `None` if no result event is found.
///
/// # Arguments
///
/// * `events` - A slice of stream events to search
///
/// # Returns
///
/// `Some(IterationCosts)` if a result event was found, `None` otherwise.
///
/// # Example
///
/// ```
/// use ralph_core::stream::{
///     extract_costs_from_events, AssistantEvent, AssistantMessage, ContentBlock, MessageId,
///     ResultEvent, ResultSubtype, StreamEvent, Usage,
/// };
///
/// let events = vec![
///     StreamEvent::Assistant(AssistantEvent {
///         message: AssistantMessage {
///             id: MessageId::parse("msg_01"),
///             content: vec![ContentBlock::Text { text: "Hello!".to_string() }],
///             model: None,
///             stop_reason: None,
///             usage: None,
///         },
///     }),
///     StreamEvent::Result(ResultEvent {
///         subtype: Some(ResultSubtype::Success),
///         total_cost_usd: Some(0.05),
///         cost_usd: None,
///         duration_ms: Some(5000),
///         duration_api_ms: None,
///         usage: Some(Usage {
///             input_tokens: 100,
///             output_tokens: 200,
///             cache_read_input_tokens: None,
///             cache_creation_input_tokens: None,
///             ..Default::default()
///         }),
///         session_id: None,
///         num_turns: None,
///         result: None,
///         terminal_reason: None,
///         model_usage: Default::default(),
///     }),
/// ];
///
/// let costs = extract_costs_from_events(&events);
/// assert!(costs.is_some());
/// let c = costs.unwrap();
/// assert_eq!(c.cost_usd, Some(0.05));
/// assert_eq!(c.duration_ms, Some(5000));
/// ```
pub fn extract_costs_from_events(events: &[StreamEvent]) -> Option<IterationCosts> {
    let context_tokens = context_tokens_from_events(events);
    events.iter().find_map(|event| {
        if let StreamEvent::Result(res) = event {
            return Some(IterationCosts {
                context_tokens,
                ..res.extract_costs()
            });
        }
        None
    })
}

fn context_tokens_from_events(events: &[StreamEvent]) -> Option<u64> {
    events.iter().rev().find_map(|event| match event {
        StreamEvent::Assistant(assistant) => {
            assistant.message.usage.as_ref().map(Usage::context_tokens)
        }
        _ => None,
    })
}

/// Extract costs and usage from a slice of stream events, returning default if not found.
///
/// Similar to [`extract_costs_from_events`], but returns a default (empty)
/// [`IterationCosts`] instead of `None` when no result event is found.
/// This is useful when you want to proceed with default values.
///
/// # Arguments
///
/// * `events` - A slice of stream events to search
///
/// # Returns
///
/// An [`IterationCosts`] populated from the result event, or a default empty struct.
///
/// # Example
///
/// ```
/// use ralph_core::stream::{
///     extract_costs_from_events_or_default, StreamEvent, AssistantEvent,
///     AssistantMessage, ContentBlock, IterationCosts,
/// };
///
/// // No result event present - returns default
/// let events = vec![
///     StreamEvent::Assistant(AssistantEvent {
///         message: AssistantMessage {
///             id: None,
///             content: vec![ContentBlock::Text { text: "Hello!".to_string() }],
///             model: None,
///             stop_reason: None,
///             usage: None,
///         },
///     }),
/// ];
///
/// let costs = extract_costs_from_events_or_default(&events);
/// assert_eq!(costs, IterationCosts::default());
/// assert_eq!(costs.cost_usd, None);
/// assert_eq!(costs.duration_ms, None);
/// assert!(costs.usage.is_none());
/// ```
pub fn extract_costs_from_events_or_default(events: &[StreamEvent]) -> IterationCosts {
    extract_costs_from_events(events).unwrap_or_else(|| IterationCosts {
        context_tokens: context_tokens_from_events(events),
        ..IterationCosts::default()
    })
}
