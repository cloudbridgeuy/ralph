use crate::render::{escape, Tone};

pub fn status(tone: Tone, text: &str) -> String {
    format!(
        "<r-status tone=\"{}\" role=\"status\" aria-live=\"polite\"><span class=\"mark\">{}:</span> {}</r-status>",
        tone.as_str(),
        tone.label(),
        escape(text)
    )
}

#[cfg(test)]
mod tests {
    use super::status;
    use crate::render::golden::{assert_golden, hostile_text};
    use crate::render::Tone;

    #[test]
    fn hostile_text_is_escaped() {
        assert_golden("status_hostile", &status(Tone::Info, hostile_text()));
    }
}
