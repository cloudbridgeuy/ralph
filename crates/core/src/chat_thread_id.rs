use crate::chat_name::is_format_char;
use serde::{Deserialize, Serialize};
use std::fmt;

pub const MAX_ID_CHARS: usize = 32;
pub const MAX_LABEL_CHARS: usize = 80;
pub(crate) const MAIN: &str = "main";

macro_rules! string_newtype {
    ($ty:ident) => {
        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl TryFrom<String> for $ty {
            type Error = String;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::parse(&value)
            }
        }
        impl From<$ty> for String {
            fn from(value: $ty) -> Self {
                value.0
            }
        }
    };
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ThreadId(String);
string_newtype!(ThreadId);

impl ThreadId {
    pub fn parse(s: &str) -> Result<ThreadId, String> {
        let valid = (1..=MAX_ID_CHARS).contains(&s.len())
            && !s.starts_with('-')
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !valid {
            return Err(format!(
                "'{s}' is not a thread name. Use 1 to {MAX_ID_CHARS} lowercase letters, digits or dashes, not starting with a dash."
            ));
        }
        if s == MAIN {
            return Err("'main' is the main chat, not a thread name.".to_string());
        }
        Ok(ThreadId(s.to_string()))
    }

    pub fn counted(n: u64) -> ThreadId {
        ThreadId(format!("t{n}"))
    }

