use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::execute;
use ratatui::{DefaultTerminal, Frame};
use std::io;

fn init() -> io::Result<DefaultTerminal> {
    let terminal = ratatui::try_init()?;
    execute!(io::stdout(), EnableBracketedPaste)?;
    Ok(terminal)
}

fn restore() {
    let _ = execute!(io::stdout(), DisableBracketedPaste);
    ratatui::restore();
}

pub(super) struct Screen {
    terminal: Option<DefaultTerminal>,
}

impl Screen {
    pub(super) fn enter() -> io::Result<Self> {
        Ok(Self {
            terminal: Some(init()?),
        })
    }

    pub(super) fn draw(&mut self, paint: impl FnOnce(&mut Frame)) -> io::Result<()> {
        match &mut self.terminal {
            Some(terminal) => terminal.draw(paint).map(drop),
            None => Ok(()),
        }
    }

    pub(super) fn suspend<T>(&mut self, run: impl FnOnce() -> T) -> io::Result<T> {
        self.terminal = None;
        restore();
        let out = run();
        self.terminal = Some(init()?);
        Ok(out)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        if self.terminal.take().is_some() {
            restore();
        }
    }
}
