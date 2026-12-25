#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Theme {
    Dark,
    Light,
}

enum Pct {
    Lit(u8),
    Var(&'static str),
}

enum Value {
    Var(&'static str),
    Heading(&'static str),
    Mix {
        a: &'static str,
        pct: Pct,
        b: &'static str,
    },
}

struct Picks {
    bg: &'static str,
    ink: &'static str,
    ink_strong: &'static str,
    accent: &'static str,
    bad: &'static str,
    tone_k: u8,
    head_k: u8,
}

const DARK: Picks = Picks {
    bg: "ansi-0",
    ink: "ansi-7",
    ink_strong: "ansi-15",
    accent: "ansi-12",
    bad: "ansi-9",
    tone_k: 100,
    head_k: 62,
};

const LIGHT: Picks = Picks {
    bg: "ansi-8",
    ink: "ansi-7",
    ink_strong: "ansi-7",
    accent: "ansi-4",
    bad: "ansi-1",
    tone_k: 62,
    head_k: 50,
};

const fn ink_in_bg(pct: u8) -> Value {
    Value::Mix {
        a: "ink",
        pct: Pct::Lit(pct),
        b: "bg",
    }
}

const fn tone(ansi: &'static str) -> Value {
    Value::Mix {
        a: ansi,
        pct: Pct::Var("tone-k"),
        b: "ink",
    }
}

const ROLES: [(&str, Value); 19] = [
    ("bg", Value::Var("bg-src")),
    ("ink", Value::Var("ink-src")),
    ("ink-strong", Value::Var("ink-strong-src")),
    ("muted", ink_in_bg(62)),
    ("faint", ink_in_bg(42)),
    ("line", ink_in_bg(14)),
    ("line-strong", ink_in_bg(30)),
    ("surface", ink_in_bg(5)),
    ("hover", ink_in_bg(9)),
    ("accent", Value::Var("accent-src")),
    (
        "selected",
        Value::Mix {
            a: "accent",
            pct: Pct::Lit(16),
            b: "bg",
        },
    ),
    ("ok", tone("ansi-2")),
    ("warn", tone("ansi-3")),
    ("info", tone("ansi-6")),
    ("bad", Value::Var("bad-src")),
    (
        "code-keyword",
        Value::Mix {
            a: "ansi-5",
            pct: Pct::Lit(50),
            b: "ink",
        },
    ),
    ("h1", Value::Heading("heading1")),
    ("h2", Value::Heading("heading2")),
    ("h3", Value::Heading("heading3")),
];

fn picks(theme: Theme) -> &'static Picks {
    match theme {
        Theme::Dark => &DARK,
        Theme::Light => &LIGHT,
    }
}

fn render_value(value: &Value) -> String {
    match value {
        Value::Var(name) => format!("var(--r-{name})"),
        Value::Heading(slot) => format!(
            "color-mix(in srgb, var(--r-{slot}, var(--r-ink)) var(--r-head-k), var(--r-ink))"
        ),
        Value::Mix { a, pct, b } => {
            let pct = match pct {
                Pct::Lit(n) => format!("{n}%"),
                Pct::Var(name) => format!("var(--r-{name})"),
            };
            format!("color-mix(in srgb, var(--r-{a}) {pct}, var(--r-{b}))")
        }
    }
}

pub(crate) fn role_names() -> impl Iterator<Item = &'static str> {
    ROLES.iter().map(|(name, _)| *name)
}

pub(crate) fn role_lines(theme: Theme, indent: &str) -> String {
    let p = picks(theme);
    let pick_lines = [
        ("bg-src", format!("var(--r-{})", p.bg)),
        ("ink-src", format!("var(--r-{})", p.ink)),
        ("ink-strong-src", format!("var(--r-{})", p.ink_strong)),
        ("accent-src", format!("var(--r-{})", p.accent)),
        ("bad-src", format!("var(--r-{})", p.bad)),
        ("tone-k", format!("{}%", p.tone_k)),
        ("head-k", format!("{}%", p.head_k)),
    ];
    let picks_css = pick_lines
        .iter()
        .map(|(name, value)| format!("{indent}--r-{name}: {value};\n"));
    let roles_css = ROLES
        .iter()
        .map(|(name, value)| format!("{indent}--r-{name}: {};\n", render_value(value)));
    picks_css.chain(roles_css).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::Rgb;

    fn table_for(theme: Theme) -> [Rgb; 16] {
        let web = ralph_server::config::WebSection::default();
        let (name, entries) = match theme {
            Theme::Dark => ("ansi_dark", web.ansi_dark),
            Theme::Light => ("ansi_light", web.ansi_light),
        };
        ralph_server::config::parse_ansi_table(name, &entries)
            .unwrap()
            .map(|[r, g, b]| Rgb { r, g, b })
    }

    const THEMES: [Theme; 2] = [Theme::Dark, Theme::Light];

    fn mix(a: Rgb, pct: u8, b: Rgb) -> Rgb {
        let k = f64::from(pct) / 100.0;
        let ch = |x: u8, y: u8| (f64::from(x) * k + f64::from(y) * (1.0 - k)).round() as u8;
        Rgb {
            r: ch(a.r, b.r),
            g: ch(a.g, b.g),
            b: ch(a.b, b.b),
        }
    }

    fn lum(c: Rgb) -> f64 {
        let lin = |v: u8| {
            let s = f64::from(v) / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    fn contrast(a: Rgb, b: Rgb) -> f64 {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    fn pick_target(theme: Theme, name: &str) -> Option<&'static str> {
        let p = picks(theme);
        match name {
            "bg-src" => Some(p.bg),
            "ink-src" => Some(p.ink),
            "ink-strong-src" => Some(p.ink_strong),
            "accent-src" => Some(p.accent),
            "bad-src" => Some(p.bad),
            _ => None,
        }
    }

    fn heading_source(name: &str) -> Option<usize> {
        match name {
            "heading1" => Some(14),
            "heading2" => Some(12),
            "heading3" => Some(13),
            _ => None,
        }
    }

    fn resolve(theme: Theme, ansi: &[Rgb; 16], name: &str) -> Rgb {
        if let Some(n) = name.strip_prefix("ansi-") {
            return ansi[n.parse::<usize>().unwrap()];
        }
        if let Some(target) = pick_target(theme, name) {
            return resolve(theme, ansi, target);
        }
        let (_, value) = ROLES.iter().find(|(n, _)| *n == name).unwrap();
        match value {
            Value::Var(v) => resolve(theme, ansi, v),
            Value::Heading(slot) => {
                let ink = resolve(theme, ansi, "ink");
                let head = ansi[heading_source(slot).unwrap()];
                mix(head, picks(theme).head_k, ink)
            }
            Value::Mix { a, pct, b } => {
                let pct = match pct {
                    Pct::Lit(n) => *n,
                    Pct::Var("head-k") => picks(theme).head_k,
                    Pct::Var(_) => picks(theme).tone_k,
                };
                mix(resolve(theme, ansi, a), pct, resolve(theme, ansi, b))
            }
        }
    }

    fn role(theme: Theme, name: &str) -> Rgb {
        resolve(theme, &table_for(theme), name)
    }

    #[test]
    fn each_kind_of_role_formula_is_exact_in_both_themes() {
        for theme in THEMES {
            let css = role_lines(theme, "");
            for line in [
                "--r-muted: color-mix(in srgb, var(--r-ink) 62%, var(--r-bg));\n",
                "--r-ok: color-mix(in srgb, var(--r-ansi-2) var(--r-tone-k), var(--r-ink));\n",
                "--r-bg: var(--r-bg-src);\n",
                "--r-h1: color-mix(in srgb, var(--r-heading1, var(--r-ink)) var(--r-head-k), var(--r-ink));\n",
                "--r-h2: color-mix(in srgb, var(--r-heading2, var(--r-ink)) var(--r-head-k), var(--r-ink));\n",
                "--r-h3: color-mix(in srgb, var(--r-heading3, var(--r-ink)) var(--r-head-k), var(--r-ink));\n",
            ] {
                assert!(css.contains(line), "{theme:?} lacks {line}");
            }
        }
    }

    #[test]
    fn text_roles_are_readable_on_their_background() {
        for theme in THEMES {
            for (text, background) in [
                ("muted", "bg"),
                ("muted", "surface"),
                ("ink", "bg"),
                ("ink-strong", "bg"),
                ("ok", "bg"),
                ("warn", "bg"),
                ("info", "bg"),
                ("bad", "bg"),
                ("accent", "bg"),
                ("h1", "bg"),
                ("h2", "bg"),
                ("h3", "bg"),
            ] {
                let ratio = contrast(role(theme, text), role(theme, background));
                assert!(ratio >= 4.5, "{theme:?} {text} on {background}: {ratio:.2}");
            }
        }
    }

    fn tint_percent(css: &str, tone: &str, role: &str) -> Option<u8> {
        let head = format!("\nr-pill[tone=\"{tone}\"] {{\n");
        let start = css.find(&head)? + head.len();
        let body = &css[start..start + css[start..].find('}')?];
        let prefix = format!("color-mix(in srgb, var(--r-{role}) ");
        let from = body.find(&prefix)? + prefix.len();
        let digits: String = body[from..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let rest = &body[from + digits.len()..];
        rest.starts_with("%, var(--r-bg))")
            .then(|| digits.parse().ok())?
    }

    #[test]
    fn tones_are_readable_on_their_tinted_pill_fill() {
        let css = crate::assets::APP_CSS;
        let mut report = String::new();
        let mut failed = false;
        for theme in THEMES {
            let bg = role(theme, "bg");
            for (tone, name) in [
                ("ok", "ok"),
                ("bad", "bad"),
                ("warn", "warn"),
                ("info", "info"),
                ("accent", "accent"),
                ("neutral", "muted"),
            ] {
                let Some(pct) = tint_percent(css, tone, name) else {
                    failed = true;
                    report.push_str(&format!("{theme:?} {tone}: no fill in its r-pill rule\n"));
                    continue;
                };
                let text = role(theme, name);
                let c = contrast(text, mix(text, pct, bg));
                failed |= c < 4.5;
                report.push_str(&format!("{theme:?} {tone} @{pct}%: {c:.2}\n"));
            }
        }
        assert!(!failed, "{report}");
    }

    #[test]
    fn info_and_accent_resolve_to_different_colours_in_both_themes() {
        for theme in THEMES {
            assert_ne!(role(theme, "info"), role(theme, "accent"), "{theme:?}");
        }
    }

    fn syntax_colours(css: &str) -> Vec<(String, String)> {
        css.split("\nr-code .t-")
            .skip(1)
            .filter_map(|rest| {
                let (scope, body) = rest.split_once(" {\n")?;
                let body = &body[..body.find('}')?];
                let name = body.split("color: var(--r-").nth(1)?.split(')').next()?;
                Some((scope.to_string(), name.to_string()))
            })
            .collect()
    }

    #[test]
    fn syntax_colours_are_readable_on_the_code_surface() {
        let scopes = syntax_colours(crate::assets::APP_CSS);
        assert_eq!(scopes.len(), 12, "{scopes:?}");
        for (scope, name) in &scopes {
            assert!(role_names().any(|r| r == name), ".t-{scope} reads {name}");
        }
        for (scope, name) in [("diff.t-inserted", "ok"), ("diff.t-deleted", "bad")] {
            assert!(
                scopes.contains(&(scope.to_string(), name.to_string())),
                ".t-{scope} does not read {name}"
            );
        }
        let mut report = String::new();
        let mut failed = false;
        for theme in THEMES {
            let surface = role(theme, "surface");
            for (scope, name) in &scopes {
                let c = contrast(role(theme, name), surface);
                failed |= c < 4.5;
                report.push_str(&format!("{theme:?} .t-{scope} ({name}): {c:.2}\n"));
            }
        }
        assert!(!failed, "{report}");
    }

    #[test]
    fn contrast_of_black_on_white_is_21() {
        let white = Rgb {
            r: 255,
            g: 255,
            b: 255,
        };
        let black = Rgb { r: 0, g: 0, b: 0 };
        assert!((contrast(white, black) - 21.0).abs() < 1e-9);
    }
}
