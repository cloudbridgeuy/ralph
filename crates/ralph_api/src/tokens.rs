use std::fmt;

use crate::roles::{role_lines, Theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorSpec {
    Ansi(u8),
    Rgb(Rgb),
    Role(&'static str),
}

pub struct Slot {
    pub name: String,
    pub color: ColorSpec,
}

pub struct TokensInput<'a> {
    pub font: &'a str,
    pub ansi_dark: &'a [Rgb; 16],
    pub ansi_light: &'a [Rgb; 16],
    pub slots: &'a [Slot],
}

const MAX_ANSI: u8 = 15;

fn quotes_balanced(text: &str) -> bool {
    let mut open: Option<char> = None;
    for c in text.chars() {
        match (c, open) {
            ('"' | '\'', None) => open = Some(c),
            ('"' | '\'', Some(q)) if q == c => open = None,
            _ => {}
        }
    }
    open.is_none()
}

fn sanitize_font(font: &str) -> String {
    let kept: String = font
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    ';' | '{' | '}' | '<' | '>' | '\\' | '/' | '*' | '(' | ')' | '[' | ']'
                )
        })
        .collect();
    let balanced = if quotes_balanced(&kept) {
        kept
    } else {
        kept.chars().filter(|c| !matches!(c, '"' | '\'')).collect()
    };
    balanced.trim().to_string()
}

fn slot_line(slot: &Slot) -> Option<String> {
    match slot.color {
        ColorSpec::Ansi(n) if n <= MAX_ANSI => {
            Some(format!("  --r-{}: var(--r-ansi-{n});\n", slot.name))
        }
        ColorSpec::Ansi(_) => None,
        ColorSpec::Rgb(rgb) => Some(format!("  --r-{}: {rgb};\n", slot.name)),
        ColorSpec::Role(role) => Some(format!("  --r-{}: var(--r-{role});\n", slot.name)),
    }
}

fn ansi_lines(table: &[Rgb; 16], indent: &str) -> String {
    table
        .iter()
        .enumerate()
        .map(|(i, rgb)| format!("{indent}--r-ansi-{i}: {rgb};\n"))
        .collect()
}

fn theme_block(name: &str, theme: Theme, table: &[Rgb; 16], slots: &[Slot]) -> String {
    let slot_lines: String = slots.iter().filter_map(slot_line).collect();
    format!(
        "[data-theme=\"{name}\"] {{\n{}{}{slot_lines}}}\n",
        ansi_lines(table, "  "),
        role_lines(theme, "  ")
    )
}

