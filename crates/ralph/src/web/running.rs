use super::{Prepared, Tailnet};
use ralph_api::{serve, ApiError, Token};
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

type Job = Box<dyn FnOnce() -> Result<(), ApiError> + Send>;
type Loop = JoinHandle<Result<(), ApiError>>;

pub(super) struct Running {
    pub(super) access: ralph_core::chat_status::WebAccess,
    pub(super) store: PathBuf,
    pub(super) bound: SocketAddr,
    pub(super) token: Token,
    pub(super) tailnet: Option<Tailnet>,
    stop: Arc<AtomicBool>,
    loops: Vec<Loop>,
}

struct StopOnExit(Arc<AtomicBool>);

impl Drop for StopOnExit {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Running {
    pub(super) fn start(prepared: Prepared) -> io::Result<Self> {
        let Prepared {
            access,
            servers,
            bound,
            config,
            token,
            tailnet,
        } = prepared;
        let stop = Arc::new(AtomicBool::new(false));
        let store = config.store.clone();
        let config = Arc::new(config);
        let jobs = servers.into_iter().map(|server| {
            let config = Arc::clone(&config);
            let token = token.clone();
            let stop = Arc::clone(&stop);
            Box::new(move || serve(server, &config, &token, &|| stop.load(Ordering::SeqCst))) as Job
        });
        let loops = spawn_all(jobs, &stop, |job| thread::Builder::new().spawn(job))?;
        Ok(Self {
            access,
            store,
            bound,
            token,
            tailnet,
            stop,
            loops,
        })
    }

    pub(super) fn failed(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    pub(super) fn wait(&mut self) -> Result<(), ApiError> {
        while !self.stop.load(Ordering::SeqCst) && !crate::signal::is_terminated() {
            thread::sleep(Duration::from_millis(100));
        }
        self.stop_and_join()
    }

    fn stop_and_join(&mut self) -> Result<(), ApiError> {
        self.stop.store(true, Ordering::SeqCst);
        let mut result = Ok(());
        for handle in self.loops.drain(..) {
            let joined = handle
                .join()
                .unwrap_or_else(|_| Err(ApiError::Recv("a server thread panicked".to_string())));
            if result.is_ok() {
                result = joined;
            }
        }
        result
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.stop_and_join();
    }
}

fn spawn_all(
    jobs: impl IntoIterator<Item = Job>,
    stop: &Arc<AtomicBool>,
    mut spawn: impl FnMut(Job) -> io::Result<Loop>,
) -> io::Result<Vec<Loop>> {
    let mut loops: Vec<Loop> = Vec::new();
    for job in jobs {
        let guard = StopOnExit(Arc::clone(stop));
        let wrapped: Job = Box::new(move || {
            let _guard = guard;
            job()
        });
        match spawn(wrapped) {
            Ok(handle) => loops.push(handle),
            Err(error) => {
                stop.store(true, Ordering::SeqCst);
                for handle in loops {
                    let _ = handle.join();
                }
                return Err(error);
            }
        }
    }
    Ok(loops)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn failed_web_loop_stops_siblings() {
        for panic in [false, true] {
            let stop = Arc::new(AtomicBool::new(false));
            let sibling_stop = Arc::clone(&stop);
            let (done, received) = mpsc::channel();
            let jobs: Vec<Job> = vec![
                Box::new(move || {
                    while !sibling_stop.load(Ordering::SeqCst) {
                        thread::sleep(Duration::from_millis(1));
                    }
                    done.send(()).unwrap();
                    Ok(())
                }),
                Box::new(move || {
                    if panic {
                        panic!("injected failure");
                    }
                    Err(ApiError::Recv("injected failure".to_string()))
                }),
            ];
            let loops = spawn_all(jobs, &stop, |job| thread::Builder::new().spawn(job)).unwrap();
            let stopped = received.recv_timeout(Duration::from_secs(2));
            stop.store(true, Ordering::SeqCst);
            for handle in loops {
                let _ = handle.join();
            }
            assert!(stopped.is_ok());
        }
    }

    #[test]
    fn failed_spawn_joins_started_loops() {
        let stop = Arc::new(AtomicBool::new(false));
        let sibling_stop = Arc::clone(&stop);
        let (done, received) = mpsc::channel();
        let jobs: Vec<Job> = vec![
            Box::new(move || {
                while !sibling_stop.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(1));
                }
                done.send(()).unwrap();
                Ok(())
            }),
            Box::new(|| Ok(())),
        ];
        let mut calls = 0;
        let result = spawn_all(jobs, &stop, |job| {
            calls += 1;
            if calls == 2 {
                Err(io::Error::other("injected failure"))
            } else {
                thread::Builder::new().spawn(job)
            }
        });
        assert!(result.is_err());
        assert!(received.try_recv().is_ok());
    }
}
