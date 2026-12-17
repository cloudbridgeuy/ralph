use super::bar::RemoteBar;
use crate::chat::prompt::mode_for;
use ralph_core::chat_status::mode_label;
use reedline::{DefaultPrompt, InputPrefixDisplay, Prompt, PromptEditMode, PromptHistorySearch};
use std::borrow::Cow;

pub(super) struct ConnectPrompt {
    stock: DefaultPrompt,
    prefixes: bool,
    bar: Option<RemoteBar>,
}

impl ConnectPrompt {
    pub(super) fn new(prefixes: bool) -> Self {
        Self {
            stock: DefaultPrompt::default(),
            prefixes,
            bar: None,
        }
    }

    pub(super) fn with_bar(self, bar: RemoteBar) -> Self {
        Self {
            bar: Some(bar),
            ..self
        }
    }

    pub(super) fn bar_line(&self) -> Option<String> {
        self.bar.as_ref().and_then(RemoteBar::line)
    }
}

impl Prompt for ConnectPrompt {
    fn input_prefix_display(&self) -> InputPrefixDisplay {
        if self.prefixes {
            InputPrefixDisplay::Visible
        } else if self.bar_line().is_some() {
            InputPrefixDisplay::HideIndicators
        } else {
            InputPrefixDisplay::HideLeftAndIndicators
        }
    }

