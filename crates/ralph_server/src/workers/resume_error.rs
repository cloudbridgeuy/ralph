use std::fmt;
use std::io;
use std::path::PathBuf;

#[derive(Debug)]
pub(crate) enum ResumeError {
    UnreadableRecord,
    Skipped { message: String, owned: bool },
    OwnedElsewhere,
    Claim(io::Error),
    Locked,
    OwnerNotReclaimed,
    Journal(io::Error),
    NoExecutable,
    WorktreeGone(PathBuf),
    SavedClaimRefused,
    NotAdopted,
    Launch(String),
}

impl fmt::Display for ResumeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnreadableRecord => write!(f, "its record is unreadable"),
            Self::Skipped { message, .. } | Self::Launch(message) => write!(f, "{message}"),
            Self::OwnedElsewhere => write!(f, "a running chat owns it"),
            Self::Claim(error) => write!(f, "could not claim it: {error}"),
            Self::Locked => write!(f, "another chat holds its resume lock"),
            Self::OwnerNotReclaimed => write!(f, "its previous owner is still alive"),
            Self::Journal(error) => write!(f, "could not report unfinished work: {error}"),
            Self::NoExecutable => write!(f, "could not find the ralph executable"),
            Self::WorktreeGone(path) => write!(f, "its worktree {} is gone", path.display()),
            Self::SavedClaimRefused => write!(f, "its saved permission claim was refused"),
            Self::NotAdopted => write!(f, "the host closed before adopting it"),
        }
    }
}

impl ResumeError {
    pub(crate) fn report(&self, agent: &str, id: &str) -> String {
        match self {
            Self::Skipped { message, .. } => message.clone(),
            other => format!("{agent} session {id} not resumed: {other}"),
        }
    }

    pub(crate) fn writes_error_file(&self, acp: bool) -> bool {
        match self {
            Self::Skipped { owned, .. } => !acp && !owned,
            Self::UnreadableRecord | Self::Claim(_) | Self::NoExecutable => !acp,
            Self::WorktreeGone(_) => acp,
            Self::Launch(_) => true,
            Self::OwnedElsewhere
            | Self::Locked
            | Self::OwnerNotReclaimed
            | Self::Journal(_)
            | Self::SavedClaimRefused
            | Self::NotAdopted => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_resume_error_keeps_todays_not_resumed_text() {
        let cases = [
            (ResumeError::UnreadableRecord, "its record is unreadable"),
            (ResumeError::OwnedElsewhere, "a running chat owns it"),
            (
                ResumeError::Claim(io::Error::other("busy")),
                "could not claim it: busy",
            ),
            (
                ResumeError::NoExecutable,
                "could not find the ralph executable",
            ),
            (
                ResumeError::Journal(io::Error::other("bad")),
                "could not report unfinished work: bad",
            ),
            (
                ResumeError::WorktreeGone(PathBuf::from("/w")),
                "its worktree /w is gone",
            ),
            (ResumeError::Launch("boom".into()), "boom"),
        ];
        for (error, why) in cases {
            assert_eq!(error.to_string(), why);
        }
        assert_eq!(
            ResumeError::OwnedElsewhere.report("codex", "w"),
            "codex session w not resumed: a running chat owns it"
        );
        let skipped = ResumeError::Skipped {
            message: "skip text".into(),
            owned: false,
        };
        assert_eq!(skipped.report("codex", "w"), "skip text");
    }

    #[test]
    fn a_skipped_owned_record_writes_no_error_file() {
        let skipped = |owned| ResumeError::Skipped {
            message: String::new(),
            owned,
        };
        assert!(!skipped(true).writes_error_file(false));
        assert!(skipped(false).writes_error_file(false));
        assert!(!skipped(false).writes_error_file(true));
        assert!(!ResumeError::OwnedElsewhere.writes_error_file(false));
        assert!(ResumeError::UnreadableRecord.writes_error_file(false));
        assert!(!ResumeError::UnreadableRecord.writes_error_file(true));
        assert!(ResumeError::WorktreeGone(PathBuf::new()).writes_error_file(true));
        assert!(ResumeError::Launch(String::new()).writes_error_file(true));
        assert!(!ResumeError::Locked.writes_error_file(true));
    }
}
