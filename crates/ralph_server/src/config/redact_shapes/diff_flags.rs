use FlagValue::{Bare, Count, Words};

const COUNT_DIGITS_MAX: usize = 4;
const SEPARATOR: &str = "--";

#[derive(Debug, Clone, Copy)]
enum FlagValue {
    Bare,
    Count,
    Words(&'static [&'static str]),
}

const BARE: &[FlagValue] = &[Bare];
const COUNT: &[FlagValue] = &[Count];
const BARE_OR_COUNT: &[FlagValue] = &[Bare, Count];

const LONG_FLAGS: &[(&str, &[FlagValue])] = &[
    ("abbrev", BARE_OR_COUNT),
    ("binary", BARE),
    ("break-rewrites", BARE_OR_COUNT),
    ("check", BARE),
    ("color", &[Bare, Words(&["always", "never", "auto"])]),
    (
        "color-moved",
        &[
            Bare,
            Words(&["no", "default", "plain", "blocks", "zebra", "dimmed-zebra"]),
        ],
    ),
    ("color-words", BARE),
    ("compact-summary", BARE),
    ("cumulative", BARE),
    ("default-prefix", BARE),
    (
        "diff-algorithm",
        &[Words(&[
            "patience",
            "minimal",
            "histogram",
            "myers",
            "default",
        ])],
    ),
    ("dirstat", BARE),
    ("exit-code", BARE),
    ("ext-diff", BARE),
    ("find-copies", BARE_OR_COUNT),
    ("find-copies-harder", BARE),
    ("find-renames", BARE_OR_COUNT),
    ("full-index", BARE),
    ("function-context", BARE),
    ("histogram", BARE),
    ("ignore-all-space", BARE),
    ("ignore-blank-lines", BARE),
    ("ignore-cr-at-eol", BARE),
    ("ignore-space-at-eol", BARE),
    ("ignore-space-change", BARE),
    (
        "ignore-submodules",
        &[Bare, Words(&["none", "untracked", "dirty", "all"])],
    ),
    ("indent-heuristic", BARE),
    ("inter-hunk-context", COUNT),
    ("irreversible-delete", BARE),
    ("merge-base", BARE),
    ("minimal", BARE),
    ("name-only", BARE),
    ("name-status", BARE),
    ("no-color", BARE),
    ("no-color-moved", BARE),
    ("no-ext-diff", BARE),
    ("no-indent-heuristic", BARE),
    ("no-patch", BARE),
    ("no-prefix", BARE),
    ("no-relative", BARE),
    ("no-renames", BARE),
    ("no-textconv", BARE),
    ("numstat", BARE),
    ("patch", BARE),
    ("patch-with-raw", BARE),
    ("patch-with-stat", BARE),
    ("patience", BARE),
    ("quiet", BARE),
    ("raw", BARE),
    ("relative", BARE),
    ("shortstat", BARE),
    ("stat", BARE_OR_COUNT),
    ("stat-count", COUNT),
    ("stat-graph-width", COUNT),
    ("stat-name-width", COUNT),
    ("stat-width", COUNT),
    ("submodule", &[Bare, Words(&["short", "log", "diff"])]),
    ("summary", BARE),
    ("text", BARE),
    ("textconv", BARE),
    ("unified", COUNT),
    (
        "word-diff",
        &[Bare, Words(&["color", "plain", "porcelain", "none"])],
    ),
    (
        "ws-error-highlight",
        &[Words(&["none", "default", "all", "context", "old", "new"])],
    ),
];

const SHORT_FLAGS: &[(char, &[FlagValue])] = &[
    ('B', BARE_OR_COUNT),
    ('C', BARE_OR_COUNT),
    ('M', BARE_OR_COUNT),
    ('R', BARE),
    ('U', COUNT),
    ('W', BARE),
    ('a', BARE),
    ('b', BARE),
    ('l', COUNT),
    ('p', BARE),
    ('s', BARE),
    ('u', BARE),
    ('w', BARE),
    ('z', BARE),
];

fn is_count(text: &str) -> bool {
    let digits = text.strip_suffix('%').unwrap_or(text);
    (1..=COUNT_DIGITS_MAX).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit())
}

fn value_ok(shapes: &[FlagValue], value: Option<&str>) -> bool {
    shapes.iter().any(|shape| match (shape, value) {
        (Bare, None) => true,
        (Count, Some(text)) => is_count(text),
        (Words(words), Some(text)) => words.contains(&text),
        _ => false,
    })
}

fn listed<K: PartialEq>(table: &[(K, &[FlagValue])], name: K, value: Option<&str>) -> bool {
    table
        .iter()
        .find(|(flag, _)| *flag == name)
        .is_some_and(|(_, shapes)| value_ok(shapes, value))
}

pub fn is_known_diff_arg(text: &str) -> bool {
    if text == SEPARATOR {
        return true;
    }
    if let Some(long) = text.strip_prefix(SEPARATOR) {
        return match long.split_once('=') {
            Some((name, value)) => listed(LONG_FLAGS, name, Some(value)),
            None => listed(LONG_FLAGS, long, None),
        };
    }
    let Some(short) = text.strip_prefix('-') else {
        return false;
    };
    let mut chars = short.chars();
    let Some(letter) = chars.next() else {
        return false;
    };
    let rest = chars.as_str();
    listed(SHORT_FLAGS, letter, (!rest.is_empty()).then_some(rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_flags_and_values_are_known() {
        for text in [
            "--",
            "--stat",
            "--stat=120",
            "-U3",
            "-M50%",
            "-M",
            "--color=always",
            "--find-renames=90%",
            "--ignore-submodules=dirty",
        ] {
            assert!(is_known_diff_arg(text), "{text}");
        }
    }

    #[test]
    fn unlisted_flags_values_and_words_are_unknown() {
        for text in [
            "",
            "-",
            "---",
            "monkey",
            "secrets",
            "--hunter-two",
            "--api-key=zzz9",
            "--secret=hunter2",
            "GH_TOKEN=abc",
            "--color=",
            "--unified",
            "-U",
            "-U12345",
            "-M50%%",
            "-wb",
            "--relative=src",
            "--output=/tmp/x",
            "--git-dir=/Users/me",
            "a@b",
        ] {
            assert!(!is_known_diff_arg(text), "{text}");
        }
    }

    #[test]
    fn every_long_flag_is_listed_once() {
        let mut names: Vec<_> = LONG_FLAGS.iter().map(|(name, _)| *name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), LONG_FLAGS.len());
    }
}
