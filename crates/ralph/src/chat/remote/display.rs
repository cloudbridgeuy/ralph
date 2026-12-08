use super::local::paint_reply;
use crate::chat::prompt::screen_columns;
use crate::chat::resize::{Resize, Watch};
use crate::highlight::{ThemeConfig, ThemeError};
use crate::signal::{self, Armed};
use crate::turn_sink::TerminalSink;
use ralph_core::turn_event::TurnSink;
use ralph_server::subprocess::OutputGate;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::Arc;
use std::thread::{self, JoinHandle};

#[derive(Default)]
pub(super) struct Shown {
    pub(super) resize: Arc<Resize>,
    resized: Arc<AtomicBool>,
    at_prompt: Arc<AtomicBool>,
    _winch: Option<Armed>,
}

pub(super) fn open(gate: &Arc<OutputGate>) -> Result<(Box<dyn TurnSink>, Shown), ThemeError> {
    let resized = Arc::default();
    let shown = Shown {
        _winch: signal::arm_resize(&resized),
        resized,
        ..Shown::default()
    };
    let theme = ThemeConfig::from_config_and_env();
    let sink = TerminalSink::new(Some(Arc::clone(gate)), &theme, screen_columns)?
        .with_reply_width(shown.resize.clone());
    Ok((Box::new(sink), shown))
}

impl Shown {
    pub(super) fn at_prompt<T>(&self, read: impl FnOnce() -> T) -> T {
        self.at_prompt.store(true, Ordering::SeqCst);
        if self.resize.take_pending() {
            self.resized.store(true, Ordering::SeqCst);
        }
        let out = read();
        self.at_prompt.store(false, Ordering::SeqCst);
        out
    }

    pub(super) fn redraw(&self, store: PathBuf, color: bool, sink: SyncSender<String>) -> Redraw {
        let done = Arc::new(AtomicBool::new(false));
        let (stop, state) = (Arc::clone(&done), Arc::clone(&self.resize));
        let (resized, at_prompt) = (Arc::clone(&self.resized), Arc::clone(&self.at_prompt));
        let watch = thread::spawn(move || {
            paint_reply(color, &store, |display| {
                let watch = Watch {
                    resized: &resized,
                    done: &stop,
                    at_prompt: &at_prompt,
                    state: &state,
                    store: &store,
                    display,
                    sink,
                };
                watch.run();
            });
        });
        Redraw {
            done,
            watch: Some(watch),
        }
    }
}

pub(super) struct Redraw {
    done: Arc<AtomicBool>,
    watch: Option<JoinHandle<()>>,
}

impl Drop for Redraw {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
        if let Some(watch) = self.watch.take() {
            watch.join().ok();
        }
    }
}
