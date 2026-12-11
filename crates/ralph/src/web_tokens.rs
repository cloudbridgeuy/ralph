use crate::config::terminal_rgb;
use crate::markdown::{Palette, RolePalette, ThemeRole};
use crate::theme_slots::{resolve_slots, SlotTable};
use crate::{diff_theme, input_theme, tool_theme};
use ralph_api::{tokens_css, ColorSpec, Rgb, Slot, TokensInput};
use ralph_server::config::{parse_ansi_table, AppConfig, ThemeSection};
use std::collections::BTreeMap;
use termimad::crossterm::style::Color;

const FIRST_EXTENDED: u8 = 16;

pub(crate) fn color_spec(color: Color) -> Option<ColorSpec> {
    let named = |index: u8| Some(ColorSpec::Ansi(index));
    match color {
        Color::Rgb { r, g, b } => Some(ColorSpec::Rgb(Rgb { r, g, b })),
        Color::AnsiValue(n) if n < FIRST_EXTENDED => named(n),
        Color::AnsiValue(_) => {
            let [r, g, b, _] = terminal_rgb(color);
            Some(ColorSpec::Rgb(Rgb { r, g, b }))
        }
        Color::Reset => None,
        Color::Black => named(0),
        Color::DarkRed => named(1),
        Color::DarkGreen => named(2),
        Color::DarkYellow => named(3),
        Color::DarkBlue => named(4),
        Color::DarkMagenta => named(5),
        Color::DarkCyan => named(6),
        Color::Grey => named(7),
        Color::DarkGrey => named(8),
        Color::Red => named(9),
        Color::Green => named(10),
        Color::Yellow => named(11),
        Color::Blue => named(12),
        Color::Magenta => named(13),
        Color::Cyan => named(14),
        Color::White => named(15),
    }
}

