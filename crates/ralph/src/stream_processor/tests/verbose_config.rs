//! VerboseToolsConfig tests for StreamProcessor.
//!
//! Tests the configuration of verbose tool output settings.

use crate::stream_processor::{StreamProcessor, VerboseToolsConfig};

#[test]
fn test_verbose_tools_config_new() {
    let config = VerboseToolsConfig::new();
    assert!(!config.is_verbose("Read"));
    assert!(!config.is_verbose("Bash"));
    assert!(!config.has_any());
}

#[test]
fn test_verbose_tools_config_all() {
    let config = VerboseToolsConfig::all();
    assert!(config.is_verbose("Read"));
    assert!(config.is_verbose("Bash"));
    assert!(config.is_verbose("AnyTool"));
    assert!(config.has_any());
}

#[test]
fn test_stream_processor_default_no_verbose_tools() {
    let processor = StreamProcessor::new();
    assert!(!processor.is_tool_verbose("Read"));
    assert!(!processor.is_tool_verbose("Bash"));
    assert!(!processor.verbose_tools_config().has_any());
}
