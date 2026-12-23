use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

use ralph_core::attachment::attachment_paths;
use ralph_core::file_link::path_line;
use ralph_core::kitty::{
    cell_grid, clamp_placeholder_grid, encode_animation, encode_apc, encode_virtual,
    graphics_probe, graphics_query, graphics_reply, parse_image_markers, placeholder_rows,
    strip_kitty_apc, GraphicsReply, Metrics, Placement, Segment, TerminalSnapshot, ASSUMED_CELL_PX,
    GRAPHICS_QUERY_TIMEOUT,
};

use ralph_core::kitty_image::{prepare, prepare_animation};
use ralph_core::mermaid_fit::Room;
use ralph_core::stream::blocks::{Files, ImageFile};

use super::text::render_markdown;
use super::wrap::wrap_width;
use super::{RenderContext, Viewport};
use crate::chat::terminal::{poll_input, read_input, Input, PartialMode};
use crate::markdown::MarkdownTheme;
use ralph_server::disk_files::DiskFiles;

static NEXT_IMAGE_ID: AtomicU8 = AtomicU8::new(1);

fn next_image_id() -> u8 {
    NEXT_IMAGE_ID
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
            Some(if id == u8::MAX { 1 } else { id + 1 })
        })
        .unwrap_or(1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageSettings {
    pub placement: Placement,
}

static IMAGES: OnceLock<Option<ImageSettings>> = OnceLock::new();

pub fn enable_images(settings: Option<ImageSettings>) {
    let _ = IMAGES.set(settings);
}

pub fn enabled() -> Option<ImageSettings> {
    IMAGES.get().copied().flatten()
}

fn query_graphics(placement: Placement) -> Option<GraphicsReply> {
    let _raw = PartialMode::enter()?;
    let mut stdout = std::io::stdout();
    stdout
        .write_all(graphics_query(placement).as_bytes())
        .ok()?;
    stdout.flush().ok()?;
    let started = Instant::now();
    let mut bytes = Vec::new();
    loop {
        match graphics_reply(&bytes, placement) {
            GraphicsReply::Pending => {}
            decided => return Some(decided),
        }
        let remaining = GRAPHICS_QUERY_TIMEOUT.checked_sub(started.elapsed())?;
        let wait = libc::c_int::try_from(remaining.as_millis().max(1)).ok()?;
        match poll_input(wait) {
            Input::Ready => {
                let read = read_input();
                if read.is_empty() {
                    return None;
                }
                bytes.extend(read);
            }
            Input::Idle | Input::Closed => return None,
        }
    }
}

pub fn detect(color: bool) -> Option<ImageSettings> {
    let snapshot = TerminalSnapshot {
        stdin_tty: std::io::stdin().is_terminal(),
        stdout_tty: std::io::stdout().is_terminal(),
        color,
        tmux: std::env::var_os("TMUX").is_some(),
    };
    let placement = graphics_probe(&snapshot)?;
    (query_graphics(placement)? == GraphicsReply::Supported).then_some(ImageSettings { placement })
}

pub(crate) fn disk_image(path: &str) -> Option<ImageFile> {
    Some(DiskFiles.image(path))
}

pub(crate) fn lookup_in(files: &[ImageFile]) -> impl Fn(&str) -> Option<ImageFile> + '_ {
    |path| files.iter().find(|file| file.path == path).cloned()
}

