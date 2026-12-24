use super::{Entry, InboxId};
use crate::chat_thread_auto::is_close_report;
use crate::inbox_history::RECENT_LEFT;
use crate::worker::Attention;

pub struct DropAll {
    ids: Vec<InboxId>,
    attention: usize,
    kept: usize,
}

impl DropAll {
    pub fn plan(entries: &[Entry]) -> Result<Self, String> {
        let mut plan = Self {
            ids: Vec::new(),
            attention: 0,
            kept: 0,
        };
        for entry in entries {
            if is_close_report(&entry.report) {
                plan.kept += 1;
                continue;
            }
            plan.ids.push(entry.id);
            plan.attention += usize::from(entry.report.status.attention() == Attention::NeedsUser);
        }
        if plan.ids.is_empty() {
            Err(format!("No reports to drop.{}", plan.kept_suffix()))
        } else {
            Ok(plan)
        }
    }

    pub fn question(&self) -> String {
        let count = self.ids.len();
        let mut question = format!("Drop {count} {}?", reports(count));
        if self.attention > 0 {
            let verb = if self.attention == 1 {
                "is a question or blocked worker"
            } else {
                "are questions or blocked workers"
            };
            question.push_str(&format!(" {} {verb}.", self.attention));
        }
        if count > RECENT_LEFT {
            question.push_str(&format!(
                " Only the last {RECENT_LEFT} will appear in /inbox list --all."
            ));
        }
        question.push_str(" [y/n]");
        question
    }

    pub fn ids(&self) -> &[InboxId] {
        &self.ids
    }

    pub fn result(&self, dropped: usize) -> String {
        format!(
            "Dropped {dropped} {}.{}",
            reports(dropped),
            self.kept_suffix()
        )
    }

    fn kept_suffix(&self) -> String {
        if self.kept == 0 {
            String::new()
        } else {
            format!(
                " Kept {} {} awaiting a merge or drop decision.",
                self.kept,
                reports(self.kept)
            )
        }
    }
}

fn reports(count: usize) -> &'static str {
    if count == 1 {
        "report"
    } else {
        "reports"
    }
}
