use crate::chat::terminal::{poll_input, read_input, Input, PartialMode, POLL_MS};
use crate::chat::{reply_style, view, Display};
use crate::cli::ViewCommandArgs;
use crate::highlight::ThemeConfig;
use crate::render::image::{detect, enable_images};
use crate::render::{cap_wrap_width, RenderContext, TerminalSurface};
use crate::signal;
use ralph_core::cancel::CancelToken;
use ralph_core::chat::resolve_wrap_width;
use ralph_core::chat_view::{
    quits, resolve_view_pager, resolve_view_target, show_plan, PagerCommand, Show, ViewPager,
};
use ralph_core::mermaid_file::DIAGRAMS_DIR;
use ralph_core::program_status::Stdout;
use ralph_server::config::{set_store_layer, AppConfig};
use ralph_server::disk_files::resolve;
use ralph_server::warn::{warn, warn_if_err};
use std::io::{self, ErrorKind, IsTerminal, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::Duration;

pub fn run(args: ViewCommandArgs) -> ExitCode {
    warn_if_err(signal::init(), "Failed to initialize signal handler");
    match open(&args).and_then(|(text, pager)| show(&text, &pager)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("Error: {message}");
            if io::stdout().is_terminal() {
                wait_for_quit();
            }
            ExitCode::FAILURE
        }
    }
}

fn open(args: &ViewCommandArgs) -> Result<(String, ViewPager), String> {
    if let Some(store) = &args.store {
        set_store_layer(store);
    }
    let config = AppConfig::load().map_err(|error| error.to_string())?;
    let wrap_cap = resolve_wrap_width(None, None, config.chat.wrap_width)
        .map_err(|error| error.to_string())?;
    cap_wrap_width(wrap_cap);
    let theme_config = ThemeConfig::from_config_and_env();
    crate::warn::set_warning_color(theme_config.ui().warning);
    let (view_target, view_warning) = resolve_view_target(config.chat.view.as_deref());
    let (pager, pager_warning) = resolve_view_pager(config.chat.view_pager.as_deref(), view_target);
    view_warning.into_iter().chain(pager_warning).for_each(warn);
    let surface = TerminalSurface::stdout();
    enable_images(detect(surface.has_color()));
    let viewed = view::load(&resolve(&args.file))?;
    let diagrams = args.store.as_deref().map(|store| store.join(DIAGRAMS_DIR));
    Ok((
        render(&viewed.text, &theme_config, surface, diagrams.as_deref()),
        pager,
    ))
}

fn render(
    text: &str,
    theme_config: &ThemeConfig,
    surface: TerminalSurface,
    diagrams: Option<&Path>,
) -> String {
    let color = surface.has_color();
    let (highlighter, markdown) = reply_style(theme_config);
    let ui = *theme_config.ui();
    let ctx = RenderContext::new(&highlighter, color)
        .with_links(surface.links())
        .with_diff(*theme_config.diff())
        .with_tools(*theme_config.tools())
        .with_ui(ui);
    let ctx = match diagrams {
        Some(dir) => ctx.with_diagrams(dir, ui),
        None => ctx,
    };
    let display = Display {
        ctx,
        theme: &markdown,
        color,
        ui,
    };
    view::render(&display, text)
}

fn show(text: &str, pager: &ViewPager) -> Result<(), String> {
    let stdout = if io::stdout().is_terminal() {
        Stdout::Tty
    } else {
        Stdout::NotTty
    };
    match show_plan(pager, io::stdin().is_terminal(), stdout) {
        Show::Print => print(text),
        Show::PrintAndWait => {
            print(text)?;
            wait_for_quit();
            Ok(())
        }
        Show::Page(command) => page(command, text),
    }
}

fn print(text: &str) -> Result<(), String> {
    let mut out = io::stdout();
    tolerate_closed_pipe(out.write_all(text.as_bytes()).and_then(|()| out.flush()))
}

fn tolerate_closed_pipe(written: io::Result<()>) -> Result<(), String> {
    match written {
        Err(error) if error.kind() != ErrorKind::BrokenPipe => {
            Err(format!("could not write the file: {error}"))
        }
        _ => Ok(()),
    }
}

fn page(pager: &PagerCommand, text: &str) -> Result<(), String> {
    let program = &pager.program;
    let spawned = Command::new(program)
        .args(&pager.args)
        .stdin(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            print(text)?;
            warn(format!("could not run the pager {program}: {error}"));
            wait_for_quit();
            return Ok(());
        }
    };
    let written = child
        .stdin
        .take()
        .map_or(Ok(()), |mut input| input.write_all(text.as_bytes()));
    let status = child
        .wait()
        .map_err(|error| format!("could not wait for the pager {program}: {error}"))?;
    if !status.success() {
        return Err(format!("the pager {program} failed: {status}"));
    }
    tolerate_closed_pipe(written)
}

fn wait_for_quit() {
    if !io::stdin().is_terminal() {
        return;
    }
    let _terminal = PartialMode::enter();
    let cancel = CancelToken::default();
    let _armed = signal::arm(&cancel);
    while !signal::is_terminated() && !cancel.is_cancelled() {
        match poll_input(POLL_MS) {
            Input::Closed => return,
            Input::Idle => {}
            Input::Ready => {
                let key = read_input();
                if quits(&key) {
                    return;
                }
                if key.is_empty() {
                    thread::sleep(Duration::from_millis(POLL_MS as u64));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::Palette;
    use crate::render::pill_style::PillStyle;
    use crate::render::AnsiColor;
    use crossterm::style::Color;

    #[test]
    fn view_uses_assistant_code_and_markdown_themes() {
        let palette = Palette {
            link: Some(Color::Rgb {
                r: 18,
                g: 52,
                b: 86,
            }),
            ..Palette::default()
        };
        let config = ThemeConfig::new()
            .with_theme("base16-eighties.dark")
            .with_markdown_style(palette, false, PillStyle::default());
        let surface = TerminalSurface::resolve(Stdout::Tty, AnsiColor::Enabled, None);
        let text = "[label](https://example.com)\n\n```rust\nfn main() {}\n```";
        let output = render(text, &config, surface, None);
        assert!(output.contains("38;2;18;52;86m"), "{output:?}");
        assert!(output.contains("38;2;204;153;204mfn"), "{output:?}");
    }

    #[test]
    fn view_cmd_with_store_sets_diagrams_dir_and_prints_miss_note() {
        let dir = tempfile::tempdir().unwrap();
        let diagrams = dir.path().join(ralph_core::mermaid_file::DIAGRAMS_DIR);
        let config = ThemeConfig::default();
        let surface = TerminalSurface::resolve(Stdout::Tty, AnsiColor::Enabled, None);
        let md = "```mermaid\ngraph TD\n  A --> B\n```\n";
        let with_store = render(md, &config, surface, Some(diagrams.as_path()));
        assert!(
            with_store.contains("mermaid: "),
            "expected miss_note with --store: {with_store:?}"
        );
        assert!(with_store.contains("── mermaid "), "{with_store:?}");
        let without_store = render(md, &config, surface, None);
        assert!(
            !without_store.contains("mermaid: "),
            "without --store must omit miss_note: {without_store:?}"
        );
    }
}
