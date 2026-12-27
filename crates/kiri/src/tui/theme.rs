//! Colours and glyphs: the window's blue palette (index.html's CSS variables),
//! in 256 colours unless the terminal says it has more, none with NO_COLOR, and
//! plain ASCII where the locale is not UTF-8.

use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    None,
    Ansi256,
    True,
}

/// What a piece of text means; the theme picks its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Normal,
    Muted,
    Faint,
    Accent,
    Light,
    Ok,
    Warn,
    Err,
    #[allow(dead_code)] // for the screens still to be written
    Ext,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub depth: Depth,
    pub ascii: bool,
}

impl Default for Theme {
    fn default() -> Theme {
        Theme { depth: Depth::Ansi256, ascii: false }
    }
}

const BLUE: (u8, u8, u8) = (0x0A, 0x9B, 0xCB);
const BLUE_LIGHT: (u8, u8, u8) = (0x6F, 0xDC, 0xF2);
const MOSS: (u8, u8, u8) = (0x3F, 0xB6, 0x8B);
const SUN: (u8, u8, u8) = (0xF7, 0xB9, 0x8A);
const RED: (u8, u8, u8) = (0xF8, 0x71, 0x71);
const EXT: (u8, u8, u8) = (0xA7, 0x8B, 0xFA);
const LINE: (u8, u8, u8) = (0x1F, 0x50, 0x69);
const RAISED: (u8, u8, u8) = (0x14, 0x3E, 0x54);
const TEXT: (u8, u8, u8) = (0xF3, 0xF8, 0xFB);
const MUTED: (u8, u8, u8) = (0x8A, 0x9C, 0xA8);
const FAINT: (u8, u8, u8) = (0x6C, 0x86, 0x97);

/// The nearest of the 256-colour palette's cube and grey ramp.
pub fn to_256(r: u8, g: u8, b: u8) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let near = |v: u8| (0..6).min_by_key(|&i| (i32::from(STEPS[i]) - i32::from(v)).abs()).unwrap_or(0);
    let dist = |x: (u8, u8, u8)| {
        let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
        d(x.0, r) + d(x.1, g) + d(x.2, b)
    };
    let (i, j, k) = (near(r), near(g), near(b));
    let cube = (STEPS[i], STEPS[j], STEPS[k]);
    let avg = (u32::from(r) + u32::from(g) + u32::from(b)) / 3;
    let step = (avg.saturating_sub(3) / 10).min(23) as u8;
    let grey = 8 + step * 10;
    if dist((grey, grey, grey)) < dist(cube) { 232 + step } else { (16 + 36 * i + 6 * j + k) as u8 }
}

impl Theme {
    /// From the environment (`get` reads a variable); `ascii` is `--ascii`.
    pub fn detect(get: impl Fn(&str) -> Option<String>, ascii: bool) -> Theme {
        let set = |k: &str| get(k).filter(|v| !v.is_empty());
        let depth = if set("NO_COLOR").is_some() || set("TERM").as_deref() == Some("dumb") {
            Depth::None
        } else if matches!(set("COLORTERM").as_deref(), Some("truecolor" | "24bit")) {
            Depth::True
        } else {
            Depth::Ansi256
        };
        let locale = set("LC_ALL").or_else(|| set("LC_CTYPE")).or_else(|| set("LANG")).unwrap_or_default().to_ascii_lowercase();
        Theme { depth, ascii: ascii || !(locale.contains("utf-8") || locale.contains("utf8")) }
    }

    pub fn rgb(&self, (r, g, b): (u8, u8, u8)) -> Color {
        match self.depth {
            Depth::None => Color::Reset,
            Depth::Ansi256 => Color::Indexed(to_256(r, g, b)),
            Depth::True => Color::Rgb(r, g, b),
        }
    }

