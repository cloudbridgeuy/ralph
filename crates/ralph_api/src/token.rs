use std::fs::File;
use std::io::Read;

const TOKEN_BYTES: usize = 16;
const BEARER_SCHEME: &str = "Bearer";
const QUERY_KEY: &str = "token";
const COOKIE_PREFIX: &str = "ralph_token_";

pub fn cookie_name(port: u16) -> String {
    format!("{COOKIE_PREFIX}{port}")
}

#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

impl Token {
    pub fn generate() -> Result<Token, String> {
        let mut bytes = [0u8; TOKEN_BYTES];
        File::open("/dev/urandom")
            .and_then(|mut random| random.read_exact(&mut bytes))
            .map_err(|e| format!("could not read random bytes: {e}"))?;
        Ok(Token(hex(&bytes)))
    }

    #[cfg(test)]
    pub(crate) fn from_value(value: &str) -> Token {
        Token(value.to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn matches(&self, candidate: &str) -> bool {
        let (own, other) = (self.0.as_bytes(), candidate.as_bytes());
        !own.is_empty()
            && own.len() == other.len()
            && own.iter().zip(other).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
    }
}

pub(crate) fn extract_tokens(
    authorization: Option<&str>,
    query: &str,
    cookies: &[&str],
    cookie_name: &str,
) -> Vec<String> {
    from_bearer(authorization)
        .or_else(|| from_query(query))
        .map(|value| vec![value.to_string()])
        .unwrap_or_else(|| from_cookies(cookies, cookie_name))
}

fn non_empty(value: &str) -> Option<&str> {
    Some(value).filter(|v| !v.is_empty())
}

fn from_bearer(authorization: Option<&str>) -> Option<&str> {
    let (scheme, value) = authorization?.trim().split_once(' ')?;
    scheme
        .eq_ignore_ascii_case(BEARER_SCHEME)
        .then_some(value.trim())
        .and_then(non_empty)
}

fn from_query(query: &str) -> Option<&str> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == QUERY_KEY)
        .and_then(|(_, value)| non_empty(value))
}

fn from_cookies(cookies: &[&str], cookie_name: &str) -> Vec<String> {
    cookies
        .iter()
        .flat_map(|header| header.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(|(name, _)| *name == cookie_name)
        .map(|(_, value)| unquote(value.trim()))
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect()
}

fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(value)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract(authorization: Option<&str>, query: &str, cookie: Option<&str>) -> Option<String> {
        let cookies: Vec<&str> = cookie.into_iter().collect();
        extract_tokens(authorization, query, &cookies, "ralph_token")
            .into_iter()
            .next()
    }

    fn token(value: &str) -> Token {
        Token(value.to_string())
    }

    #[test]
    fn tokens_are_32_lowercase_hex_and_differ() {
        let generated = Token::generate().unwrap();
        assert_eq!(generated.as_str().len(), 32);
        assert!(generated
            .as_str()
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
        assert_ne!(generated, Token::generate().unwrap());
    }

    #[test]
    fn eq_accepts_same_token() {
        assert!(token("abc123").matches("abc123"));
    }

    #[test]
    fn matches_rejects_every_wrong_candidate() {
        for (own, candidate) in [
            ("abc123", "abc124"),
            ("abc123", "abc12"),
            ("abc123", "abc1234"),
            ("abc123", ""),
            ("", ""),
        ] {
            assert!(!token(own).matches(candidate), "{own:?} {candidate:?}");
        }
    }

    #[test]
    fn extract_bearer() {
        assert_eq!(
            extract(Some("Bearer t0k"), "", None),
            Some("t0k".to_string())
        );
    }

    #[test]
    fn extract_query() {
        assert_eq!(
            extract(None, "a=1&token=t0k&b=2", None),
            Some("t0k".to_string())
        );
    }

    #[test]
    fn extract_cookie() {
        assert_eq!(
            extract(None, "", Some("ralph_token=t0k")),
            Some("t0k".to_string())
        );
    }

    #[test]
    fn extract_prefers_header_over_query() {
        assert_eq!(
            extract(Some("Bearer h"), "token=q", Some("ralph_token=c")),
            Some("h".to_string())
        );
        assert_eq!(
            extract(None, "token=q", Some("ralph_token=c")),
            Some("q".to_string())
        );
    }

    #[test]
    fn extract_odd_header_and_query_values() {
        for (authorization, query, expected) in [
            (None, "", None),
            (Some("Basic abc"), "x=1", None),
            (None, "token=", None),
            (None, "token", None),
            (None, "token=a=b", Some("a=b")),
            (None, "xtoken=a", None),
            (None, "token=a%62c", Some("a%62c")),
            (Some("Bearer "), "", None),
            (Some("Bearer    "), "", None),
            (Some("Bearer   t0k  "), "", Some("t0k")),
        ] {
            assert_eq!(
                extract(authorization, query, None).as_deref(),
                expected,
                "{authorization:?} {query:?}"
            );
        }
    }

    #[test]
    fn extract_bearer_scheme_is_case_insensitive() {
        assert_eq!(
            extract(Some("bearer t0k"), "", None),
            Some("t0k".to_string())
        );
        assert_eq!(
            extract(Some("BEARER t0k"), "", None),
            Some("t0k".to_string())
        );
    }

    #[test]
    fn extract_tokens_collects_every_ralph_token_cookie() {
        assert_eq!(
            extract_tokens(
                None,
                "",
                &["a=1; ralph_token=w", "ralph_token=t0k"],
                "ralph_token"
            ),
            vec!["w".to_string(), "t0k".to_string()]
        );
        assert_eq!(
            extract_tokens(None, "", &["ralph_token=w; ralph_token=t0k"], "ralph_token"),
            vec!["w".to_string(), "t0k".to_string()]
        );
    }

    #[test]
    fn extract_tokens_header_and_query_stay_single_and_ahead_of_cookies() {
        assert_eq!(
            extract_tokens(
                Some("Bearer h"),
                "token=q",
                &["ralph_token=c"],
                "ralph_token"
            ),
            vec!["h".to_string()]
        );
        assert_eq!(
            extract_tokens(None, "token=q", &["ralph_token=c"], "ralph_token"),
            vec!["q".to_string()]
        );
    }

    #[test]
    fn extract_tokens_unquotes_cookie_values_and_skips_empty_ones() {
        for (header, expected) in [
            ("ralph_token=\"t0k\"", vec!["t0k"]),
            ("ralph_token=", vec![]),
            ("ralph_token=\"\"", vec![]),
        ] {
            assert_eq!(
                extract_tokens(None, "", &[header], "ralph_token"),
                expected,
                "{header}"
            );
        }
    }

    #[test]
    fn extract_tokens_reads_only_the_named_cookie() {
        for (header, expected) in [
            ("ralph_token_8080=t0k", vec!["t0k"]),
            ("a=1; ralph_token_8080=t0k; b=2", vec!["t0k"]),
            ("ralph_token_8081=t0k", vec![]),
            ("ralph_token=t0k", vec![]),
            ("ralph_token_80800=t0k", vec![]),
            ("other_ralph_token_8080=t0k", vec![]),
        ] {
            assert_eq!(
                extract_tokens(None, "", &[header], "ralph_token_8080"),
                expected,
                "{header}"
            );
        }
    }

    #[test]
    fn cookie_name_carries_the_port() {
        assert_eq!(cookie_name(8080), "ralph_token_8080");
        assert_ne!(cookie_name(8080), cookie_name(8081));
    }
}
