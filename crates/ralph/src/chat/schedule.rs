use crate::ansi::{CLEAR_EOL, CR};
use crate::chat::editor::open_in_editor;
use crate::chat::terminal::{poll_input, read_input, Input, POLL_MS};
use crate::signal;
use crate::warn::print_above_prompt;
use ralph_core::cancel::CancelToken;
use ralph_server::chat::ask::Ask;
use ralph_server::chat::schedule::approve_proposed as approve;
use ralph_server::chat::session::{Emit, Event};
use ralph_server::schedule_store::ScheduleStore;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::sync::mpsc::sync_channel;
use std::sync::Arc;
use std::time::Duration;

const NOTICE_ROWS: usize = 256;

fn read_answer(mut idle: impl FnMut()) -> Option<String> {
    let cancel = CancelToken::default();
    let _armed = signal::arm(&cancel);
    loop {
        if signal::is_terminated() || cancel.is_cancelled() {
            return None;
        }
        match poll_input(POLL_MS) {
            Input::Closed => return None,
            Input::Idle => idle(),
            Input::Ready => {
                let bytes = read_input();
                return (!bytes.is_empty()).then(|| String::from_utf8_lossy(&bytes).into_owned());
            }
        }
    }
}

pub(super) struct Keyboard<'a> {
    pub editor: &'a [String],
}

fn plain_answer(prompt: &str) -> Option<String> {
    let mut out = io::stdout();
    say_raw(&mut out, prompt);
    let line = read_answer(|| {});
    if line.is_none() {
        say_raw(&mut out, "\n");
    }
    line
}

impl Ask for Keyboard<'_> {
    fn answer(&mut self, prompt: &str) -> Option<String> {
        answer_below_notices(prompt)
    }

    fn edit(&mut self, path: &Path) -> io::Result<()> {
        open_in_editor(self.editor, path)
    }
}

pub(super) fn answer_below_notices(question: &str) -> Option<String> {
    let mut out = io::stdout();
    if !out.is_terminal() {
        return plain_answer(question);
    }
    let last_row = question.rsplit('\n').next().unwrap_or(question);
    let (sink, notices) = sync_channel::<String>(NOTICE_ROWS);
    print_above_prompt(Some(sink));
    say_raw(&mut out, question);
    let line = read_answer(|| {
        let rows: String = notices.try_iter().map(|row| row + "\n").collect();
        if !rows.is_empty() {
            discard_typed_input();
            say_raw(
                &mut io::stdout(),
                &format!("{CR}{CLEAR_EOL}{rows}{last_row}"),
            );
        }
    });
    print_above_prompt(None);
    if line.is_none() {
        say_raw(&mut out, "\n");
    }
    for row in notices.try_iter() {
        say_raw(&mut out, &format!("{row}\n"));
    }
    line
}

pub(super) fn approve_proposed(store: &ScheduleStore, default_timeout: Duration) -> bool {
    let emit: Emit = Arc::new(|event| {
        if let Event::Notice(line) = event {
            println!("{line}");
        }
    });
    let mut keyboard = Keyboard { editor: &[] };
    approve(store, default_timeout, &mut keyboard, &emit)
}

fn discard_typed_input() {
    unsafe {
        libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH);
    }
}

fn say_raw(out: &mut impl Write, text: &str) {
    let _ = write!(out, "{text}");
    let _ = out.flush();
}