fn fallback(alt: &str, path: &str) -> String {
    format!("[image: {alt} ({path})]\n")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageBounds {
    pub cols: u32,
    pub rows: u32,
    pub metrics: Option<Metrics>,
}

impl ImageBounds {
    pub fn current() -> Self {
        Self::from(Viewport::Live)
    }
}

pub(crate) fn mermaid_room(bounds: ImageBounds) -> Room {
    Room {
        cell_px: bounds.metrics.map_or(ASSUMED_CELL_PX, |m| {
            (
                (u32::from(m.x.get()) / u32::from(m.columns.get())).max(1),
                (u32::from(m.y.get()) / u32::from(m.rows.get())).max(1),
            )
        }),
        cols: bounds.cols,
        rows: bounds.rows,
    }
}

fn metrics_from_sample(sample: Option<crossterm::terminal::WindowSize>) -> Option<Metrics> {
    let sample = sample?;
    Some(Metrics {
        x: std::num::NonZeroU16::new(sample.width)?,
        y: std::num::NonZeroU16::new(sample.height)?,
        columns: std::num::NonZeroU16::new(sample.columns)?,
        rows: std::num::NonZeroU16::new(sample.rows)?,
    })
}

impl From<Viewport> for ImageBounds {
    fn from(viewport: Viewport) -> Self {
        let sample = match viewport {
            Viewport::Live => crossterm::terminal::window_size().ok(),
            Viewport::Measured(_) => None,
        };
        let (cols, rows) = match (viewport, sample.as_ref()) {
            (Viewport::Live, Some(size)) if size.columns > 0 && size.rows > 0 => {
                (size.columns, size.rows)
            }
            (Viewport::Live, _) => Viewport::unmeasured().termimad_size(),
            _ => viewport.termimad_size(),
        };
        Self {
            cols: wrap_width(cols.into()).try_into().unwrap_or(u32::MAX),
            rows: u32::from(rows.max(1)),
            metrics: metrics_from_sample(sample),
        }
    }
}

fn render_image(
    alt: &str,
    path: &str,
    lookup: &dyn Fn(&str) -> Option<ImageFile>,
    images: ImageSettings,
    bounds: ImageBounds,
) -> String {
    lookup(path)
        .and_then(|file| draw_image(&file, images, bounds))
        .unwrap_or_else(|| fallback(alt, path))
}

pub fn print_attachments(text: &str) {
    if let Some(images) = enabled() {
        print!(
            "{}",
            render_attachments(text, images, ImageBounds::current())
        );
    }
}

pub fn render_attachments(text: &str, images: ImageSettings, bounds: ImageBounds) -> String {
    attachment_paths(text)
        .iter()
        .filter_map(|path| draw_image(&disk_image(path)?, images, bounds))
        .collect()
}

pub fn draw_png(bytes: &[u8], images: ImageSettings, bounds: ImageBounds) -> Option<String> {
    if let Some(frames) = prepare_animation(bytes) {
        let grid = cell_grid(
            frames[0].image.size,
            bounds.metrics,
            bounds.cols,
            bounds.rows,
        );
        let grid = match images.placement {
            Placement::Direct => grid,
            Placement::Tmux => {
                let (cols, rows) = clamp_placeholder_grid((grid.cols, grid.rows));
                ralph_core::kitty::Grid { cols, rows, ..grid }
            }
        };
        let id = next_image_id();
        let encoded = encode_animation(&frames, id, grid, images.placement);
        let suffix = match images.placement {
            Placement::Direct => "\n".repeat(grid.rows as usize),
            Placement::Tmux => placeholder_rows(id, grid.cols, grid.rows),
        };
        return Some(encoded + &suffix);
    }
    let image = prepare(bytes)?;
    let grid = cell_grid(image.size, bounds.metrics, bounds.cols, bounds.rows);
    Some(match images.placement {
        Placement::Direct => {
            let newlines = (0..grid.rows).map(|_| '\n').collect::<String>();
            format!("{}{newlines}", encode_apc(&image, grid))
        }
        Placement::Tmux => {
            let (cols, rows) = clamp_placeholder_grid((grid.cols, grid.rows));
            let id = next_image_id();
            format!(
                "{}{}",
                encode_virtual(&image, id, cols, rows),
                placeholder_rows(id, cols, rows)
            )
        }
    })
}

fn draw_image(file: &ImageFile, images: ImageSettings, bounds: ImageBounds) -> Option<String> {
    let drawn = draw_png(file.bytes.as_deref()?, images, bounds)?;
    Some(drawn + &path_line(&file.shown))
}

pub fn render_with_markers(
    content: &str,
    images: ImageSettings,
    bounds: ImageBounds,
    lookup: &dyn Fn(&str) -> Option<ImageFile>,
    render_text: impl Fn(&str) -> String,
) -> String {
    let mut out = String::new();
    let mut after_image = false;
    for segment in parse_image_markers(content) {
        match segment {
            Segment::Text(text) => {
                let text = if after_image {
                    text.strip_prefix('\n').unwrap_or(&text)
                } else {
                    &text
                };
                after_image = false;
                out.push_str(&render_text(text));
            }
            Segment::Image { alt, path } => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&render_image(&alt, &path, lookup, images, bounds));
                after_image = true;
            }
        }
    }
    out
}