    pub fn count(&self) -> Option<u64> {
        let n: u64 = self.0.strip_prefix('t')?.parse().ok()?;
        (n > 0 && format!("t{n}") == self.0).then_some(n)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn validate_label_text(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("thread name cannot be empty.".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || is_format_char(c)) {
        return Err("thread name cannot contain control or format characters.".to_string());
    }
    if trimmed.chars().count() > MAX_LABEL_CHARS {
        return Err(format!(
            "thread name is too long (at most {MAX_LABEL_CHARS} characters)."
        ));
    }
    if trimmed == MAIN {
        return Err("'main' is the main chat, not a thread name.".to_string());
    }
    Ok(trimmed.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ThreadLabel(String);
string_newtype!(ThreadLabel);

impl ThreadLabel {
    pub fn parse(raw: &str) -> Result<ThreadLabel, String> {
        validate_label_text(raw).map(ThreadLabel)
    }

    pub fn of(id: &ThreadId) -> ThreadLabel {
        ThreadLabel(id.0.clone())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn with_id(&self, id: &str) -> String {
        match self.0 == id {
            true => id.to_string(),
            false => format!("{} ({id})", self.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ThreadRef(String);
string_newtype!(ThreadRef);

impl ThreadRef {
    pub fn parse(raw: &str) -> Result<ThreadRef, String> {
        validate_label_text(raw).map(ThreadRef)
    }

    pub fn of(id: &ThreadId) -> ThreadRef {
        ThreadRef(id.0.clone())
    }

    pub fn to_label(&self) -> ThreadLabel {
        ThreadLabel(self.0.clone())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowState {
    Open,
    Parked,
    Merged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadRow {
    pub id: ThreadId,
    pub label: ThreadLabel,
    pub state: RowState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accepts {
    pub open: bool,
    pub parked: bool,
    pub merged: bool,
}

impl Accepts {
    pub const OPEN: Self = Self::new(true, false, false);
    pub const PARKED: Self = Self::new(false, true, false);
    pub const OPEN_OR_PARKED: Self = Self::new(true, true, false);
    pub const ANY: Self = Self::new(true, true, true);

    pub const fn new(open: bool, parked: bool, merged: bool) -> Self {
        Self {
            open,
            parked,
            merged,
        }
    }

    fn allows(self, state: RowState) -> bool {
        match state {
            RowState::Open => self.open,
            RowState::Parked => self.parked,
            RowState::Merged => self.merged,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindError {
    Unknown(ThreadRef),
    Ambiguous {
        typed: ThreadRef,
        ids: Vec<ThreadId>,
    },
    WrongState {
        id: ThreadId,
        label: ThreadLabel,
        state: RowState,
    },
}

impl fmt::Display for FindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FindError::Unknown(typed) => {
                write!(f, "no thread {typed}; `ralph thread ls` lists them.")
            }
            FindError::Ambiguous { typed, ids } => {
                let list: Vec<&str> = ids.iter().map(ThreadId::as_str).collect();
                write!(
                    f,
                    "{} threads are named '{typed}': {}. Use the id.",
                    ids.len(),
                    list.join(", ")
                )
            }
            FindError::WrongState { id, label, state } => match state {
                RowState::Merged => write!(
                    f,
                    "thread {label} is merged into main and stays read-only; `ralph chat --thread {id} history` still reads it."
                ),
                RowState::Parked => write!(
                    f,
                    "thread {label} is parked; `ralph thread revive {id}` opens it again."
                ),
                RowState::Open => write!(f, "thread {label} is not parked."),
            },
        }
    }
}

impl std::error::Error for FindError {}

pub fn resolve(
    typed: &ThreadRef,
    rows: &[ThreadRow],
    accepts: Accepts,
) -> Result<ThreadId, FindError> {
    if let Some(row) = rows.iter().find(|row| row.id.as_str() == typed.0) {
        return row.accepted(accepts);
    }
    let (mut named, others): (Vec<&ThreadRow>, Vec<&ThreadRow>) = rows
        .iter()
        .filter(|row| row.label.as_str() == typed.0)
        .partition(|row| accepts.allows(row.state));
    if named.is_empty() {
        named = others
            .into_iter()
            .filter(|row| row.state != RowState::Merged)
            .collect();
    }
    named.sort_by(|a, b| a.id.sort_key().cmp(&b.id.sort_key()));
    match named.as_slice() {
        [] => Err(FindError::Unknown(typed.clone())),
        [row] => row.accepted(accepts),
        _ => Err(FindError::Ambiguous {
            typed: typed.clone(),
            ids: named.iter().map(|row| row.id.clone()).collect(),
        }),
    }
}

impl ThreadRow {
    fn accepted(&self, accepts: Accepts) -> Result<ThreadId, FindError> {
        if accepts.allows(self.state) {
            Ok(self.id.clone())
        } else {
            Err(FindError::WrongState {
                id: self.id.clone(),
                label: self.label.clone(),
                state: self.state,
            })
        }
    }
}

impl ThreadId {
    fn sort_key(&self) -> (bool, Option<u64>, &str) {
        (self.count().is_none(), self.count(), self.as_str())
    }
}

pub fn next_count(counter: Option<u64>, taken: &[ThreadId]) -> u64 {
    let max_taken = taken.iter().filter_map(ThreadId::count).max().unwrap_or(0);
    counter.unwrap_or(1).max(max_taken.saturating_add(1)).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_thread::{parse_meta, ThreadMeta};
    use serde::Deserialize;

    fn id(s: &str) -> ThreadId {
        ThreadId::parse(s).unwrap()
    }
    fn open(i: &str, l: &str) -> ThreadRow {
        row(i, l, RowState::Open)
    }
    fn row(i: &str, l: &str, state: RowState) -> ThreadRow {
        ThreadRow {
            id: id(i),
            label: ThreadLabel::parse(l).unwrap(),
            state,
        }
    }
    fn find(s: &str, r: &[ThreadRow]) -> Result<ThreadId, FindError> {
        resolve(&ThreadRef::parse(s).unwrap(), r, Accepts::OPEN)
    }
    fn meta(name: Option<&str>) -> ThreadMeta {
        ThreadMeta {
            name: name.map(|s| ThreadLabel::parse(s).unwrap()),
            base: 2,
            created: "2026-01-01T00:00:00Z".into(),
            merged: None,
            parked: None,
            auto: None,
            model: None,
            closed: false,
            refused: None,
        }
    }

    #[test]
    fn label_keeps_spaces_and_unicode() {
        assert_eq!(
            ThreadLabel::parse("  auth fix · café 🦀  ")
                .unwrap()
                .as_str(),
            "auth fix · café 🦀"
        );
        assert!(ThreadLabel::parse("main").is_err() && ThreadLabel::parse("   ").is_err());
    }

    #[test]
    fn label_refuses_control_and_format_chars() {
        for bad in ["a\x1bb", "a\nb", "a\tb", "a\u{202E}b", "a\u{200B}b"] {
            assert!(ThreadLabel::parse(bad).is_err() && ThreadRef::parse(bad).is_err());
        }
    }

    #[test]
    fn label_caps_at_80_chars() {
        let ok = "é".repeat(80);
        assert_eq!(ThreadLabel::parse(&ok).unwrap().as_str(), ok);
        assert!(ThreadLabel::parse(&"é".repeat(81)).is_err());
    }

    #[test]
    fn meta_without_name_labels_with_the_id() {
        let (parsed, warn) = parse_meta(r#"{"base":2,"created":"2026-01-01T00:00:00Z"}"#).unwrap();
        assert_eq!((warn, parsed.name.as_ref()), (None, None));
        assert_eq!(parsed.label(&id("auth")).as_str(), "auth");
    }

    #[test]
    fn meta_name_serialises_as_a_plain_string() {
        let val: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&meta(Some("auth fix"))).unwrap()).unwrap();
        assert_eq!(val["name"], serde_json::json!("auth fix"));
    }

    #[test]
    fn old_meta_shape_reads_new_meta_json() {
        #[derive(Deserialize)]
        struct OldMeta {
            base: usize,
            created: String,
        }
        let old: OldMeta =
            serde_json::from_str(&serde_json::to_string(&meta(Some("auth fix"))).unwrap()).unwrap();
        assert_eq!(
            (old.base, old.created.as_str()),
            (2, "2026-01-01T00:00:00Z")
        );
    }

    #[test]
    fn invalid_meta_name_falls_back_to_id_with_warning() {
        let bad = r#"{"name":"bad\u001b[31m","base":2,"created":"2026-01-01T00:00:00Z"}"#;
        let (parsed, warning) = parse_meta(bad).unwrap();
        assert!(parsed.name.is_none() && warning.is_some());
        assert_eq!(parsed.label(&id("t1")).as_str(), "t1");
    }

    #[test]
    fn resolve_prefers_an_exact_id() {
        let r = [open("t1", "auth fix"), open("t2", "auth fix")];
        assert_eq!(find("t1", &r), Ok(id("t1")));
    }

    #[test]
    fn exact_id_wins_over_an_id_shaped_label() {
        let r = [open("t7", "other"), open("t12", "t7")];
        assert_eq!(find("t7", &r), Ok(id("t7")));
    }

    #[test]
    fn id_shaped_label_is_reachable_by_its_own_id() {
        let r = [open("t7", "other"), open("t12", "t7")];
        assert_eq!(
            (find("t12", &r), find("t7", &r[1..])),
            (Ok(id("t12")), Ok(id("t12")))
        );
    }

    #[test]
    fn resolve_finds_one_open_label() {
        assert_eq!(find("auth fix", &[open("t1", "auth fix")]), Ok(id("t1")));
    }

    #[test]
    fn resolve_lists_ids_for_duplicate_labels() {
        let r = [open("t9", "auth fix"), open("t3", "auth fix")];
        assert_eq!(
            find("auth fix", &r).unwrap_err().to_string(),
            "2 threads are named 'auth fix': t3, t9. Use the id."
        );
    }

    #[test]
    fn resolve_reports_wrong_state_for_a_parked_id() {
        let err = find("t1", &[row("t1", "auth fix", RowState::Parked)]).unwrap_err();
        assert!(matches!(
            err,
            FindError::WrongState {
                state: RowState::Parked,
                ..
            }
        ));
        assert!(err.to_string().contains("parked"));
    }

    #[test]
    fn resolve_ignores_merged_for_open() {
        let r = [row("t1", "auth fix", RowState::Merged)];
        assert_eq!(
            find("auth fix", &r),
            Err(FindError::Unknown(ThreadRef::parse("auth fix").unwrap()))
        );
    }

    fn refusal(typed: &str, rows: &[ThreadRow], accepts: Accepts) -> String {
        resolve(&ThreadRef::parse(typed).unwrap(), rows, accepts)
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn merge_by_label_on_a_parked_thread_gives_the_parked_refusal() {
        let r = [row("t1", "a", RowState::Parked)];
        assert_eq!(
            refusal("a", &r, Accepts::OPEN),
            "thread a is parked; `ralph thread revive t1` opens it again."
        );
    }

    #[test]
    fn revive_by_label_on_an_open_thread_says_it_is_not_parked() {
        assert_eq!(
            refusal("a", &[open("t1", "a")], Accepts::PARKED),
            "thread a is not parked."
        );
    }

    #[test]
    fn two_labels_in_another_state_ask_for_the_id() {
        let r = [
            row("t2", "a", RowState::Parked),
            row("t1", "a", RowState::Parked),
        ];
        assert_eq!(
            refusal("a", &r, Accepts::OPEN),
            "2 threads are named 'a': t1, t2. Use the id."
        );
    }

    #[test]
    fn next_count_skips_folders_tombstones_and_counter() {
        assert_eq!(next_count(None, &[]), 1);
        assert_eq!(next_count(Some(5), &[id("t1"), id("t2")]), 5);
        assert_eq!(next_count(Some(2), &[id("t1"), id("t4"), id("auth")]), 5);
        assert_eq!(next_count(None, &[id("t1"), id("t3")]), 4);
    }

    #[test]
    fn a_parked_refusal_names_the_label_and_hints_the_id() {
        let err = find("auth", &[row("auth", "Auth work", RowState::Parked)]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "thread Auth work is parked; `ralph thread revive auth` opens it again."
        );
    }

    #[test]
    fn a_not_parked_refusal_names_the_label() {
        let refused = resolve(
            &ThreadRef::parse("auth").unwrap(),
            &[row("auth", "Auth work", RowState::Open)],
            Accepts::PARKED,
        );
        assert_eq!(
            refused.unwrap_err().to_string(),
            "thread Auth work is not parked."
        );
    }
}
