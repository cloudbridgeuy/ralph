use super::RemoteSession;
use crate::chat::prompt::screen_columns;
use crate::chat::route::stage_shown;
use crate::highlight::ThemeConfig;
use crate::markdown::{MarkdownTheme, Palette};
use ralph_core::chat_stage::{StageCommand, STAGE_USAGE};
use ralph_server::chat::serve_proto::{ClientMsg, ServerMsg, StageForm, StageReply};
use std::error::Error;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum StageAsk {
    Frame(StageForm),
    Usage,
    NotServed,
}

pub(super) fn stage_ask(command: &StageCommand) -> StageAsk {
    match command {
        StageCommand::Show => StageAsk::Frame(StageForm::View),
        StageCommand::Raw => StageAsk::Frame(StageForm::Raw),
        StageCommand::Usage => StageAsk::Usage,
        StageCommand::Add(_) | StageCommand::Done(_) | StageCommand::Edit { .. } => {
            StageAsk::NotServed
        }
    }
}

pub(super) struct Paint {
    pub(super) palette: Palette,
    pub(super) color: bool,
}

impl Paint {
    fn detect(stdout_is_tty: bool) -> Self {
        let theme = ThemeConfig::from_config_and_env();
        Self {
            palette: MarkdownTheme::from_config(Some(&theme)).palette,
            color: stdout_is_tty && std::env::var_os("NO_COLOR").is_none(),
        }
    }
}

fn shown(reply: StageReply, width: usize, paint: &Paint) -> String {
    match reply {
        StageReply::View { view } => stage_shown(view, width, &paint.palette, paint.color),
        StageReply::Raw { turn_text } => turn_text,
    }
}

impl RemoteSession {
    pub(super) fn stage(
        &self,
        command: &StageCommand,
        line: &str,
        width: usize,
        paint: &Paint,
    ) -> Result<Option<String>, Box<dyn Error>> {
        let form = match stage_ask(command) {
            StageAsk::Frame(form) => form,
            StageAsk::Usage => return Ok(Some(STAGE_USAGE.to_string())),
            StageAsk::NotServed => {
                return Ok(Some(format!(
                    "{} is not served over --connect",
                    line.trim()
                )))
            }
        };
        let thread = self.attached.borrow().clone();
        let Some(reply) = self.ask(&ClientMsg::Stage { thread, form })? else {
            return Ok(None);
        };
        match reply {
            ServerMsg::Stage { reply } => Ok(Some(shown(reply, width, paint))),
            ServerMsg::Error { message } => Ok(Some(message)),
            _ => Err("ralph serve did not answer the stage request".into()),
        }
    }
}

pub(super) fn run(
    remote: &RemoteSession,
    command: &StageCommand,
    line: &str,
) -> Result<Option<String>, Box<dyn Error>> {
    let paint = Paint::detect(remote.stdout_is_tty);
    remote.stage(command, line, screen_columns(), &paint)
}

#[cfg(test)]
mod tests;
