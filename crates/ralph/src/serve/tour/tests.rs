use super::super::clients::Writer;
use super::*;
use ralph_core::serve_event_log::PingToken;
use ralph_core::serve_supervisor::Supervisor;
use ralph_server::chat::serve_proto::{encode_frame, ClientMsg};
use ralph_server::chat::serve_stream::ServeStream;
use std::io::{BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const USAGE: &str = "claude · test-model · 100 in · 20 out · no price";
const DEADLINE: Duration = Duration::from_secs(10);

struct Frames {
    host: Arc<Host>,
    stop_at: Option<&'static str>,
    text: String,
}

impl Write for Frames {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.text.push_str(&String::from_utf8_lossy(buf));
        if self.stop_at.is_some_and(|kind| self.text.contains(kind)) {
            shut_down(&self.host);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Stage {
    _dir: tempfile::TempDir,
    host: Arc<Host>,
    frames: Arc<Mutex<Frames>>,
    client: UnixStream,
    server: UnixStream,
}

impl Stage {
    fn new(stop_at: Option<&'static str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(Host::over(dir.path().to_path_buf(), Supervisor::start().0));
        let (server, client) = UnixStream::pair().unwrap();
        let frames = Arc::new(Mutex::new(Frames {
            host: Arc::clone(&host),
            stop_at,
            text: String::new(),
        }));
        Self {
            _dir: dir,
            host,
            frames,
            client,
            server,
        }
    }

    fn run(
        &self,
        prepare: impl FnOnce() -> Result<(), String> + Send,
        write: impl FnOnce(&CancelToken) -> Result<Story, TourError> + Send,
    ) -> (ServerMsg, usize) {
        let mut reader = BufReader::new(ServeStream::from(self.server.try_clone().unwrap()));
        let writer: Writer = self.frames.clone();
        let mut wire = Wire {
            id: 7,
            reader: &mut reader,
            writer: &writer,
            timeout: DEADLINE,
        };
        let mut launches = 0;
        let ending = staged(
            &self.host,
            &mut wire,
            |_| {
                prepare()?;
                let identity = Identity {
                    harness: "claude",
                    model: "test-model".into(),
                    tools: false,
                };
                Ok((identity, ()))
            },
            |(), cancel, usage| {
                launches += 1;
                let written = write(cancel);
                *usage = Some(USAGE.into());
                written
            },
        )
        .unwrap();
        (ending, launches)
    }

    fn send(&self, messages: &[ClientMsg]) {
        let text: String = messages.iter().map(|msg| encode_frame(8, msg)).collect();
        (&self.client).write_all(text.as_bytes()).unwrap();
    }

    fn polled(&self) {
        self.send(&[ClientMsg::Ping {
            token: PingToken(1),
        }]);
        self.wait_for_pong(1);
    }

    fn wait_for_pong(&self, token: u64) {
        let pong = encode_frame(
            8,
            &ServerMsg::Pong {
                token: PingToken(token),
            },
        );
        wait_until(|| self.frames.lock().unwrap().text.contains(pong.trim_end()));
    }
}

fn shut_down(host: &Host) {
    host.stop.store(true, Ordering::SeqCst);
}

fn wait_until(ready: impl Fn() -> bool) {
    let end = Instant::now() + DEADLINE;
    while !ready() {
        assert!(Instant::now() < end, "the awaited step never came");
        thread::yield_now();
    }
}

fn story() -> Result<Story, TourError> {
    Ok(Story {
        bundle: "the story".into(),
        notices: vec!["a notice".into()],
    })
}

fn broken() -> Result<Story, TourError> {
    Err(TourError::Failed("the writer stopped".into()))
}

fn ending(reply: &ServerMsg) -> TourEnding {
    match reply {
        ServerMsg::TourStopped(ending) => ending.clone(),
        other => panic!("not stopped: {}", encode_frame(7, other)),
    }
}

fn assert_delivered(stage: &Stage, reply: &ServerMsg) {
    match reply {
        ServerMsg::TourDone { usage, notices } => {
            assert_eq!((usage.as_str(), notices.len()), (USAGE, 1));
        }
        other => panic!("not delivered: {}", encode_frame(7, other)),
    }
    assert!(stage.frames.lock().unwrap().text.contains("the story"));
}

fn cancelled_after_writer() -> TourEnding {
    TourEnding::CancelledAfterWriter {
        usage: USAGE.into(),
    }
}

#[test]
fn a_shutdown_while_preparing_never_launches_the_writer() {
    for prepared in [Ok(()), Err("the ticket tool stopped".to_owned())] {
        let stage = Stage::new(None);
        let label = format!("{prepared:?}");
        let (reply, launches) = stage.run(
            || {
                stage.polled();
                shut_down(&stage.host);
                prepared
            },
            |_| broken(),
        );
        assert_eq!(ending(&reply), TourEnding::CancelledBeforeWriter, "{label}");
        assert_eq!(launches, 0, "{label}");
    }
}

#[test]
fn a_shutdown_between_preparing_and_launch_never_launches_the_writer() {
    let stage = Stage::new(Some("tour_started"));
    let (reply, launches) = stage.run(|| Ok(()), |_| story());
    assert_eq!(launches, 0);
    assert_eq!(ending(&reply), TourEnding::CancelledBeforeWriter);
}

#[test]
fn a_writer_that_fails_before_the_shutdown_is_noticed_is_cancelled_with_its_usage() {
    let stage = Stage::new(None);
    let (reply, launches) = stage.run(
        || Ok(()),
        |_| {
            stage.polled();
            shut_down(&stage.host);
            broken()
        },
    );
    assert_eq!(ending(&reply), cancelled_after_writer());
    assert_eq!(launches, 1);
}

#[test]
fn a_writer_that_fails_after_the_shutdown_is_noticed_is_cancelled_with_its_usage() {
    let stage = Stage::new(None);
    let (reply, _) = stage.run(
        || Ok(()),
        |cancel| {
            shut_down(&stage.host);
            wait_until(|| cancel.is_cancelled());
            broken()
        },
    );
    assert_eq!(ending(&reply), cancelled_after_writer());
}

#[test]
fn a_story_finished_before_the_shutdown_is_noticed_is_delivered() {
    let stage = Stage::new(None);
    let (reply, _) = stage.run(
        || Ok(()),
        |_| {
            stage.polled();
            shut_down(&stage.host);
            story()
        },
    );
    assert_delivered(&stage, &reply);
}

#[test]
fn a_story_finished_after_the_shutdown_is_noticed_is_delivered() {
    let stage = Stage::new(None);
    let (reply, _) = stage.run(
        || Ok(()),
        |cancel| {
            shut_down(&stage.host);
            wait_until(|| cancel.is_cancelled());
            story()
        },
    );
    assert_delivered(&stage, &reply);
}

#[test]
fn a_writer_failure_without_a_shutdown_stays_failed() {
    let stage = Stage::new(None);
    let (reply, _) = stage.run(|| Ok(()), |_| broken());
    let TourEnding::Failed { message, usage } = ending(&reply) else {
        panic!("not failed: {}", encode_frame(7, &reply));
    };
    assert!(message.contains("the writer stopped"), "{message}");
    assert!(message.contains("A charge may apply"), "{message}");
    assert_eq!(usage.as_deref(), Some(USAGE));
}

#[test]
fn a_client_cancel_or_loss_drops_even_a_finished_story() {
    type Leave = fn(&Stage);
    let leaves: [Leave; 2] = [
        |stage| stage.send(&[ClientMsg::HoldEnd]),
        |stage| stage.client.shutdown(std::net::Shutdown::Both).unwrap(),
    ];
    for leave in leaves {
        let stage = Stage::new(None);
        let (reply, _) = stage.run(
            || Ok(()),
            |cancel| {
                leave(&stage);
                wait_until(|| cancel.is_cancelled());
                story()
            },
        );
        assert_eq!(ending(&reply), cancelled_after_writer());
    }
}

#[test]
fn a_client_cancel_while_preparing_never_launches_the_writer() {
    let stage = Stage::new(None);
    let (reply, launches) = stage.run(
        || {
            stage.send(&[
                ClientMsg::Ping {
                    token: PingToken(1),
                },
                ClientMsg::HoldEnd,
            ]);
            stage.wait_for_pong(1);
            Ok(())
        },
        |_| story(),
    );
    assert_eq!(ending(&reply), TourEnding::CancelledBeforeWriter);
    assert_eq!(launches, 0);
}

#[test]
fn a_client_cancel_after_a_shutdown_still_drops_the_story() {
    let stage = Stage::new(None);
    let (reply, _) = stage.run(
        || Ok(()),
        |cancel| {
            shut_down(&stage.host);
            wait_until(|| cancel.is_cancelled());
            stage.send(&[
                ClientMsg::Ping {
                    token: PingToken(2),
                },
                ClientMsg::HoldEnd,
            ]);
            stage.wait_for_pong(2);
            story()
        },
    );
    assert_eq!(ending(&reply), cancelled_after_writer());
}
