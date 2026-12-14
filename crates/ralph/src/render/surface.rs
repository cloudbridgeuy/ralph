use ralph_core::program_status::{resolve_links, MarkdownLinks, RexBlock, Stdout, REX_BLOCK_ENV};
use std::io::IsTerminal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnsiColor {
    Enabled,
    Disabled,
}

impl AnsiColor {
    pub(crate) fn from_env() -> Self {
        if std::env::var_os("NO_COLOR").is_some() {
            Self::Disabled
        } else {
            Self::Enabled
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalSurface {
    NotTty,
    Tty {
        color: AnsiColor,
        links: MarkdownLinks,
    },
}

impl TerminalSurface {
    pub(crate) fn resolve(stdout: Stdout, color: AnsiColor, rex_block: Option<&RexBlock>) -> Self {
        match stdout {
            Stdout::NotTty => Self::NotTty,
            Stdout::Tty => Self::Tty {
                color,
                links: resolve_links(stdout, rex_block),
            },
        }
    }

    pub(crate) fn stdout() -> Self {
        let stdout = Stdout::from_is_terminal(std::io::stdout().is_terminal());
        let color = AnsiColor::from_env();
        let block = std::env::var(REX_BLOCK_ENV)
            .ok()
            .and_then(|raw| RexBlock::parse(&raw));
        Self::resolve(stdout, color, block.as_ref())
    }

    pub(crate) fn is_tty(self) -> bool {
        matches!(self, Self::Tty { .. })
    }

    pub(crate) fn has_color(self) -> bool {
        matches!(
            self,
            Self::Tty {
                color: AnsiColor::Enabled,
                ..
            }
        )
    }

    pub(crate) fn links(self) -> MarkdownLinks {
        match self {
            Self::NotTty => MarkdownLinks::Visible,
            Self::Tty { links, .. } => links,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_resolve_matrix_keeps_rex_links_under_no_color() {
        let block = RexBlock::parse("blk-1");
        let rex_color = TerminalSurface::resolve(Stdout::Tty, AnsiColor::Enabled, block.as_ref());
        assert!(rex_color.is_tty());
        assert!(rex_color.has_color());
        assert_eq!(rex_color.links(), MarkdownLinks::Rex);

        let rex_no_color =
            TerminalSurface::resolve(Stdout::Tty, AnsiColor::Disabled, block.as_ref());
        assert!(rex_no_color.is_tty());
        assert!(!rex_no_color.has_color());
        assert_eq!(rex_no_color.links(), MarkdownLinks::Rex);

        let plain_tty = TerminalSurface::resolve(Stdout::Tty, AnsiColor::Enabled, None);
        assert!(plain_tty.is_tty());
        assert!(plain_tty.has_color());
        assert_eq!(plain_tty.links(), MarkdownLinks::Visible);

        for color in [AnsiColor::Enabled, AnsiColor::Disabled] {
            let piped = TerminalSurface::resolve(Stdout::NotTty, color, block.as_ref());
            assert_eq!(piped, TerminalSurface::NotTty);
            assert!(!piped.is_tty());
            assert!(!piped.has_color());
            assert_eq!(piped.links(), MarkdownLinks::Visible);
        }
    }
}
