use crate::highlight::ThemeConfig;
use crate::stream_processor::VerboseToolsConfig;
use crate::turn_sink::TerminalSink;
use ralph_core::cancel::CancelToken;
use ralph_core::worker::ClaudeMode;
use ralph_server::invoke::{build_command, prompt_stdin, with_partial_messages};
use ralph_server::subprocess::{
    invoke_subprocess_with_spinner_config, Invocation, SpinnerSubprocessConfig,
    StreamingSubprocessResult, SubprocessError,
};
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct InvocationConfig {
    pub prompt: String,
    pub timeout_secs: u64,
    pub theme_config: ThemeConfig,
    pub verbose_tools: VerboseToolsConfig,
    pub permission_mode: ClaudeMode,
    pub config_dir: Option<PathBuf>,
    pub interrupt: CancelToken,
}

fn ask_command(config: &InvocationConfig, home: Option<&Path>, terminal: bool) -> Invocation {
    let command = build_command(config.permission_mode, config.config_dir.as_deref(), home);
    if terminal {
        with_partial_messages(command)
    } else {
        command
    }
}

pub fn invoke(config: InvocationConfig) -> Result<StreamingSubprocessResult, SubprocessError> {
    let terminal = io::stdout().is_terminal();
    let sink = Arc::new(
        TerminalSink::plain(&config.theme_config)
            .map_err(|error| SubprocessError::Theme(error.to_string()))?,
    );
    invoke_subprocess_with_spinner_config(&SpinnerSubprocessConfig {
        command: ask_command(&config, dirs::home_dir().as_deref(), terminal),
        timeout_secs: Some(config.timeout_secs),
        verbose_tools: config.verbose_tools,
        show_tools: terminal,
        terminated: crate::signal::is_terminated,
        sink,
        gate: None,
        interrupt: Some(config.interrupt),
        stdin: Some(prompt_stdin(&config.prompt)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ask_wants_partial_messages_only_on_a_terminal() {
        let config = InvocationConfig {
            prompt: "hi".into(),
            timeout_secs: 1,
            theme_config: ThemeConfig::default(),
            verbose_tools: VerboseToolsConfig::default(),
            permission_mode: ClaudeMode::Auto,
            config_dir: None,
            interrupt: CancelToken::default(),
        };
        let plain = build_command(ClaudeMode::Auto, None, None);
        assert_eq!(ask_command(&config, None, false), plain);
        let mut partial = plain;
        partial.args.push("--include-partial-messages".into());
        assert_eq!(ask_command(&config, None, true), partial);
    }
}
