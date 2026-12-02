use crate::chat::fork::{open_fork, read_meta, Fork};
use crate::chat::memory::{Answer, Reach, Store};
use crate::history_log;
use ralph_core::chat_memory::{resolve_scope, CallContext, CallSource, MemoryCall};
use ralph_core::chat_thread::{
    fork_check, resolve, unknown_thread_line, Accepts, FindError, RowState, Scope, ThreadId,
    ThreadRef, THREADS_DIR, THREAD_FILE,
};
use ralph_core::chat_thread_id::ThreadRow;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub struct Memory {
    own: Store,
    fork: Option<Fork>,
}

impl Memory {
    pub fn open(dir: &Path) -> Result<Memory, String> {
        Ok(Memory {
            own: Store::new(dir.to_path_buf()),
            fork: open_fork(dir)?,
        })
    }

    pub fn call(&self, call: &MemoryCall, source: CallSource) -> Result<Answer, String> {
        let started = Instant::now();
        let resolved_call = self.resolve_named(call);
        let (call_for_log, result) = match resolved_call {
            Ok(ref resolved) => (resolved, self.dispatch(resolved)),
            Err(err) => (call, Err(err)),
        };
        let resolved = MemoryCall {
            scope: resolve_scope(
                &call_for_log.scope,
                self.fork.as_ref().map(|fork| &fork.name),
            ),
            tool: call_for_log.tool.clone(),
        };
        history_log::record_call(
            self.dir(),
            &resolved,
            &result.clone().map(|answer| answer.text),
            CallContext {
                source,
                took: started.elapsed(),
                metrics: result
                    .as_ref()
                    .map(|answer| answer.facts.clone())
                    .unwrap_or_default(),
            },
        );
        result
    }

    fn resolve_named(&self, call: &MemoryCall) -> Result<MemoryCall, String> {
        let Scope::Named(typed) = &call.scope else {
            return Ok(call.clone());
        };
        let main = self.fork.as_ref().map_or(&self.own, |fork| &fork.main);
        let id = find(main.dir(), typed, Accepts::ANY).map_err(|e| e.to_string())?;
        Ok(MemoryCall {
            scope: Scope::Thread(id),
            tool: call.tool.clone(),
        })
    }

    fn dispatch(&self, call: &MemoryCall) -> Result<Answer, String> {
        let own = |label| self.own.call(&call.tool, Reach { limit: None, label });
        match (&call.scope, &self.fork) {
            (Scope::Own | Scope::Main, None) => own(None),
            (Scope::Own, Some(fork)) => own(Some(&fork.name)),
            (Scope::Thread(name), Some(fork)) if *name == fork.name => own(Some(name)),
            (Scope::Main, Some(fork)) => {
                fork_check(&call.tool, fork.meta.base)?;
                let reach = Reach {
                    limit: Some(fork.meta.base),
                    label: None,
                };
                fork.main.call(&call.tool, reach)
            }
            (Scope::Thread(name), fork) => {
                let main = fork.as_ref().map_or(&self.own, |fork| &fork.main);
                let dir = thread_dir(main.dir(), name);
                if !dir.join(THREAD_FILE).is_file() {
                    return Err(unknown_thread_line(name));
                }
                let reach = Reach {
                    limit: None,
                    label: Some(name),
                };
                Store::new(dir).call(&call.tool, reach)
            }
            (Scope::Named(typed), _) => Err(FindError::Unknown(typed.clone()).to_string()),
        }
    }

    pub fn dir(&self) -> &Path {
        self.own.dir()
    }
}

pub fn thread_dir(main: &Path, name: &ThreadId) -> PathBuf {
    main.join(THREADS_DIR).join(name.as_str())
}

pub fn rows(main: &Path) -> Vec<ThreadRow> {
    let Ok(entries) = fs::read_dir(main.join(THREADS_DIR)) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| ThreadId::parse(entry.ok()?.file_name().to_str()?).ok())
        .filter_map(|id| {
            let meta = read_meta(&thread_dir(main, &id)).ok()?;
            let state = match (&meta.merged, &meta.parked) {
                (Some(_), _) => RowState::Merged,
                (None, Some(_)) => RowState::Parked,
                (None, None) => RowState::Open,
            };
            Some(ThreadRow {
                label: meta.label(&id),
                id,
                state,
            })
        })
        .collect()
}

pub fn find(main: &Path, typed: &ThreadRef, accepts: Accepts) -> Result<ThreadId, FindError> {
    resolve(typed, &rows(main), accepts)
}

#[cfg(test)]
mod history_tests;