pub fn tokens_css(input: &TokensInput) -> String {
    let mut css = String::from(":root {\n");
    css.push_str(&format!("  --r-font: {};\n", sanitize_font(input.font)));
    css.push_str(&ansi_lines(input.ansi_dark, "  "));
    css.push_str(&role_lines(Theme::Dark, "  "));
    css.extend(input.slots.iter().filter_map(slot_line));
    css.push_str("}\n@media (prefers-color-scheme: light) {\n  :root {\n");
    css.push_str(&ansi_lines(input.ansi_light, "    "));
    css.push_str(&role_lines(Theme::Light, "    "));
    css.push_str("  }\n}\n");
    css.push_str(&theme_block(
        "dark",
        Theme::Dark,
        input.ansi_dark,
        input.slots,
    ));
    css.push_str(&theme_block(
        "light",
        Theme::Light,
        input.ansi_light,
        input.slots,
    ));
    css
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(base: u8) -> [Rgb; 16] {
        std::array::from_fn(|i| {
            let v = base + i as u8;
            Rgb { r: v, g: v, b: v }
        })
    }

    #[test]
    fn role_slot_references_the_role_variable() {
        let css = render("x", &[slot("status-base-bg", ColorSpec::Role("surface"))]);
        assert!(css.contains("  --r-status-base-bg: var(--r-surface);\n"));
    }

    fn slot(name: &str, color: ColorSpec) -> Slot {
        Slot {
            name: name.to_string(),
            color,
        }
    }

    fn render(font: &str, slots: &[Slot]) -> String {
        let dark = table(0);
        let light = table(100);
        tokens_css(&TokensInput {
            font,
            ansi_dark: &dark,
            ansi_light: &light,
            slots,
        })
    }

    #[test]
    fn golden_output() {
        let dark = [Rgb { r: 1, g: 2, b: 3 }; 16];
        let light = [Rgb {
            r: 255,
            g: 254,
            b: 253,
        }; 16];
        let slots = [
            slot("bg", ColorSpec::Rgb(Rgb { r: 0, g: 0, b: 0 })),
            slot("accent", ColorSpec::Ansi(3)),
        ];
        let css = tokens_css(&TokensInput {
            font: "monospace",
            ansi_dark: &dark,
            ansi_light: &light,
            slots: &slots,
        });
        let mut expected = String::from(":root {\n  --r-font: monospace;\n");
        for i in 0..16 {
            expected.push_str(&format!("  --r-ansi-{i}: #010203;\n"));
        }
        expected.push_str(&role_lines(Theme::Dark, "  "));
        expected.push_str("  --r-bg: #000000;\n  --r-accent: var(--r-ansi-3);\n}\n");
        expected.push_str("@media (prefers-color-scheme: light) {\n  :root {\n");
        for i in 0..16 {
            expected.push_str(&format!("    --r-ansi-{i}: #fffefd;\n"));
        }
        expected.push_str(&role_lines(Theme::Light, "    "));
        expected.push_str("  }\n}\n[data-theme=\"dark\"] {\n");
        for i in 0..16 {
            expected.push_str(&format!("  --r-ansi-{i}: #010203;\n"));
        }
        expected.push_str(&role_lines(Theme::Dark, "  "));
        expected.push_str("  --r-bg: #000000;\n  --r-accent: var(--r-ansi-3);\n");
        expected.push_str("}\n[data-theme=\"light\"] {\n");
        for i in 0..16 {
            expected.push_str(&format!("  --r-ansi-{i}: #fffefd;\n"));
        }
        expected.push_str(&role_lines(Theme::Light, "  "));
        expected.push_str("  --r-bg: #000000;\n  --r-accent: var(--r-ansi-3);\n");
        expected.push_str("}\n");
        assert_eq!(css, expected);
        assert!(css.starts_with(":root {\n  --r-font: monospace;\n  --r-ansi-0: #010203;\n"));
        assert!(css.ends_with("  --r-bg: #000000;\n  --r-accent: var(--r-ansi-3);\n}\n"));
    }

    #[test]
    fn ansi_out_of_range_emits_nothing() {
        let css = render("x", &[slot("nope", ColorSpec::Ansi(16))]);
        assert!(!css.contains("--r-nope"));
        assert!(!css.contains("--r-ansi-16"));
        assert_eq!(css, render("x", &[]));
    }

    #[test]
    fn font_cannot_break_out() {
        for (font, kept) in [
            ("a; } body { x: y", "a  body  x: y"),
            ("a\n\r\t<b>\\c\u{7}", "abc"),
            ("  Fira Code  ", "Fira Code"),
            ("Fira /* x", "Fira  x"),
            ("foo(", "foo"),
            ("a)[0]", "a0"),
            ("\"Fira Code", "Fira Code"),
            ("'a\" b", "a b"),
            (
                "\"Fira Code\", 'Menlo', monospace",
                "\"Fira Code\", 'Menlo', monospace",
            ),
        ] {
            let css = render(font, &[]);
            let line = css.lines().find(|l| l.contains("--r-font")).unwrap();
            assert_eq!(line, format!("  --r-font: {kept};"), "{font:?}");
            assert_eq!(css.matches('{').count(), 5, "{font:?}");
            assert_eq!(css.matches('}').count(), 5, "{font:?}");
        }
    }
}
