use std::fmt;
use std::path::Path;

use ralph_core::file_link::file_url;
use ralph_core::schedule::escape_controls;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Target(String);

impl Target {
    pub(super) fn parse(raw: &str) -> Option<Self> {
        if raw
            .chars()
            .any(|ch| unsafe_link_char(ch) || super::marker::MARKERS.contains(&ch))
        {
            return None;
        }
        let (base, fragment) = raw
            .split_once('#')
            .map_or((raw, None), |(a, b)| (a, Some(b)));
        let local_path = base.starts_with('/') && !base.starts_with("//");
        let mut url = if local_path {
            file_url(Path::new(base))
        } else {
            if raw.contains('\\') || !valid_escapes(raw) {
                return None;
            }
            let (scheme, rest) = base.split_once("://")?;
            if !["http", "https", "file"]
                .iter()
                .any(|s| scheme.eq_ignore_ascii_case(s))
            {
                return None;
            }
            let encoded = encode(base);
            let is_file = scheme.eq_ignore_ascii_case("file");
            if is_file && !rest.contains('/') {
                return None;
            }
            let local_file = is_file && rest.starts_with('/') && !rest.starts_with("//");
            if !local_file {
                let uri = encoded.parse::<ureq::http::Uri>().ok()?;
                if uri.host().is_none_or(str::is_empty)
                    || uri.authority().is_none_or(|a| {
                        let authority = a.as_str();
                        let port = authority
                            .rsplit_once(':')
                            .filter(|_| !authority.ends_with(']'));
                        port.is_some_and(|(_, p)| p.parse::<u16>().is_err())
                    })
                {
                    return None;
                }
            }
            encoded
        };
        if let Some(fragment) = fragment {
            url.push('#');
            let fragment = if local_path {
                fragment.replace('%', "%25")
            } else {
                fragment.to_string()
            };
            url.push_str(&encode(&fragment).replace('#', "%23"));
        }
        Some(Self(url))
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn valid_escapes(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.iter().enumerate().all(|(i, b)| {
        *b != b'%'
            || bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit)
    })
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn unsafe_link_char(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

fn push_escaped(ch: char, out: &mut String) {
    if ch == '\u{061c}' {
        out.extend(ch.escape_unicode());
    } else {
        out.push_str(&escape_controls(ch.encode_utf8(&mut [0; 4])));
    }
}

pub(super) fn push_safe(chars: &[char], out: &mut String) {
    for &ch in chars {
        if super::marker::MARKERS.contains(&ch) {
            continue;
        } else if ch != '\n' && ch != '\t' && ch.is_control() {
            push_escaped(ch, out);
        } else {
            out.push(ch);
        }
    }
}

pub(super) fn push_link_safe(chars: &[char], out: &mut String) {
    for &ch in chars {
        if super::marker::MARKERS.contains(&ch) {
            continue;
        } else if unsafe_link_char(ch) {
            push_escaped(ch, out);
        } else {
            out.push(ch);
        }
    }
}