    fn render_prompt_footer_for_mode(&self, mode: &PromptEditMode) -> Cow<'_, str> {
        Cow::Borrowed(mode_label(mode_for(mode)))
    }

    fn render_prompt_left(&self) -> Cow<'_, str> {
        self.bar_line()
            .map_or_else(|| self.stock.render_prompt_left(), Cow::Owned)
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        match self.bar_line() {
            Some(_) => Cow::Borrowed(""),
            None => self.stock.render_prompt_right(),
        }
    }

    fn render_prompt_indicator(&self, mode: PromptEditMode) -> Cow<'_, str> {
        self.stock.render_prompt_indicator(mode)
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        self.stock.render_prompt_multiline_indicator()
    }

    fn render_prompt_history_search_indicator(&self, search: PromptHistorySearch) -> Cow<'_, str> {
        self.stock.render_prompt_history_search_indicator(search)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reedline::{
        DefaultPromptSegment, EditCommand, PromptHistorySearchStatus, Reedline, Signal,
    };
    use std::fs::File;
    use std::io::{self, BufRead, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const DRAFT: &str = "abcdefghijklmnop\nqrstuvwxyzabcdef";
    const HELPER: &str = "chat::remote::prompt::tests::paint_connected_prompt";

    #[test]
    #[ignore = "child process for the PTY fixture"]
    fn paint_connected_prompt() -> Result<(), Box<dyn std::error::Error>> {
        let mut setting = String::new();
        io::stdin().lock().read_line(&mut setting)?;
        let prefixes: bool = setting.trim().parse()?;
        let prompt = ConnectPrompt::new(prefixes);
        let mut editor = Reedline::create().with_ansi_colors(false);
        editor.run_edit_commands(&[EditCommand::InsertString(DRAFT.into())]);
        let Signal::Success(text) = editor.read_line(&prompt)? else {
            return Err("fixture did not submit".into());
        };
        println!("\x1e{text:?}\x1e");
        Ok(())
    }

    fn paint(prefixes: bool) -> Result<String, Box<dyn std::error::Error>> {
        let (mut master, mut slave) = (-1, -1);
        let size = libc::winsize {
            ws_row: 24,
            ws_col: 12,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        if unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &size as *const _ as *mut _,
            )
        } != 0
        {
            return Err(io::Error::last_os_error().into());
        }
        let mut master = unsafe { File::from_raw_fd(master) };
        let slave = unsafe { File::from_raw_fd(slave) };
        let mut command = Command::new(std::env::current_exe()?);
        command
            .args([
                HELPER,
                "--ignored",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .current_dir("/")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn()?;
        writeln!(master, "{prefixes}")?;
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut output = Vec::new();
        let mut answered = 0;
        let mut submitted = false;
        let mut status = None;
        loop {
            let mut fd = libc::pollfd {
                fd: master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            if unsafe { libc::poll(&mut fd, 1, 20) } > 0 {
                let mut bytes = [0; 4096];
                match master.read(&mut bytes) {
                    Ok(count) => output.extend_from_slice(&bytes[..count]),
                    Err(error) if error.raw_os_error() == Some(libc::EIO) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            let queries = output.windows(4).filter(|s| *s == b"\x1b[6n").count();
            for _ in answered..queries {
                master.write_all(b"\x1b[1;1R")?;
            }
            answered = queries;
            if !submitted && output.windows(9).any(|s| s == b"abcdefghi") {
                master.write_all(b"\r")?;
                submitted = true;
            }
            if status.is_none() {
                status = child.try_wait()?;
            }
            if status.is_some() && output.iter().filter(|&&byte| byte == b'\x1e').count() >= 2 {
                break;
            }
            if Instant::now() >= deadline {
                if status.is_none() {
                    child.kill()?;
                    child.wait()?;
                }
                return Err(
                    format!("PTY timed out: {:?}", String::from_utf8_lossy(&output)).into(),
                );
            }
        }
        let output = String::from_utf8(output)?;
        assert!(status.is_some_and(|status| status.success()), "{output:?}");
        assert!(output.contains(&format!("\x1e{DRAFT:?}\x1e")), "{output:?}");
        let (_, repaint) = output.rsplit_once("\x1b[?25l").ok_or("missing repaint")?;
        let (repaint, _) = repaint
            .split_once('\x1e')
            .ok_or("missing submitted buffer")?;
        let mut plain = String::new();
        let mut chars = repaint.chars();
        while let Some(ch) = chars.next() {
            if ch != '\x1b' {
                plain.push(ch);
                continue;
            }
            if chars.next() == Some('[') {
                for ch in chars.by_ref() {
                    if ('@'..='~').contains(&ch) {
                        break;
                    }
                }
            }
        }
        Ok(plain)
    }

    #[test]
    fn a_connected_draft_starts_at_column_zero_with_a_nonempty_working_directory(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let plain = paint(false)?;
        assert_eq!(plain, "abcdefghijkl\r\nmnop\r\nqrstuvwxyzab\r\ncdef\r\n");
        Ok(())
    }

    #[test]
    fn only_shown_connected_markers_take_wrap_columns() -> Result<(), Box<dyn std::error::Error>> {
        let clean = paint(false)?;
        let prefixed = paint(true)?;
        assert_eq!(clean, "abcdefghijkl\r\nmnop\r\nqrstuvwxyzab\r\ncdef\r\n");
        assert_eq!(
            prefixed,
            "/> abcdefghi\r\n::: jklmnop\r\n::: qrstuvwx\r\n::: yzabcdef\r\n"
        );
        Ok(())
    }

    #[test]
    fn enabling_prefixes_restores_the_connected_clients_stock_prompt(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let plain = paint(true)?;
        assert!(plain.starts_with("/> abcdefghi\r\n"), "{plain:?}");
        Ok(())
    }

    #[test]
    fn enabling_prefixes_marks_hard_and_soft_continuations_in_connected_chat(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let plain = paint(true)?;
        assert!(
            plain.contains("abcdefghi\r\n::: jklmnop\r\n::: qrstuvwx\r\n::: yzabcdef"),
            "{plain:?}"
        );
        Ok(())
    }

    #[test]
    fn connected_search_and_clock_remain_stock() {
        for prefixes in [false, true] {
            let mut prompt = ConnectPrompt::new(prefixes);
            prompt.stock.right_prompt = DefaultPromptSegment::Basic("CLOCK".into());
            assert_eq!(prompt.render_prompt_right(), "CLOCK");
            let search =
                PromptHistorySearch::new(PromptHistorySearchStatus::Failing, "needle".into());
            assert_eq!(
                prompt.render_prompt_history_search_indicator(search),
                "(failing reverse-search: needle) "
            );
        }
    }
}
