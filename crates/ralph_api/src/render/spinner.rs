use crate::render::escape;

pub fn spinner(label: &str) -> String {
    format!(
        "<r-spinner role=\"status\"><span>{}</span></r-spinner>",
        escape(spinner_label(label))
    )
}

fn spinner_label(label: &str) -> &str {
    match label.trim() {
        "" => "Loading\u{2026}",
        named => named,
    }
}

#[cfg(test)]
mod tests {
    use super::{spinner, spinner_label};
    use crate::render::golden::{assert_golden, hostile_text};

    #[test]
    fn hostile_label_is_escaped() {
        assert_golden("spinner_hostile", &spinner(hostile_text()));
    }

    #[test]
    fn blank_label_falls_back_to_loading() {
        assert_eq!(spinner_label("  \t"), "Loading\u{2026}");
        assert_eq!(spinner_label(" memory "), "memory");
    }
}
