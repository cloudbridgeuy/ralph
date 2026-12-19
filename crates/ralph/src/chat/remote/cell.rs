use super::local::{colored, paint, Role};
use super::{Flow, RemoteSession};
use crate::chat::cell;
use ralph_core::chat_cell::{bang, parse_cells, resolve_cell_limits, Bang, CellLimits};
use ralph_server::chat::turn::TurnOutcome;
use ralph_server::config::{CELL_OUTPUT_BYTES_ENV, CELL_OUTPUT_LIMIT_ENV};

fn has_shell_cell(text: &str) -> bool {
    !matches!(bang(text), Bang::Plain) || !parse_cells(text).is_empty()
}

impl RemoteSession {
    pub(super) fn prepare(&self, text: &str) -> Result<String, Flow> {
        if !has_shell_cell(text) {
            return Ok(text.to_string());
        }
        if let Some(sent) = self.prepared.borrow().clone() {
            return Ok(sent);
        }
        let limits = self.cell_limits().map_err(|message| {
            self.printer.line(&message);
            self.unsent(text)
        })?;
        let ran = cell::prepare(
            text,
            limits,
            &mut self.shell.borrow_mut(),
            colored(self.stdout_is_tty),
        );
        let prepared = ran.map_err(|outcome| self.stopped(outcome, text))?;
        if let Some(shown) = &prepared.shown {
            self.show_cell(shown);
        }
        self.prepared.replace(Some(prepared.sent.clone()));
        Ok(prepared.sent)
    }

    pub(super) fn run_shell(&self, line: &str) -> Flow {
        let color = colored(self.stdout_is_tty);
        let ran = cell::run_local(line, &mut self.shell.borrow_mut(), color);
        match ran {
            Ok(shown) => {
                self.show_cell(&shown);
                Flow::Continue
            }
            Err(outcome) => self.stopped(outcome, line),
        }
    }

    fn show_cell(&self, shown: &str) {
        paint(self, Role::Agent, None, |display| {
            let mut out = Vec::new();
            cell::show(&mut out, display, shown);
            self.printer.text(&String::from_utf8_lossy(&out));
        });
    }

    fn stopped(&self, outcome: TurnOutcome, text: &str) -> Flow {
        match outcome {
            TurnOutcome::Exit => Flow::Exit,
            _ => self.unsent(text),
        }
    }

    fn unsent(&self, text: &str) -> Flow {
        self.prefill.replace(Some(text.to_string()));
        Flow::Continue
    }

    fn cell_limits(&self) -> Result<CellLimits, String> {
        let chat = &self.config.chat;
        resolve_cell_limits(
            std::env::var(CELL_OUTPUT_LIMIT_ENV).ok().as_deref(),
            std::env::var(CELL_OUTPUT_BYTES_ENV).ok().as_deref(),
            chat.cell_output_limit,
            chat.cell_output_bytes,
        )
    }
}
