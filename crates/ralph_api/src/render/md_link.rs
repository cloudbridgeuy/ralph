use pulldown_cmark::LinkType;

pub fn link_dest(link_type: LinkType, dest: &str) -> String {
    match link_type {
        LinkType::Email => format!("mailto:{dest}"),
        _ => dest.to_string(),
    }
}

pub fn safe_href(dest: &str) -> Option<String> {
    let href: String = dest
        .trim_matches(|c: char| c.is_control() || c.is_whitespace())
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| {
            if c.is_whitespace() {
                "%20".to_string()
            } else {
                c.to_string()
            }
        })
        .collect();
    let lower = href.to_ascii_lowercase();
    let allowed = ["http://", "https://", "mailto:", "#"]
        .iter()
        .any(|prefix| lower.starts_with(prefix));
    allowed.then_some(href)
}

#[cfg(test)]
mod tests {
    use super::safe_href;

    #[test]
    fn allows_http_https_mailto_and_fragments() {
        for url in [
            "http://a.b/c",
            "https://a.b",
            "HTTPS://a.b",
            "mailto:a@b.c",
            "#top",
        ] {
            assert_eq!(safe_href(url).as_deref(), Some(url));
        }
    }

    #[test]
    fn drops_every_other_scheme_and_relative_paths() {
        for url in [
            "javascript:alert(1)",
            "JavaScript:x",
            "java script:x",
            "data:text/html,x",
            "vbscript:x",
            "file:///etc/passwd",
            "ht tp://a.b",
            "/path",
            "page.html",
            "",
        ] {
            assert_eq!(safe_href(url), None, "{url:?}");
        }
    }

    #[test]
    fn strips_control_characters_and_whitespace_before_checking() {
        assert_eq!(safe_href("java\tscript:x"), None);
        assert_eq!(safe_href("\u{1}javascript:x"), None);
        assert_eq!(safe_href(" http://a.b").as_deref(), Some("http://a.b"));
        assert_eq!(safe_href("ht\ntp://a.b").as_deref(), Some("http://a.b"));
    }

    #[test]
    fn inner_spaces_are_encoded_not_deleted() {
        assert_eq!(
            safe_href("https://ex.com/a b").as_deref(),
            Some("https://ex.com/a%20b")
        );
        assert_eq!(
            safe_href(" https://ex.com/a  b ").as_deref(),
            Some("https://ex.com/a%20%20b")
        );
        assert_eq!(
            safe_href("https://ex.com/a\u{a0}b").as_deref(),
            Some("https://ex.com/a%20b")
        );
    }
}
