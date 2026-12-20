use super::local::colored;
use super::RemoteSession;
use crate::chat::prompt::screen_columns;
use crate::chat::route::stage_shown;
use crate::highlight::ThemeConfig;
use crate::markdown::{MarkdownTheme, Palette};
use ralph_core::chat_stage::{StageCommand, STAGE_USAGE};
use ralph_server::chat::serve_proto::{ClientMsg, ServerMsg, StageForm, StageReply};
use std::error::Error;

pub(in crate::chat) fn stage_ask(command: &StageCommand) -> Option<StageForm> {
    match command {
        StageCommand::Show => Some(StageForm::View),
        StageCommand::Raw => Some(StageForm::Raw),
        StageCommand::Usage
        | StageCommand::Add(_)
        | StageCommand::Done(_)
        | StageCommand::Edit { .. } => None,
    }
}

pub(super) struct Paint {
    pub(super) palette: Palette,
    pub(super) color: bool,
}

impl Paint {
    pub(super) fn detect(stdout_is_tty: bool) -> Self {
        let theme = ThemeConfig::from_config_and_env();
        Self {
            palette: MarkdownTheme::from_config(Some(&theme)).palette,
            color: colored(stdout_is_tty),
        }
    }
}

pub(super) fn shown(reply: StageReply, width: usize, paint: &Paint) -> String {
    match reply {
        StageReply::View { view } => stage_shown(view, width, &paint.palette, paint.color),
        StageReply::Raw { turn_text } => turn_text,
    }
}

impl RemoteSession {
    pub(super) fn stage(
        &self,
        command: &StageCommand,
        width: usize,
        paint: &Paint,
    ) -> Result<Option<String>, Box<dyn Error>> {
        let Some(form) = stage_ask(command) else {
            return Ok(Some(STAGE_USAGE.to_string()));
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
) -> Result<Option<String>, Box<dyn Error>> {
    let paint = Paint::detect(remote.stdout_is_tty);
    remote.stage(command, screen_columns(), &paint)
}

#[cfg(test)]
mod tests;
