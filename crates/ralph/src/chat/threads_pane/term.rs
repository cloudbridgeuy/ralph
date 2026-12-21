use ratatui::{DefaultTerminal, Frame};
use std::io;

pub(super) struct Screen {
    terminal: Option<DefaultTerminal>,
}

impl Screen {
    pub(super) fn enter() -> io::Result<Self> {
        Ok(Self {
            terminal: Some(ratatui::try_init()?),
        })
    }

    pub(super) fn draw(&mut self, paint: impl FnOnce(&mut Frame<'_>)) -> io::Result<()> {
        match &mut self.terminal {
            Some(terminal) => terminal.draw(paint).map(drop),
            None => Ok(()),
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        if self.terminal.take().is_some() {
            ratatui::restore();
        }
    }
}