fn palette_entries(palette: &Palette) -> [(&'static str, Option<Color>); 3] {
    [
        ("heading1", palette.headings[0]),
        ("heading2", palette.headings[1]),
        ("heading3", palette.headings[2]),
    ]
}

fn palette_slots(palette: &Palette) -> Vec<Slot> {
    palette_entries(palette)
        .into_iter()
        .filter_map(|(name, color)| {
            Some(Slot {
                name: name.to_string(),
                color: color_spec(color?)?,
            })
        })
        .collect()
}

fn group_slots(
    group: &str,
    section: &str,
    defaults: &SlotTable,
    user: &BTreeMap<String, String>,
) -> Vec<Slot> {
    let (colors, _) = resolve_slots(section, defaults, user);
    defaults
        .iter()
        .zip(colors)
        .filter_map(|((key, _), color)| {
            Some(Slot {
                name: format!("{group}-{}", key.replace('_', "-")),
                color: color_spec(color)?,
            })
        })
        .collect()
}

pub(crate) fn theme_slots(theme: &ThemeSection) -> Vec<Slot> {
    let (palette, _) = theme.assistant.palette(ThemeRole::Assistant);
    let mut slots = palette_slots(&palette);
    slots.extend(group_slots(
        "diff",
        "theme.diff",
        &diff_theme::DEFAULTS,
        &theme.diff.colors,
    ));
    slots.extend(group_slots(
        "input",
        "theme.input",
        &input_theme::DEFAULTS,
        &theme.input.colors,
    ));
    slots.extend(group_slots(
        "tools",
        "theme.tools",
        &tool_theme::DEFAULTS,
        &theme.tools.colors,
    ));
    slots
}

pub(crate) fn ansi_table(name: &str, entries: &[String]) -> Result<[Rgb; 16], String> {
    parse_ansi_table(name, entries).map(|table| table.map(|[r, g, b]| Rgb { r, g, b }))
}

pub(crate) fn render_tokens(config: &AppConfig) -> Result<String, String> {
    let ansi_dark = ansi_table("ansi_dark", &config.web.ansi_dark)?;
    let ansi_light = ansi_table("ansi_light", &config.web.ansi_light)?;
    let slots = theme_slots(&config.theme);
    Ok(tokens_css(&TokensInput {
        font: &config.web.font,
        ansi_dark: &ansi_dark,
        ansi_light: &ansi_light,
        slots: &slots,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_server::config::WebSection;
    use std::collections::BTreeMap;

    fn find<'a>(slots: &'a [Slot], name: &str) -> Option<&'a ColorSpec> {
        slots
            .iter()
            .find(|slot| slot.name == name)
            .map(|slot| &slot.color)
    }

    fn position(slots: &[Slot], name: &str) -> Option<usize> {
        slots.iter().position(|slot| slot.name == name)
    }

    fn hex(color: Color) -> Option<String> {
        match color_spec(color) {
            Some(ColorSpec::Rgb(rgb)) => Some(rgb.to_string()),
            _ => None,
        }
    }

    #[test]
    fn named_colors_map_to_their_ansi_index() {
        let table = [
            (Color::Black, 0),
            (Color::DarkRed, 1),
            (Color::DarkGreen, 2),
            (Color::DarkYellow, 3),
            (Color::DarkBlue, 4),
            (Color::DarkMagenta, 5),
            (Color::DarkCyan, 6),
            (Color::Grey, 7),
            (Color::DarkGrey, 8),
            (Color::Red, 9),
            (Color::Green, 10),
            (Color::Yellow, 11),
            (Color::Blue, 12),
            (Color::Magenta, 13),
            (Color::Cyan, 14),
            (Color::White, 15),
        ];
        for (color, index) in table {
            assert_eq!(color_spec(color), Some(ColorSpec::Ansi(index)), "{color:?}");
        }
    }

    #[test]
    fn reset_has_no_variable() {
        assert_eq!(color_spec(Color::Reset), None);
    }

    #[test]
    fn rgb_passes_through() {
        assert_eq!(
            color_spec(Color::Rgb { r: 1, g: 2, b: 3 }),
            Some(ColorSpec::Rgb(Rgb { r: 1, g: 2, b: 3 }))
        );
    }

    #[test]
    fn ansi_values_below_sixteen_stay_variables() {
        assert_eq!(color_spec(Color::AnsiValue(0)), Some(ColorSpec::Ansi(0)));
        assert_eq!(color_spec(Color::AnsiValue(15)), Some(ColorSpec::Ansi(15)));
    }

    #[test]
    fn cube_and_grey_ramps_resolve_to_rgb() {
        assert_eq!(hex(Color::AnsiValue(16)).as_deref(), Some("#000000"));
        assert_eq!(hex(Color::AnsiValue(196)).as_deref(), Some("#ff0000"));
        assert_eq!(hex(Color::AnsiValue(231)).as_deref(), Some("#ffffff"));
        assert_eq!(hex(Color::AnsiValue(232)).as_deref(), Some("#080808"));
        assert_eq!(hex(Color::AnsiValue(255)).as_deref(), Some("#eeeeee"));
        assert_eq!(hex(Color::AnsiValue(21)).as_deref(), Some("#0000ff"));
    }

    #[test]
    fn assistant_emits_only_heading_colours() {
        let keys = [
            "bold",
            "italic",
            "quote",
            "table",
            "done",
            "blocked",
            "waiting",
            "pill_ok",
            "pill_bad",
            "pill_warn",
            "pill_info",
            "pill_accent",
        ];
        let mut config = AppConfig::default();
        for key in keys {
            config
                .theme
                .assistant
                .colors
                .insert(key.to_string(), "#112233".to_string());
        }
        let (palette, _) = config.theme.assistant.palette(ThemeRole::Assistant);
        let slots = palette_slots(&palette);
        let names: Vec<_> = slots.iter().map(|slot| slot.name.as_str()).collect();
        assert_eq!(names, ["heading1", "heading2", "heading3"]);
        let css = render_tokens(&config).unwrap();
        for key in keys {
            config
                .theme
                .assistant
                .colors
                .insert(key.to_string(), "#445566".to_string());
        }
        assert_eq!(css, render_tokens(&config).unwrap());
    }

    #[test]
    fn status_and_ui_overrides_leave_web_css_unchanged() {
        use crate::theme_slots::ResolveColors;
        use ralph_core::status_segments::Shade;

        let config: AppConfig = toml::from_str(
            r##"
            [theme.status]
            base_bg = "#010203"
            store_fg = "#040506"
            workers_fg = "#070809"
            watches_fg = "#0a0b0c"
            [theme.ui]
            rule = "#0d0e0f"
            spinner = "#101112"
        "##,
        )
        .unwrap();
        let (status, warnings) = config.theme.status.resolve();
        assert!(warnings.is_empty());
        for (shade, color) in [
            (Shade::BaseBg, Color::Rgb { r: 1, g: 2, b: 3 }),
            (Shade::StoreFg, Color::Rgb { r: 4, g: 5, b: 6 }),
            (Shade::WorkersFg, Color::Rgb { r: 7, g: 8, b: 9 }),
            (
                Shade::WatchesFg,
                Color::Rgb {
                    r: 10,
                    g: 11,
                    b: 12,
                },
            ),
        ] {
            assert_eq!(status.color(shade), color);
        }
        let (ui, warnings) = config.theme.ui.resolve();
        assert!(warnings.is_empty());
        assert_eq!(
            ui.rule,
            Color::Rgb {
                r: 13,
                g: 14,
                b: 15
            }
        );
        assert_eq!(
            ui.spinner,
            Color::Rgb {
                r: 16,
                g: 17,
                b: 18
            }
        );
        let default_css = render_tokens(&AppConfig::default()).unwrap();
        let custom_css = render_tokens(&config).unwrap();
        for css in [&default_css, &custom_css] {
            assert!(!css.contains("--r-status-"));
            assert!(!css.contains("--r-ui-"));
        }
        assert_eq!(default_css, custom_css);
    }

    #[test]
    fn default_heading2_is_ansi_blue() {
        let slots = theme_slots(&ThemeSection::default());
        assert_eq!(find(&slots, "heading2"), Some(&ColorSpec::Ansi(12)));
    }

    #[test]
    fn default_diff_background_is_rgb() {
        let slots = theme_slots(&ThemeSection::default());
        assert!(matches!(
            find(&slots, "diff-add-bg"),
            Some(ColorSpec::Rgb(_))
        ));
    }

    #[test]
    fn other_default_slots_keep_their_colors() {
        let slots = theme_slots(&ThemeSection::default());
        assert!(matches!(
            find(&slots, "diff-add-bg"),
            Some(ColorSpec::Rgb(_))
        ));
        assert_eq!(find(&slots, "heading2"), Some(&ColorSpec::Ansi(12)));
    }

    #[test]
    fn user_palette_override_wins() {
        let mut theme = ThemeSection::default();
        theme
            .assistant
            .colors
            .insert("heading1".to_string(), "#112233".to_string());
        let slots = theme_slots(&theme);
        assert_eq!(
            find(&slots, "heading1"),
            Some(&ColorSpec::Rgb(Rgb {
                r: 0x11,
                g: 0x22,
                b: 0x33
            }))
        );
    }

    #[test]
    fn user_group_override_wins() {
        let mut theme = ThemeSection::default();
        theme.diff.colors = BTreeMap::from([("add_fg".to_string(), "#010203".to_string())]);
        let slots = theme_slots(&theme);
        assert_eq!(
            find(&slots, "diff-add-fg"),
            Some(&ColorSpec::Rgb(Rgb { r: 1, g: 2, b: 3 }))
        );
    }

    #[test]
    fn slots_are_ordered_palette_then_groups() {
        let slots = theme_slots(&ThemeSection::default());
        let order: Vec<usize> = [
            "heading1",
            "heading3",
            "diff-add-fg",
            "input-suggestion",
            "tools-name",
        ]
        .iter()
        .filter_map(|name| position(&slots, name))
        .collect();
        assert_eq!(order.len(), 5);
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn palette_slots_only_include_headings() {
        let slots = theme_slots(&ThemeSection::default());
        let names: Vec<&str> = slots.iter().map(|slot| slot.name.as_str()).collect();
        let heading = names.iter().position(|name| *name == "heading1");
        assert_eq!(heading, Some(0));
        assert!(position(&slots, "heading3").is_some());
        assert!(position(&slots, "done").is_none());
        assert!(position(&slots, "pill-ok").is_none());
    }

    #[test]
    fn campbell_default_parses() {
        let table = ansi_table("ansi_dark", &WebSection::default().ansi_dark).unwrap();
        assert_eq!(table[0].to_string(), "#0c0c0c");
        assert_eq!(table[15].to_string(), "#f2f2f2");
    }

    #[test]
    fn wrong_length_is_an_error() {
        let entries = vec!["#000000".to_string(); 15];
        assert!(ansi_table("ansi_dark", &entries).is_err());
    }

    #[test]
    fn bad_entry_names_its_index() {
        let mut entries = vec!["#000000".to_string(); 16];
        entries[3] = "red".to_string();
        let error = ansi_table("ansi_dark", &entries).unwrap_err();
        assert!(error.contains('3'), "{error}");
        assert!(error.contains("red"), "{error}");
    }

    #[test]
    fn default_config_renders_tokens() {
        let css = render_tokens(&AppConfig::default()).unwrap();
        assert!(css.starts_with(
            ":root {\n  --r-font: \"Geist Mono\", ui-monospace, Menlo, monospace;\n  --r-ansi-0: #0c0c0c;"
        ));
        assert!(css.contains("@media (prefers-color-scheme: light)"));
        assert!(css.contains("--r-heading2: var(--r-ansi-12);"));
    }

    #[test]
    fn default_config_matches_the_golden() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/golden/tokens_default.css");
        let actual = render_tokens(&AppConfig::default()).unwrap();
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            std::fs::write(&path, &actual).unwrap();
            return;
        }
        let expected = std::fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!(
                "golden {} is missing ({error}); run with UPDATE_GOLDEN=1 to create it",
                path.display()
            )
        });
        assert!(
            expected == actual,
            "golden {} differs; run with UPDATE_GOLDEN=1 after review.\nactual:\n{actual}",
            path.display()
        );
    }

    #[test]
    fn default_tokens_omit_the_palette_slots_no_asset_reads() {
        let css = render_tokens(&AppConfig::default()).unwrap();
        let emitted: Vec<&str> = [
            "inline-code",
            "inline-code-bg",
            "bullet",
            "link",
            "url",
            "memory-ref",
            "border",
        ]
        .into_iter()
        .filter(|name| css.contains(&format!("--r-{name}:")))
        .collect();
        assert!(emitted.is_empty(), "still emitted: {emitted:?}");
    }

    #[test]
    fn a_user_link_colour_loads_and_the_web_ignores_it() {
        let mut theme = ThemeSection::default();
        theme
            .assistant
            .colors
            .insert("link".to_string(), "#112233".to_string());
        let (palette, _) = theme.assistant.palette(ThemeRole::Assistant);
        assert_eq!(
            palette.link,
            Some(Color::Rgb {
                r: 0x11,
                g: 0x22,
                b: 0x33
            })
        );
        assert_eq!(find(&theme_slots(&theme), "link"), None);
    }

    #[test]
    fn bad_web_table_is_an_error() {
        let mut config = AppConfig::default();
        config.web.ansi_dark.pop();
        let error = render_tokens(&config).unwrap_err();
        assert!(error.contains("ansi_dark"), "{error}");
    }
}
