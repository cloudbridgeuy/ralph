use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const TURN_LOG_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnCursor(pub usize);

pub struct TurnLog<F> {
    request: u64,
    frames: VecDeque<(usize, F)>,
    first: usize,
    bytes: usize,
    missed: bool,
    played: bool,
    end: Option<F>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Page<F> {
    pub cut: bool,
    pub frames: Vec<F>,
    pub next: usize,
    pub end: Option<F>,
}

impl<F: Clone> TurnLog<F> {
    pub fn new(request: u64) -> Self {
        Self {
            request,
            frames: VecDeque::new(),
            first: 0,
            bytes: 0,
            missed: false,
            played: false,
            end: None,
        }
    }

    pub fn push(&mut self, bytes: usize, frame: F, delivered: bool) {
        if self.end.is_some() {
            return;
        }
        self.missed |= !delivered;
        self.bytes += bytes;
        self.frames.push_back((bytes, frame));
        while self.bytes > TURN_LOG_BYTES {
            let Some((dropped, _)) = self.frames.pop_front() else {
                break;
            };
            self.bytes -= dropped;
            self.first += 1;
        }
    }

    pub fn finish(&mut self, end: F) {
        self.end.get_or_insert(end);
    }

    pub fn mark_played(&mut self) {
        self.played = true;
    }

    pub fn page(&self, cursor: usize) -> Page<F> {
        let skip = cursor.saturating_sub(self.first);
        Page {
            cut: cursor < self.first,
            frames: self
                .frames
                .iter()
                .skip(skip)
                .map(|(_, frame)| frame.clone())
                .collect(),
            next: cursor.max(self.first + self.frames.len()),
            end: self.end.clone(),
        }
    }

    pub fn runs(&self, request: u64) -> bool {
        self.request == request && self.end.is_none()
    }

    pub fn plays_for(&self, wanted: Option<u64>) -> bool {
        match wanted {
            Some(request) => self.request == request,
            None => self.end.is_none() || (self.missed && !self.played),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRESH: Option<u64> = None;

    fn log(request: u64, frames: &[(&'static str, bool)]) -> TurnLog<&'static str> {
        let mut log = TurnLog::new(request);
        for (frame, delivered) in frames {
            log.push(1, *frame, *delivered);
        }
        log
    }

    #[test]
    fn a_page_from_the_start_holds_every_frame() {
        let mut log = log(7, &[("a", true), ("b", true)]);
        log.finish("end");
        let page = Page {
            cut: false,
            frames: vec!["a", "b"],
            next: 2,
            end: Some("end"),
        };
        assert_eq!(log.page(0), page);
    }

    #[test]
    fn a_page_from_a_cursor_holds_only_newer_frames() {
        let log = log(7, &[("a", true), ("b", true), ("c", true)]);
        assert_eq!(
            (log.page(1).frames, log.page(1).end),
            (vec!["b", "c"], None)
        );
    }

    fn overfull() -> TurnLog<&'static str> {
        let mut log = TurnLog::new(7);
        for frame in ["a", "b", "c"] {
            log.push(TURN_LOG_BYTES / 2, frame, true);
        }
        log
    }

    #[test]
    fn a_log_over_its_limit_drops_the_oldest_and_says_so() {
        let page = overfull().page(0);
        assert_eq!((page.cut, page.frames), (true, vec!["b", "c"]));
    }

    #[test]
    fn a_cursor_stays_right_after_old_frames_are_dropped() {
        let page = overfull().page(2);
        assert_eq!((page.cut, page.frames, page.next), (false, vec!["c"], 3));
    }

    #[test]
    fn a_rebind_between_send_and_log_never_moves_the_cursor_back() {
        let mut log = log(7, &[]);
        let early = log.page(1);
        log.push(1, "sent", true);
        let logged = log.page(early.next);
        log.push(1, "new", true);
        let newer = log.page(logged.next);
        assert_eq!(
            (early.next, logged.frames, newer.frames),
            (1, vec![], vec!["new"])
        );
    }

    #[test]
    fn a_finished_turn_the_sender_missed_plays_for_a_fresh_client() {
        let mut log = log(7, &[("a", true), ("b", false)]);
        log.finish("end");
        assert!(log.plays_for(FRESH));
    }

    #[test]
    fn a_delivered_turn_is_not_replayed_to_a_fresh_client() {
        let mut log = log(7, &[("a", true)]);
        log.finish("end");
        assert!(!log.plays_for(FRESH));
    }

    #[test]
    fn a_lost_turn_is_replayed_though_every_write_succeeded() {
        let mut log = log(7, &[("a", true)]);
        log.finish("end");
        assert!(log.plays_for(Some(7)));
    }

    #[test]
    fn an_older_identical_message_is_not_taken_for_the_lost_one() {
        let older = log(7, &[("go", true)]);
        assert_eq!(
            (older.plays_for(Some(7)), older.plays_for(Some(9))),
            (true, false)
        );
    }
}
