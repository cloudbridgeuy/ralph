use super::OpencodeHost;
use ralph_core::worker::Scope;

impl OpencodeHost {
    pub(super) fn mark_gone(&self, label: &str, how: &str) {
        if self.closed() {
            return;
        }
        let scope = Scope::Server(label.to_string());
        let reason = format!("{how}; see opencode-server.log");
        for session in self.sessions().values() {
            session.heartbeat.gone(&scope, &reason);
        }
    }

    pub(super) fn mark_exited(&self) {
        if self.closed() {
            return;
        }
        let reason = "the opencode server did not restart; see opencode-server.log";
        for session in self.sessions().values() {
            session.heartbeat.gone(&Scope::Worker, reason);
        }
    }
}
