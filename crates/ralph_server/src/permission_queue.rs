use crate::warn::warn_if_err;
use crate::worker_events::{push_event, Events};
use crate::worker_mcp::Inbox;
use ralph_core::worker::WorkerId;
use ralph_core::worker::{
    hex_encode, match_option, no_option_message, pending_position, permission_alert_report,
    process_request_id, BlockedContent, PermissionOption, Unattended, WorkerEvent,
};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

struct Pending<R> {
    reply: R,
    content: BlockedContent,
}

static FALLBACK_NONCE: AtomicU64 = AtomicU64::new(1);

fn format_host_token(pid: u32, entropy: [u8; 8]) -> String {
    format!("{pid}-{}", hex_encode(&entropy))
}

pub(crate) fn host_process_token() -> String {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_err() {
        let fallback = (chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0) as u64)
            ^ FALLBACK_NONCE.fetch_add(1, Ordering::Relaxed);
        bytes = fallback.to_be_bytes();
    }
    format_host_token(std::process::id(), bytes)
}

fn post_denial(inbox: &Inbox, worker: &str, verdict: &Unattended, content: &BlockedContent) {
    let at = chrono::Utc::now();
    let report = WorkerId::parse(worker).map(|id| verdict.denial_report(&id, at, content));
    if let Some(report) = report.transpose() {
        warn_if_err(
            report
                .map_err(std::io::Error::other)
                .and_then(|report| inbox.post(&report, 0)),
            format!("posting the denial of worker {worker}"),
        );
    }
}

pub struct PermissionQueue<R> {
    process: String,
    events: Events,
    worker_id: String,
    inbox: Inbox,
    queue: Mutex<VecDeque<Pending<R>>>,
    refusing: AtomicBool,
}

impl<R> PermissionQueue<R> {
    pub fn new(process: String, worker_id: String, inbox: Inbox, events: Events) -> Self {
        Self {
            process,
            events,
            worker_id,
            inbox,
            queue: Mutex::new(VecDeque::new()),
            refusing: AtomicBool::new(false),
        }
    }

