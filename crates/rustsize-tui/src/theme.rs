//! Palette and glyph set used by every view.

use ratatui::style::{Color, Modifier, Style};

/// Unicode glyphs with an ASCII fallback for limited terminals.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Glyphs {
    pub dot: &'static str,
    pub check: &'static str,
    pub cross: &'static str,
    pub warn: &'static str,
    pub bar_full: char,
    pub bar_empty: char,
    pub rule: char,
    pub arrow_up: &'static str,
    pub arrow_down: &'static str,
    pub arrow_right: &'static str,
    pub arrow_left: &'static str,
    pub up_down: &'static str,
    pub sep: &'static str,
    pub ellipsis: &'static str,
    pub selected: &'static str,
}

impl Glyphs {
    pub const UNICODE: Self = Self {
        dot: "●",
        check: "✓",
        cross: "✕",
        warn: "!",
        bar_full: '█',
        bar_empty: '░',
        rule: '─',
        arrow_up: "↑",
        arrow_down: "↓",
        arrow_right: "→",
        arrow_left: "←",
        up_down: "↑↓",
        sep: " / ",
        ellipsis: "…",
        selected: ">",
    };

    pub const ASCII: Self = Self {
        dot: "*",
        check: "+",
        cross: "x",
        warn: "!",
        bar_full: '#',
        bar_empty: '-',
        rule: '-',
        arrow_up: "^",
        arrow_down: "v",
        arrow_right: "->",
        arrow_left: "<-",
        up_down: "Up/Down",
        sep: " / ",
        ellipsis: "~",
        selected: ">",
    };
}

/// Dark, restrained, high-contrast palette.
#[derive(Clone, Debug)]
pub struct Theme {
    pub glyphs: Glyphs,
    pub accent: Color,
    pub text: Color,
    pub muted: Color,
    pub scanning: Color,
    pub complete: Color,
    pub error: Color,
    pub selection_fg: Color,
    pub selection_bg: Color,
    pub bar_fill: Color,
    pub bar_empty: Color,
    pub rule: Color,
}

impl Theme {
    pub fn unicode() -> Self {
        Self {
            glyphs: Glyphs::UNICODE,
            accent: Color::Rgb(0, 208, 218),
            text: Color::Rgb(222, 228, 234),
            muted: Color::Rgb(118, 132, 146),
            scanning: Color::Rgb(242, 178, 62),
            complete: Color::Rgb(96, 204, 138),
            error: Color::Rgb(242, 96, 96),
            selection_fg: Color::Rgb(4, 22, 26),
            selection_bg: Color::Rgb(0, 198, 208),
            bar_fill: Color::Rgb(66, 198, 214),
            bar_empty: Color::Rgb(52, 64, 74),
            rule: Color::Rgb(54, 68, 80),
        }
    }

    pub fn ascii() -> Self {
        Self {
            glyphs: Glyphs::ASCII,
            ..Self::unicode()
        }
    }

    pub fn with_ascii(mut self, ascii: bool) -> Self {
        if ascii {
            self.glyphs = Glyphs::ASCII;
        }
        self
    }

    pub fn body(&self) -> Style {
        Style::default().fg(self.text)
    }

    pub fn dim(&self) -> Style {
        Style::default().fg(self.muted)
    }

    pub fn accent(&self) -> Style {
        Style::default().fg(self.accent)
    }

    pub fn warning(&self) -> Style {
        Style::default().fg(self.scanning)
    }

    pub fn success(&self) -> Style {
        Style::default().fg(self.complete)
    }

    pub fn danger(&self) -> Style {
        Style::default().fg(self.error)
    }

    pub fn rule_style(&self) -> Style {
        Style::default().fg(self.rule)
    }

    pub fn selected(&self) -> Style {
        Style::default()
            .fg(self.selection_fg)
            .bg(self.selection_bg)
            .add_modifier(Modifier::BOLD)
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::unicode()
    }
}