    /// The foreground for `tone`. Normal text keeps the terminal's own
    /// colour, so a light terminal stays readable.
    pub fn fg(&self, tone: Tone) -> Style {
        let c = match tone {
            Tone::Normal => return Style::new(),
            Tone::Muted => MUTED,
            Tone::Faint => FAINT,
            Tone::Accent => BLUE,
            Tone::Light => BLUE_LIGHT,
            Tone::Ok => MOSS,
            Tone::Warn => SUN,
            Tone::Err => RED,
            Tone::Ext => EXT,
        };
        match (self.depth, tone) {
            (Depth::None, Tone::Muted | Tone::Faint) => Style::new().add_modifier(Modifier::DIM),
            (Depth::None, _) => Style::new(),
            _ => Style::new().fg(self.rgb(c)),
        }
    }

    pub fn bold(&self, tone: Tone) -> Style {
        self.fg(tone).add_modifier(Modifier::BOLD)
    }

    /// The row or item under the cursor; dimmer where the pane has no focus.
    pub fn selected(&self, focused: bool) -> Style {
        match (self.depth, focused) {
            (Depth::None, true) => Style::new().add_modifier(Modifier::REVERSED),
            (Depth::None, false) => Style::new().add_modifier(Modifier::BOLD),
            (_, true) => Style::new().fg(self.rgb(TEXT)).bg(self.rgb((0x0A, 0x5F, 0x87))),
            (_, false) => Style::new().fg(self.rgb(TEXT)).bg(self.rgb(RAISED)),
        }
    }

    pub fn border(&self, focused: bool) -> Style {
        match self.depth {
            Depth::None if focused => Style::new().add_modifier(Modifier::BOLD),
            Depth::None => Style::new(),
            _ => Style::new().fg(self.rgb(if focused { BLUE } else { LINE })),
        }
    }

    pub fn border_set(&self) -> border::Set<'static> {
        if self.ascii {
            border::Set {
                top_left: "+",
                top_right: "+",
                bottom_left: "+",
                bottom_right: "+",
                vertical_left: "|",
                vertical_right: "|",
                horizontal_top: "-",
                horizontal_bottom: "-",
            }
        } else {
            border::ROUNDED
        }
    }

    /// `unicode`, or `ascii` in a terminal without it.
    pub fn glyph(&self, unicode: &'static str, ascii: &'static str) -> &'static str {
        if self.ascii { ascii } else { unicode }
    }

    pub fn bars(&self) -> [char; 8] {
        if self.ascii { ['_', '.', ':', '-', '=', '+', '*', '#'] } else { ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(vars: &[(&str, &str)], ascii: bool) -> Theme {
        Theme::detect(|k| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| (*v).to_owned()), ascii)
    }

    #[test]
    fn the_environment_picks_colours_and_glyphs() {
        let utf = ("LANG", "en_US.UTF-8");
        assert_eq!(theme(&[utf], false), Theme { depth: Depth::Ansi256, ascii: false });
        assert_eq!(theme(&[utf, ("COLORTERM", "truecolor")], false).depth, Depth::True);
        assert_eq!(theme(&[utf, ("NO_COLOR", "1"), ("COLORTERM", "truecolor")], false).depth, Depth::None);
        assert!(theme(&[("LANG", "C")], false).ascii);
        assert!(theme(&[], false).ascii);
        assert!(theme(&[utf], true).ascii);
        // LC_ALL wins over LANG, as the C library reads them.
        assert!(theme(&[utf, ("LC_ALL", "POSIX")], false).ascii);
    }

    #[test]
    fn colours_map_to_the_256_palette() {
        assert_eq!(to_256(0, 0, 0), 16);
        assert_eq!(to_256(255, 255, 255), 231);
        assert_eq!(to_256(BLUE.0, BLUE.1, BLUE.2), 32);
        assert!((232..=255).contains(&to_256(0x80, 0x80, 0x80)) || to_256(0x80, 0x80, 0x80) == 102);
    }
}