pub fn render_cell_display(
    ctx: &RenderContext<'_>,
    text: &str,
    markdown: &MarkdownTheme,
) -> String {
    match ctx.images {
        Some(images) if images.placement == Placement::Direct => {
            render_markdown(ctx, text, markdown)
        }
        _ => render_markdown(ctx, &strip_kitty_apc(text), markdown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SETTINGS: ImageSettings = ImageSettings {
        placement: Placement::Direct,
    };
    const BOUNDS: ImageBounds = ImageBounds {
        cols: 80,
        rows: 50,
        metrics: None,
    };

    fn sample(width: u16, height: u16, columns: u16, rows: u16) -> crossterm::terminal::WindowSize {
        crossterm::terminal::WindowSize {
            width,
            height,
            columns,
            rows,
        }
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&width.to_be_bytes());
        png.extend_from_slice(&height.to_be_bytes());
        png
    }

    fn measured_bounds(cols: u32, rows: u32) -> ImageBounds {
        ImageBounds {
            cols,
            rows,
            metrics: metrics_from_sample(Some(sample(1778, 2030, 127, 58))),
        }
    }

    #[test]
    fn direct_png_reserves_five_rows_before_the_path() {
        let file = ImageFile {
            path: "/probe.png".into(),
            shown: "/probe.png".into(),
            bytes: Some(png_bytes(842, 260)),
        };
        let out = draw_image(&file, SETTINGS, measured_bounds(37, 50)).unwrap();
        let image = out
            .strip_suffix(&path_line(std::path::Path::new("/probe.png")))
            .unwrap();
        let keys: Vec<_> = image.split(';').next().unwrap().split(',').collect();
        assert!(keys.contains(&"c=37"));
        assert!(keys.contains(&"C=1"));
        assert_eq!(image.matches('\n').count(), 5);
        assert!(image.ends_with("\x1b\\\n\n\n\n\n"));
        assert!(!keys.iter().any(|key| key.starts_with("r=")));
    }

    #[test]
    fn a_height_cap_never_forces_a_column() {
        let out = draw_png(&png_bytes(1, 1_000_000), SETTINGS, measured_bounds(80, 50)).unwrap();
        let keys: Vec<_> = out.split(';').next().unwrap().split(',').collect();
        assert!(keys.contains(&"r=50"));
        assert!(keys.contains(&"C=1"));
        assert_eq!(out.matches('\n').count(), 50);
        assert!(!keys.iter().any(|key| key.starts_with("c=")));
    }

    #[test]
    fn direct_gif_sizes_only_its_root() {
        let bytes = include_bytes!("../../tests/fixtures/guz1408-fox.gif");
        for (bounds, present, absent) in [
            (measured_bounds(37, 50), "c=37", "r="),
            (measured_bounds(80, 2), "r=2", "c="),
        ] {
            let out = draw_png(bytes, SETTINGS, bounds).unwrap();
            let controls: Vec<Vec<_>> = out
                .split("\x1b_G")
                .skip(1)
                .map(|command| command.split(';').next().unwrap().split(',').collect())
                .collect();
            let root = controls.iter().find(|keys| keys.contains(&"a=T")).unwrap();
            assert!(root.contains(&present));
            assert!(root.contains(&"C=1"));
            assert!(controls.iter().any(|keys| keys.contains(&"a=a")
                && keys.contains(&"r=1")
                && keys.contains(&"z=200")));
            assert_eq!(
                controls
                    .iter()
                    .filter(|keys| keys.contains(&"a=f") && keys.contains(&"z=200"))
                    .count(),
                5
            );
            assert!(!root.iter().any(|key| key.starts_with(absent)));
        }
    }

    #[test]
    fn measured_tmux_png_keeps_both_grid_dimensions() {
        for bounds in [measured_bounds(37, 50), measured_bounds(80, 2)] {
            let grid = cell_grid((842, 260), bounds.metrics, bounds.cols, bounds.rows);
            let (cols, rows) = clamp_placeholder_grid((grid.cols, grid.rows));
            let out = draw_png(
                &png_bytes(842, 260),
                ImageSettings {
                    placement: Placement::Tmux,
                },
                bounds,
            )
            .unwrap();
            assert!(out.contains(&format!("c={cols},r={rows}")));
            assert_eq!(out.matches('\u{10EEEE}').count(), (cols * rows) as usize);
            assert_eq!(out.matches('\n').count(), rows as usize);
        }
    }

    #[test]
    fn a_second_sample_replaces_startup_geometry() {
        let first = ImageBounds {
            cols: 37,
            rows: 50,
            metrics: metrics_from_sample(Some(sample(640, 384, 80, 24))),
        };
        let second = ImageBounds {
            metrics: metrics_from_sample(Some(sample(1778, 2030, 127, 58))),
            ..first
        };
        assert_eq!(
            cell_grid((842, 260), first.metrics, first.cols, first.rows).rows,
            6
        );
        assert_eq!(
            cell_grid((842, 260), second.metrics, second.cols, second.rows).rows,
            5
        );
    }

    #[test]
    fn a_padding_pixel_can_change_the_limiting_axis() {
        use ralph_core::kitty::Axis;
        let padded = cell_grid(
            (1400, 350),
            metrics_from_sample(Some(sample(1401, 350, 100, 10))),
            100,
            10,
        );
        let exact = cell_grid(
            (1400, 350),
            metrics_from_sample(Some(sample(1400, 350, 100, 10))),
            100,
            10,
        );
        assert_eq!((padded.rows, padded.axis), (10, Axis::Height));
        assert_eq!((exact.cols, exact.axis), (100, Axis::Width));
    }

    #[test]
    fn natural_width_uses_the_full_window_ratio() {
        let metrics = metrics_from_sample(Some(sample(1401, 700, 100, 20)));
        assert_eq!(cell_grid((1401, 350), metrics, 110, 20).cols, 100);
    }

    #[test]
    fn only_failed_or_zero_samples_use_both_axes() {
        use ralph_core::kitty::Axis;
        for sample in [
            None,
            Some(sample(0, 350, 100, 10)),
            Some(sample(1400, 0, 100, 10)),
            Some(sample(1400, 350, 0, 10)),
            Some(sample(1400, 350, 100, 0)),
        ] {
            let metrics = metrics_from_sample(sample);
            assert!(metrics.is_none());
            assert_eq!(cell_grid((1400, 350), metrics, 100, 10).axis, Axis::Both);
        }
        for sample in [
            sample(1, 1, 100, 10),
            sample(u16::MAX, u16::MAX, u16::MAX, u16::MAX),
        ] {
            let metrics = metrics_from_sample(Some(sample));
            assert!(metrics.is_some());
            assert_ne!(cell_grid((1400, 350), metrics, 100, 10).axis, Axis::Both);
        }
    }

    #[test]
    fn bounds_come_from_the_viewport() {
        let bounds = ImageBounds::from(Viewport::fixed(120, 0));
        assert_eq!(bounds.cols, wrap_width(120) as u32);
        assert_eq!(bounds.rows, 1);
        let fallback = ImageBounds::from(Viewport::unmeasured());
        assert_eq!(fallback.cols, wrap_width(50) as u32);
        assert_eq!(fallback.rows, 20);
    }

    fn assert_fox_animation(placement: Placement) {
        let bytes = include_bytes!("../../tests/fixtures/guz1408-fox.gif");
        let settings = ImageSettings { placement };
        let out = draw_png(bytes, settings, BOUNDS).unwrap();
        let normalized = if placement == Placement::Tmux {
            assert_eq!(
                out.matches("\x1bPtmux;").count(),
                out.matches("\x1b\x1b_G").count()
            );
            out.replace("\x1bPtmux;", "").replace("\x1b\x1b", "\x1b")
        } else {
            out.clone()
        };
        let controls: Vec<_> = normalized
            .split("\x1b_G")
            .skip(1)
            .map(|command| command.split(';').next().unwrap())
            .filter(|control| control.split(',').any(|key| key.starts_with("i=")))
            .collect();
        assert_eq!(controls.len(), 9);
        let keys: Vec<Vec<_>> = controls
            .iter()
            .map(|control| control.split(',').collect())
            .collect();
        let id = *keys[1].iter().find(|key| key.starts_with("i=")).unwrap();
        assert!(keys.iter().all(|keys| keys.contains(&id)));
        assert!(keys[0].contains(&"a=d") && keys[0].contains(&"d=I"));
        assert!(keys[1].contains(&"a=T"));
        assert!(keys[1].contains(&match placement {
            Placement::Direct => "C=1",
            Placement::Tmux => "U=1",
        }));
        assert!(keys[2].contains(&"a=a") && keys[2].contains(&"r=1") && keys[2].contains(&"z=200"));
        for keys in &keys[3..8] {
            assert!(keys.contains(&"a=f") && keys.contains(&"z=200"));
        }
        assert!(keys[8].contains(&"a=a") && keys[8].contains(&"s=3") && keys[8].contains(&"v=1"));
        let grid = cell_grid((512, 512), BOUNDS.metrics, BOUNDS.cols, BOUNDS.rows);
        let (cols, rows) = (grid.cols, grid.rows);
        if placement == Placement::Tmux {
            let (cols, rows) = clamp_placeholder_grid((cols, rows));
            assert_eq!(out.matches('\u{10EEEE}').count(), (cols * rows) as usize);
            assert_eq!(out.matches('\n').count(), rows as usize);
        } else {
            assert_eq!(out.matches('\u{10EEEE}').count(), 0);
            assert_eq!(out.matches('\n').count(), rows as usize);
        }
        let replayed = format!("{normalized}{normalized}");
        assert_eq!(replayed.matches(&format!("a=d,d=I,{id},q=2;")).count(), 2);
    }

    #[test]
    fn fox_animation_direct_has_all_frames() {
        assert_fox_animation(Placement::Direct);
    }

    #[test]
    fn fox_animation_tmux_has_all_frames() {
        assert_fox_animation(Placement::Tmux);
    }

    #[test]
    fn gif_uses_native_animation_in_both_placements() {
        let hex = "47494638396103000300f00000ff000000000021ff0b4e45545343415045322e30030100000021f904000a0000002c0000000003000300000203847f050021f904000a0000002c0000000003000300800000ff0000000203847f05003b";
        let bytes: Vec<_> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        for placement in [Placement::Direct, Placement::Tmux] {
            let out = draw_png(&bytes, ImageSettings { placement }, BOUNDS).unwrap();
            assert!(
                out.contains("a=f"),
                "{placement:?} must transmit animation frames"
            );
            assert!(out.contains("a=a"));
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ralph-image-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unreadable_path_falls_back_to_text() {
        assert_eq!(
            render_image(
                "chart",
                "/definitely/not/here.png",
                &disk_image,
                SETTINGS,
                BOUNDS
            ),
            "[image: chart (/definitely/not/here.png)]\n"
        );
    }

    fn tall_png(dir: &std::path::Path) -> PathBuf {
        let path = dir.join("tall.png");
        std::fs::write(&path, png_bytes(16, 64)).unwrap();
        path
    }

    #[test]
    fn attachments_draw_only_drawable_pngs() {
        let dir = temp_dir("attach");
        let good = tall_png(&dir);
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not a png at all, just text bytes").unwrap();
        let text = |path: &std::path::Path| format!("hi [Image #1: {}]", path.display());
        let drawn = render_attachments(&text(&good), SETTINGS, BOUNDS);
        let plain = render_attachments(&text(&bad), SETTINGS, BOUNDS);
        let missing = render_attachments("[Image #1: /no/such.png]", SETTINGS, BOUNDS);
        let shown = std::fs::canonicalize(&good).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(drawn.contains("\x1b_G"));
        assert!(drawn.ends_with(&path_line(&shown)), "{drawn:?}");
        assert_eq!(plain, "");
        assert_eq!(missing, "");
    }

    #[test]
    fn non_png_file_falls_back_to_text() {
        let dir = temp_dir("non-png");
        let path = dir.join("a.png");
        std::fs::write(&path, b"not a png at all, just text bytes").unwrap();
        let shown = path.to_string_lossy().into_owned();
        assert_eq!(
            render_image("a", &shown, &disk_image, SETTINGS, BOUNDS),
            format!("[image: a ({shown})]\n")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn supplied_bytes_draw_without_the_file_on_disk() {
        let file = ImageFile {
            path: "/no/such.png".into(),
            shown: "/no/such.png".into(),
            bytes: Some(include_bytes!("../../tests/fixtures/guz1408-fox.gif").to_vec()),
        };
        let files = [file];
        let out = render_with_markers(
            "![x](/no/such.png)\n",
            SETTINGS,
            BOUNDS,
            &lookup_in(&files),
            |t| t.to_string(),
        );
        assert!(out.contains("\x1b_G"), "{out:?}");
        assert!(!out.contains("[image:"), "{out:?}");
    }

    #[test]
    fn markers_render_text_around_the_fallback() {
        let out = render_with_markers(
            "a ![x](/no/such.png) b",
            SETTINGS,
            BOUNDS,
            &disk_image,
            |t| t.to_string(),
        );
        assert_eq!(out, "a \n[image: x (/no/such.png)]\n b");
    }

    #[test]
    fn fallback_as_last_segment_ends_with_a_line_end() {
        let out = render_with_markers("![x](/no.png)", SETTINGS, BOUNDS, &disk_image, |t| {
            t.to_string()
        });
        assert_eq!(out, "[image: x (/no.png)]\n");
    }

    #[test]
    fn marker_line_end_is_not_doubled() {
        let out = render_with_markers("![x](/no.png)\nnext", SETTINGS, BOUNDS, &disk_image, |t| {
            t.to_string()
        });
        assert_eq!(out, "[image: x (/no.png)]\nnext");
    }

    #[test]
    fn valid_png_renders_kitty_apc_row_newlines_then_path_line() {
        let dir = temp_dir("valid");
        let path = tall_png(&dir);
        let shown = std::fs::canonicalize(&path).unwrap();
        let out = render_image("t", &path.to_string_lossy(), &disk_image, SETTINGS, BOUNDS);
        std::fs::remove_dir_all(&dir).unwrap();
        let grid = cell_grid((16, 64), None, BOUNDS.cols, BOUNDS.rows);
        let (cols, rows) = (grid.cols, grid.rows);
        assert!(out.starts_with("\x1b_G"));
        for key in ["f=100", "C=1", &format!("c={cols}"), &format!("r={rows}")] {
            assert!(out.contains(key), "{key} missing in {out:?}");
        }
        let image = out
            .strip_suffix(&path_line(&shown))
            .unwrap_or_else(|| panic!("no path line in {out:?}"));
        let body = image.trim_end_matches('\n');
        assert_eq!(image.len() - body.len(), rows as usize);
        assert!(body.ends_with("\x1b\\"));
    }

    #[test]
    fn tmux_png_renders_virtual_image_placeholder_rows_then_path_line() {
        let dir = temp_dir("tmux");
        let path = tall_png(&dir);
        let shown = std::fs::canonicalize(&path).unwrap();
        let tmux = ImageSettings {
            placement: Placement::Tmux,
        };
        let out = render_image("t", &path.to_string_lossy(), &disk_image, tmux, BOUNDS);
        std::fs::remove_dir_all(&dir).unwrap();
        let rows = cell_grid((16, 64), None, BOUNDS.cols, BOUNDS.rows).rows;
        assert!(out.starts_with("\x1bPtmux;"));
        assert!(out.contains("U=1"));
        let image = out
            .strip_suffix(&path_line(&shown))
            .unwrap_or_else(|| panic!("no path line in {out:?}"));
        assert_eq!(image.matches('\n').count(), rows as usize);
        assert_eq!(image.matches('\u{10EEEE}').count() % rows as usize, 0);
    }

    #[test]
    fn drawn_path_line_shows_the_canonical_absolute_path() {
        let dir = temp_dir("canonical");
        let path = tall_png(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let dotted = dir.join("sub").join("..").join("tall.png");
        let shown = std::fs::canonicalize(&path).unwrap();
        let out = render_image(
            "t",
            &dotted.to_string_lossy(),
            &disk_image,
            SETTINGS,
            BOUNDS,
        );
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(out.ends_with(&path_line(&shown)), "{out:?}");
        assert!(!shown.to_string_lossy().contains(".."));
    }

    fn visible(text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("\x1b]8;") {
            out.push_str(&rest[..start]);
            let after = &rest[start..];
            let end = after.find("\x1b\\").map_or(after.len(), |end| end + 2);
            rest = &after[end..];
        }
        out.push_str(rest);
        crate::frame::strip_ansi(&out)
    }

    #[test]
    fn path_line_link_bytes_add_no_width_or_wrap_in_rendered_markdown() {
        use unicode_width::UnicodeWidthStr;
        let dir = temp_dir(&"long-directory-name-".repeat(5));
        let path = tall_png(&dir);
        let shown = std::fs::canonicalize(&path).unwrap();
        let (highlighter, theme) = (
            crate::highlight::Highlighter::with_config(Default::default()).unwrap(),
            MarkdownTheme::default(),
        );
        let mut ctx = RenderContext::plain(&highlighter);
        ctx.terminal = true;
        ctx.images = Some(SETTINGS);
        let text = format!("see ![t]({}) after\n", path.display());
        let out = render_cell_display(&ctx, &text, &theme);
        std::fs::remove_dir_all(&dir).unwrap();
        let line = path_line(&shown);
        assert!(out.contains(&line), "{out:?}");
        let shown = shown.to_string_lossy();
        assert!(shown.width() > BOUNDS.cols as usize);
        let row = visible(line.trim_end_matches('\n'));
        assert_eq!(row, shown);
        assert_eq!(row.width(), shown.width());
    }

    #[test]
    fn placeholder_lines_wrap_as_one_line_of_cols_cells() {
        use unicode_width::UnicodeWidthStr;
        for cols in [80u32, 5] {
            let rows = placeholder_rows(3, cols, 3);
            for line in rows.lines() {
                let bare = line.replace("\x1b[38;5;3m", "").replace("\x1b[39m", "");
                let ranges = super::super::wrap::break_lines(&bare, 80, 80);
                assert_eq!(ranges, vec![0..bare.len()], "{bare:?}");
                assert_eq!(UnicodeWidthStr::width(bare.as_str()), cols as usize);
            }
        }
    }
}