    fn queue(&self) -> MutexGuard<'_, VecDeque<Pending<R>>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn publish(&self, queue: &VecDeque<Pending<R>>) {
        let event = match queue.front() {
            Some(front) => WorkerEvent::PermissionAsked(BlockedContent {
                pending: queue
                    .iter()
                    .map(|pending| pending.content.request_id.clone())
                    .collect(),
                ..front.content.clone()
            }),
            None => WorkerEvent::PermissionSettled,
        };
        push_event(&self.events, event);
    }

    fn published_id(&self, raw: &str) -> String {
        process_request_id(&self.process, raw)
    }

    fn push(
        &self,
        mut queue: MutexGuard<'_, VecDeque<Pending<R>>>,
        reply: R,
        content: BlockedContent,
    ) {
        let content = BlockedContent {
            request_id: self.published_id(&content.request_id),
            ..content
        };
        let at = chrono::Utc::now();
        let report =
            WorkerId::parse(&self.worker_id).map(|id| permission_alert_report(&id, at, &content));
        queue.push_back(Pending { reply, content });
        self.publish(&queue);
        warn_if_err(
            report
                .map_err(std::io::Error::other)
                .and_then(|report| self.inbox.post(&report, 0)),
            format!("posting the permission alert of worker {}", self.worker_id),
        );
    }

    pub(crate) fn report_unattended(&self, verdict: &Unattended, content: &BlockedContent) {
        post_denial(&self.inbox, &self.worker_id, verdict, content);
    }

    pub(crate) fn enqueue(&self, reply: R, content: BlockedContent) {
        let queue = self.queue();
        self.push(queue, reply, content);
    }

    pub(crate) fn enqueue_unless_refusing(&self, reply: R, content: BlockedContent) -> Option<R> {
        let queue = self.queue();
        if self.refusing.load(Ordering::SeqCst) {
            return Some(reply);
        }
        self.push(queue, reply, content);
        None
    }

    pub fn take_answer(
        &self,
        request_id: &str,
        text: &str,
    ) -> Result<(R, PermissionOption), String> {
        let mut queue = self.queue();
        let ids = queue
            .iter()
            .map(|pending| pending.content.request_id.as_str());
        let index = pending_position(ids, request_id)?;
        let options = &queue[index].content.options;
        let option = match_option(options, text)
            .ok_or_else(|| no_option_message(options))?
            .clone();
        let pending = queue
            .remove(index)
            .ok_or_else(|| format!("stale request {request_id}"))?;
        self.publish(&queue);
        Ok((pending.reply, option))
    }

    pub(crate) fn settle(&self, matches: impl Fn(&R) -> bool) {
        let mut queue = self.queue();
        let before = queue.len();
        queue.retain(|pending| !matches(&pending.reply));
        if queue.len() != before {
            self.publish(&queue);
        }
    }

    pub(crate) fn drain_and_refuse(&self) -> Vec<R> {
        let mut queue = self.queue();
        self.refusing.store(true, Ordering::SeqCst);
        let drained = queue.drain(..).map(|pending| pending.reply).collect();
        push_event(&self.events, WorkerEvent::PermissionSettled);
        drained
    }

    pub(crate) fn accept_again(&self) {
        let _queue = self.queue();
        self.refusing.store(false, Ordering::SeqCst);
    }

    pub(crate) fn drain(&self) -> Vec<R> {
        let drained = self
            .queue()
            .drain(..)
            .map(|pending| pending.reply)
            .collect();
        push_event(&self.events, WorkerEvent::PermissionSettled);
        drained
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tempfile::TempDir;

    fn content(request: &str, ids: &[&str]) -> BlockedContent {
        BlockedContent {
            request_id: request.into(),
            tool: "shell".into(),
            summary: "ls".into(),
            options: ids
                .iter()
                .map(|id| PermissionOption {
                    option_id: (*id).into(),
                    name: (*id).into(),
                    kind: "allow_once".into(),
                })
                .collect(),
            pending: Vec::new(),
        }
    }

    fn queue_for(process: &str, dir: &TempDir) -> (PermissionQueue<u32>, Events) {
        let events = Events::default();
        let inbox = Inbox::new(dir.path().join(format!("inbox-{process}")));
        let queue = PermissionQueue::new(process.into(), "w".into(), inbox, Arc::clone(&events));
        (queue, events)
    }

    fn queue(dir: &TempDir) -> (PermissionQueue<u32>, Events) {
        queue_for("p", dir)
    }

    #[test]
    fn an_unattended_denial_posts_one_blocked_report_and_queues_nothing() {
        let dir = TempDir::new().unwrap();
        let (queue, events) = queue(&dir);
        let content = content("r1", &["allow"]);
        let reports = || {
            std::fs::read_dir(dir.path().join("inbox-p"))
                .map(|entries| {
                    entries
                        .filter_map(Result::ok)
                        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        queue.report_unattended(&Unattended::Allow(&content.options[0]), &content);
        assert!(reports().is_empty());
        queue.report_unattended(&Unattended::Cancel, &content);
        assert_eq!(reports().len(), 1);
        assert!(reports()[0].contains("blocked"));
        assert!(events.lock().unwrap().is_empty());
    }

    fn published(events: &Events) -> String {
        match drained(events).last() {
            Some(WorkerEvent::PermissionAsked(content)) => content.request_id.clone(),
            other => panic!("expected a published request, got {other:?}"),
        }
    }

    fn drained(events: &Events) -> Vec<WorkerEvent> {
        std::mem::take(&mut *events.lock().unwrap())
    }

    #[test]
    fn an_answer_takes_the_request_it_names_and_refuses_an_unpublished_option() {
        let dir = TempDir::new().unwrap();
        let (queue, events) = queue(&dir);
        queue.enqueue(1, content("a", &["accept", "cancel"]));
        queue.enqueue(2, content("b", &["decline"]));
        assert!(
            matches!(drained(&events).last(), Some(WorkerEvent::PermissionAsked(c)) if c.pending == ["p.a", "p.b"])
        );
        assert!(queue.take_answer("p.b", "accept").is_err());
        let (reply, option) = queue.take_answer(" p.b ", " decline\n").unwrap();
        assert_eq!((reply, option.option_id.as_str()), (2, "decline"));
        let events = drained(&events);
        assert!(
            matches!(events.last(), Some(WorkerEvent::PermissionAsked(c)) if c.request_id == "p.a" && c.pending == ["p.a"])
        );
    }

    #[test]
    fn only_the_refusing_enqueue_honours_a_drain_and_refuse() {
        let dir = TempDir::new().unwrap();
        let (queue, _events) = queue(&dir);
        assert!(queue.drain_and_refuse().is_empty());
        assert_eq!(
            queue.enqueue_unless_refusing(1, content("a", &["accept"])),
            Some(1)
        );
        queue.enqueue(2, content("b", &["accept"]));
        assert_eq!(queue.take_answer("p.b", "accept").unwrap().0, 2);
        queue.accept_again();
        assert_eq!(
            queue.enqueue_unless_refusing(3, content("c", &["accept"])),
            None
        );
        assert_eq!(queue.take_answer("p.c", "accept").unwrap().0, 3);
    }

    #[test]
    fn an_answer_published_by_another_host_process_is_stale() {
        let dir = TempDir::new().unwrap();
        let (queue_a, events_a) = queue_for("a", &dir);
        let (queue_b, events_b) = queue_for("b", &dir);
        queue_a.enqueue(1, content("0", &["accept"]));
        queue_b.enqueue(2, content("0", &["accept"]));
        let id_a = published(&events_a);
        let id_b = published(&events_b);
        assert_ne!(id_a, id_b);
        let stale = queue_b.take_answer(&id_a, "accept").unwrap_err();
        assert!(stale.starts_with("stale request"), "{stale}");
        assert_eq!(queue_b.take_answer(&id_b, "accept").unwrap().0, 2);
        assert_eq!(queue_a.take_answer(&id_a, "accept").unwrap().0, 1);
    }

    #[test]
    fn a_settled_answered_or_unknown_request_is_rejected_as_stale() {
        let dir = TempDir::new().unwrap();
        let (queue, events) = queue(&dir);
        queue.enqueue(7, content("a", &["accept"]));
        queue.enqueue(8, content("b", &["accept"]));
        queue.settle(|reply| *reply == 7);
        assert_eq!(
            queue.take_answer("p.a", "accept").unwrap_err(),
            "stale request p.a; pending: p.b"
        );
        assert_eq!(
            queue.take_answer("p.zz", "accept").unwrap_err(),
            "stale request p.zz; pending: p.b"
        );
        assert_eq!(queue.take_answer("p.b", "accept").unwrap().0, 8);
        assert_eq!(
            queue.take_answer("p.b", "accept").unwrap_err(),
            "stale request p.b; pending: none"
        );
        assert_eq!(
            drained(&events).last(),
            Some(&WorkerEvent::PermissionSettled)
        );
    }

    #[test]
    fn draining_drops_every_pending_request_and_settles() {
        let dir = TempDir::new().unwrap();
        let (queue, events) = queue(&dir);
        queue.enqueue(1, content("a", &["accept"]));
        queue.enqueue(2, content("b", &["accept"]));
        assert_eq!(queue.drain(), vec![1, 2]);
        assert!(queue.take_answer("a", "accept").is_err());
        assert_eq!(
            drained(&events).last(),
            Some(&WorkerEvent::PermissionSettled)
        );
    }

    #[test]
    fn after_drain_and_refuse_a_new_request_is_handed_back_and_not_queued() {
        let dir = TempDir::new().unwrap();
        let (queue, events) = queue(&dir);
        queue.enqueue(1, content("a", &["accept"]));
        assert_eq!(queue.drain_and_refuse(), vec![1]);
        let before = drained(&events).len();
        assert_eq!(
            queue.enqueue_unless_refusing(2, content("b", &["accept"])),
            Some(2)
        );
        assert!(queue.take_answer("p.b", "accept").is_err());
        assert!(drained(&events).len() <= before);
    }

    #[test]
    fn accept_again_queues_requests_after_a_refusal() {
        let dir = TempDir::new().unwrap();
        let (queue, _events) = queue(&dir);
        queue.drain_and_refuse();
        queue.accept_again();
        assert_eq!(
            queue.enqueue_unless_refusing(3, content("c", &["accept"])),
            None
        );
        assert_eq!(queue.take_answer("p.c", "accept").unwrap().0, 3);
    }
}
