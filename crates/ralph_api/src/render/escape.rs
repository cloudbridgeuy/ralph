pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::escape;

    #[test]
    fn escapes_only_the_five_html_characters() {
        assert_eq!(escape("& < > \" '"), "&amp; &lt; &gt; &quot; &#39;");
        assert_eq!(escape("café 日本 🦀 plain"), "café 日本 🦀 plain");
    }

    #[test]
    fn escapes_an_ampersand_once() {
        assert_eq!(escape("&amp;"), "&amp;amp;");
    }
}
