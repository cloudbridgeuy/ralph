#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denied {
    pub tool: String,
    pub summary: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Denials {
    first: Denied,
    rest: Vec<Denied>,
}

impl Denials {
    pub fn new(denied: Vec<Denied>) -> Option<Self> {
        let mut denied = denied.into_iter();
        Some(Self {
            first: denied.next()?,
            rest: denied.collect(),
        })
    }

    pub fn note(&self) -> String {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn denied(tool: &str, summary: &str) -> Denied {
        Denied {
            tool: tool.to_string(),
            summary: summary.to_string(),
        }
    }

    #[test]
    fn the_note_names_each_denied_tool() {
        let long = "x".repeat(300);
        let note = |list| Denials::new(list).map(|denials| denials.note());
        assert_eq!(note(Vec::new()), None);
        assert_eq!(
            note(vec![denied("\"write_file\"", "\"File no.txt\"")]).as_deref(),
            Some("Denied by the person: \"write_file\" \"File no.txt\". The turn ended with no reply.")
        );
        assert_eq!(
            note(vec![denied("\"a\"", "\"one\""), denied("\"b\"", &long)]),
            Some(format!(
                "Denied by the person: \"a\" \"one\", \"b\" {}.... The turn ended with no reply.",
                "x".repeat(197)
            ))
        );
    }
}
