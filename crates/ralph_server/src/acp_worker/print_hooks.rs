use crate::cursor_owner::write_file;
use crate::hook_bridge::{deliver, HookQueue, HookSocket};
use crate::permission_queue::{host_process_token, PermissionQueue};
use crate::wire::store::{default_runtime_root, ensure_store_root};
use crate::worker_events::Events;
use crate::worker_mcp::Inbox;
use ralph_core::chat_socket::{check_socket_path, StoreKey};
use ralph_core::worker::{
    add_bridge_hook, bridge_hook_command, cursor_sandbox_policy, hook_socket_name,
    remove_bridge_hook, PermissionAnswer, SpawnRequest, WritePaths, CURSOR_HOOKS_FILE,
    CURSOR_SANDBOX_FILE,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static SOCKET_SERIAL: AtomicU64 = AtomicU64::new(0);

pub(super) struct PrintHooks {
    queue: Arc<HookQueue>,
    hooks_file: PathBuf,
    created: bool,
    sandbox_file: Option<PathBuf>,
    _socket: HookSocket,
}

impl PrintHooks {
    pub(super) fn start(
        id: &str,
        request: &SpawnRequest,
        store: &Path,
        events: &Events,
        contained: Option<&WritePaths>,
    ) -> Result<Self, String> {
        let root = default_runtime_root().map_err(|e| format!("runtime root: {e}"))?;
        ensure_store_root(&root).map_err(|e| format!("{}: {e}", root.display()))?;
        let serial = SOCKET_SERIAL.fetch_add(1, Ordering::SeqCst);
        let path = root.join(hook_socket_name(
            &StoreKey::of(store),
            process::id(),
            serial,
        ));
        check_socket_path(&root, &path)?;
        let socket = HookSocket::bind(&path).map_err(|e| {
            format!(
                "could not bind the cursor hook socket {}: {e}",
                path.display()
            )
        })?;
        let queue = Arc::new(PermissionQueue::new(
            host_process_token(),
            id.to_string(),
            Inbox::new(request.inbox.clone()),
            Arc::clone(events),
        ));
        socket
            .serve(Arc::clone(&queue), request.scheduled)
            .map_err(|e| e.to_string())?;
        let hooks_file = request.worktree.join(CURSOR_HOOKS_FILE);
        let existing = fs::read_to_string(&hooks_file).ok();
        let command = bridge_hook_command(&request.exe, socket.path());
        write_file(
            &hooks_file,
            &add_bridge_hook(existing.as_deref(), &command, request.scheduled),
        )
        .map_err(|e| format!("could not write {}: {e}", hooks_file.display()))?;
        let mut hooks = Self {
            queue,
            hooks_file,
            created: existing.is_none(),
            sandbox_file: None,
            _socket: socket,
        };
        if let Some(paths) = contained {
            let file = request.worktree.join(CURSOR_SANDBOX_FILE);
            if file.exists() {
                return Err(format!(
                    "{} exists; a scheduled cursor worker needs its own sandbox policy there",
                    file.display()
                ));
            }
            write_file(&file, &cursor_sandbox_policy(paths))
                .map_err(|e| format!("could not write {}: {e}", file.display()))?;
            hooks.sandbox_file = Some(file);
        }
        Ok(hooks)
    }

    pub(super) fn answer(&self, answer: &PermissionAnswer) -> Result<(), String> {
        let (reply, option) = self
            .queue
            .take_answer(&answer.request_id, &answer.option_id)?;
        deliver(reply, option.option_id, &answer.request_id)
    }
}

impl Drop for PrintHooks {
    fn drop(&mut self) {
        drop(self.queue.drain());
        if let Some(file) = &self.sandbox_file {
            fs::remove_file(file).ok();
        }
        if self.created {
            fs::remove_file(&self.hooks_file).ok();
        } else if let Ok(text) = fs::read_to_string(&self.hooks_file) {
            write_file(&self.hooks_file, &remove_bridge_hook(&text)).ok();
        }
    }
}
