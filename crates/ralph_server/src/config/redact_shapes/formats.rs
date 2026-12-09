use super::charset;

const TOTAL_MAX: usize = 64;
const REF_SEGMENTS_MAX: usize = 3;
const SLASH_MODEL_PARTS_MAX: usize = 2;
const SIZE_DIGITS_MAX: usize = 3;
const TAG_DIGITS_MAX: usize = 3;
const LATEST_TAG: &str = "latest";
const FRACTION_DIGITS_MAX: usize = 9;
const DATE_PATTERN: &[u8] = b"dddd-dd-dd";
const TIME_PATTERN: &[u8] = b"dd:dd:dd";
const OFFSET_PATTERN: &[u8] = b"dd:dd";

fn is_name_part(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn is_short_digits(text: &str) -> bool {
    (1..=TAG_DIGITS_MAX).contains(&text.len()) && text.chars().all(|c| c.is_ascii_digit())
}

fn is_size_tag(text: &str) -> bool {
    let Some(number) = text.strip_suffix('b') else {
        return false;
    };
    match number.split_once('.') {
        Some((whole, fraction)) => is_short_digits(whole) && is_short_digits(fraction),
        None => is_short_digits(number),
    }
}

fn is_tag(text: &str) -> bool {
    text == LATEST_TAG || is_short_digits(text) || is_size_tag(text)
}

fn is_segment(text: &str) -> bool {
    match text.split_once(':') {
        Some((name, tag)) => is_name_part(name) && is_tag(tag),
        None => is_name_part(text),
    }
}

fn whole_ok(text: &str) -> bool {
    text.len() <= TOTAL_MAX && !text.contains("..") && charset::pieces_ok(text)
}

pub fn is_model_id(text: &str) -> bool {
    whole_ok(text) && is_segment(text)
}

pub fn is_model_slash(text: &str) -> bool {
    whole_ok(text)
        && text.split('/').count() <= SLASH_MODEL_PARTS_MAX
        && text.split('/').all(is_segment)
}

fn is_size_suffix(text: &str) -> bool {
    let Some(inner) = text.strip_suffix(']') else {
        return false;
    };
    let Some((digits, unit)) = inner.split_at_checked(inner.len().saturating_sub(1)) else {
        return false;
    };
    (1..=SIZE_DIGITS_MAX).contains(&digits.len())
        && digits.chars().all(|c| c.is_ascii_digit())
        && matches!(unit, "k" | "m")
}

pub fn is_model_alias(text: &str) -> bool {
    let (stem, suffix) = match text.split_once('[') {
        Some((stem, suffix)) => (stem, Some(suffix)),
        None => (text, None),
    };
    is_model_id(stem) && suffix.is_none_or(is_size_suffix)
}

fn is_ref_segment(text: &str) -> bool {
    is_segment(text) && !text.contains(':') && !text.ends_with(".lock") && !text.ends_with('.')
}

pub fn is_git_ref(text: &str) -> bool {
    whole_ok(text)
        && text.split('/').count() <= REF_SEGMENTS_MAX
        && text.split('/').all(is_ref_segment)
}

fn matches_pattern(text: &[u8], pattern: &[u8]) -> bool {
    text.len() == pattern.len()
        && text.iter().zip(pattern).all(|(byte, shape)| match shape {
            b'd' => byte.is_ascii_digit(),
            literal => byte == literal,
        })
}

fn field_in(bytes: &[u8], range: std::ops::RangeInclusive<u8>) -> bool {
    match bytes {
        [tens, ones] => match ((*tens as char).to_digit(10), (*ones as char).to_digit(10)) {
            (Some(tens), Some(ones)) => u8::try_from(tens * 10 + ones)
                .map(|value| range.contains(&value))
                .unwrap_or(false),
            _ => false,
        },
        _ => false,
    }
}

fn fraction_len(rest: &[u8]) -> Option<usize> {
    match rest.first() {
        Some(b'.') => {
            let digits = rest[1..].iter().take_while(|b| b.is_ascii_digit()).count();
            (1..=FRACTION_DIGITS_MAX)
                .contains(&digits)
                .then_some(digits + 1)
        }
        _ => Some(0),
    }
}

fn is_offset(rest: &[u8]) -> bool {
    match rest {
        [] | [b'Z'] => true,
        [b'+' | b'-', tail @ ..] => {
            matches_pattern(tail, OFFSET_PATTERN)
                && field_in(&tail[0..2], 0..=23)
                && field_in(&tail[3..5], 0..=59)
        }
        _ => false,
    }
}

fn is_time(text: &[u8], allow_offset: bool) -> bool {
    let Some((clock, rest)) = text.split_at_checked(TIME_PATTERN.len()) else {
        return false;
    };
    let Some(fraction) = fraction_len(rest) else {
        return false;
    };
    let tail = &rest[fraction..];
    matches_pattern(clock, TIME_PATTERN)
        && field_in(&clock[0..2], 0..=23)
        && field_in(&clock[3..5], 0..=59)
        && field_in(&clock[6..8], 0..=60)
        && if allow_offset {
            is_offset(tail)
        } else {
            tail.is_empty()
        }
}

pub fn is_datetime(text: &str) -> bool {
    let bytes = text.as_bytes();
    if is_time(bytes, false) {
        return true;
    }
    let Some((date, rest)) = bytes.split_at_checked(DATE_PATTERN.len()) else {
        return false;
    };
    if !matches_pattern(date, DATE_PATTERN)
        || !field_in(&date[5..7], 1..=12)
        || !field_in(&date[8..10], 1..=31)
    {
        return false;
    }
    match rest {
        [] => true,
        [b'T' | b't' | b' ', time @ ..] => is_time(time, true),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_is_two_digits_inside_the_range() {
        assert!(field_in(b"00", 0..=23));
        assert!(field_in(b"23", 0..=23));
        assert!(!field_in(b"24", 0..=23));
        for bytes in [&b"1x"[..], b"x1", b"/9", b":0", b"\xff1", b"1", b"123", b""] {
            assert!(!field_in(bytes, 0..=99), "{bytes:?}");
        }
    }

    #[test]
    fn a_slash_model_is_one_or_two_names() {
        for text in ["gpt-5.1-codex-max", "openai/gpt-6.1-sol", "a/b", "x:1"] {
            assert!(is_model_slash(text), "{text}");
        }
        for text in [
            "a/b/c", "", "/", "a/", "/a", "a//b", "../x", "a/../b", "a b", "a~b", "a@b", "~",
            "opus[1m]",
        ] {
            assert!(!is_model_slash(text), "{text}");
        }
        assert!(!is_model_slash(&"a".repeat(65)));
        assert!(!is_model_slash("openai/AbCdEf0123456789"));
    }

    #[test]
    fn a_model_alias_is_a_name_with_an_optional_size() {
        for text in [
            "opus",
            "opus[1m]",
            "sonnet[200k]",
            "opus[999m]",
            "claude-opus-4-1-20250805",
        ] {
            assert!(is_model_alias(text), "{text}");
        }
        for text in [
            "opus[1m]x",
            "opus[ghp_x]",
            "opus[1x]",
            "opus[]",
            "opus[1m",
            "opus[1234k]",
            "opus[1M]",
            "opus[1m][1m]",
            "[1m]",
            "a/b",
            "a b",
            "opus[1m ]",
            "opus[é]",
        ] {
            assert!(!is_model_alias(text), "{text}");
        }
    }

    #[test]
    fn a_git_ref_is_one_to_three_clean_segments() {
        for text in [
            "main",
            "origin/main",
            "release/1.2",
            "feature/foo-bar",
            "a/b/c",
        ] {
            assert!(is_git_ref(text), "{text}");
        }
        for text in [
            "a/b/c/d",
            "a/b.lock",
            "a./b",
            "a..b",
            "a//b",
            "a/",
            "/a",
            "",
            "../x",
            "~/x",
            "a:b@host",
            "a b",
            "\"main\"",
            "x.",
            "main.lock",
        ] {
            assert!(!is_git_ref(text), "{text}");
        }
        assert!(!is_git_ref(&"a".repeat(65)));
    }

    #[test]
    fn a_datetime_has_fixed_digit_positions() {
        for text in [
            "1979-05-27T07:32:00Z",
            "1979-05-27",
            "07:32:00",
            "07:32:00.5",
            "07:32:00.123456789",
            "1979-05-27 07:32:00",
            "1979-05-27t07:32:00+01:00",
            "1979-05-27T07:32:00.999999-08:00",
            "1979-05-27T07:32:00",
        ] {
            assert!(is_datetime(text), "{text}");
        }
        for text in [
            "",
            "2024-1-1",
            "2024-01-01T07:32:00Zsecret",
            "1979-05-27T07:32:00Z/x",
            "1979-05-27T07:32",
            "1979-05-27T07:32:00.Z",
            "07:32:00.1234567890",
            "1979-05-27T07:32:00+0100",
            "1979-05-27T07:32:00z",
            "1979-05-27  07:32:00",
            "07:32",
            "07:32:00Z",
            "１979-05-27",
            "hunter2",
        ] {
            assert!(!is_datetime(text), "{text}");
        }
        assert!(!is_datetime(&format!(
            "1979-05-27T07:32:00.{}Z",
            "1".repeat(30)
        )));
    }
}
