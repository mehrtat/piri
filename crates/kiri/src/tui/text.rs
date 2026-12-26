//! Text from the engine (names, logs, file contents) is anyone's: nothing in
//! it may drive the terminal. Control characters are removed or replaced, and
//! of a log's escape sequences only SGR (colours) is honoured.

use ratatui::style::{Color, Modifier, Style};

use super::theme::{Depth, Theme, to_256};

/// A character that must never reach the terminal as it is: a control
/// character, or one that reorders the text around it.
pub fn dangerous(c: char) -> bool {
    c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// One line of anyone's text, safe to show.
pub fn clean(s: &str) -> String {
    s.chars().map(|c| if c == '\t' || c == '\n' { ' ' } else if dangerous(c) { '?' } else { c }).collect()
}

/// Several lines of it: each cleaned, tabs widened, CRLF taken as a newline.
pub fn clean_lines(s: &str) -> Vec<String> {
    s.split('\n').map(|l| clean(l.trim_end_matches('\r'))).collect()
}

/// The text of one piece of a line, with its colours.
pub type Segment = (String, Style);

/// Turns log lines into coloured segments, keeping the colour from one line to
/// the next as a terminal would.
#[derive(Debug, Default, Clone)]
pub struct Ansi {
    style: Style,
}

impl Ansi {
    pub fn line(&mut self, raw: &str, theme: &Theme) -> Vec<Segment> {
        // A progress bar rewrites its line: what follows the last CR is shown.
        let raw = raw.trim_end_matches('\r');
        let raw = raw.rsplit('\r').next().unwrap_or(raw);
        let mut out: Vec<Segment> = Vec::new();
        let mut text = String::new();
        let mut column = 0usize;
        let mut chars = raw.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\x1b' => match chars.next() {
                    Some('[') => {
                        let mut params = String::new();
                        let mut last = None;
                        for c in chars.by_ref() {
                            if ('\x40'..='\x7e').contains(&c) {
                                last = Some(c);
                                break;
                            }
                            params.push(c);
                        }
                        if last == Some('m') && params.chars().all(|c| c.is_ascii_digit() || c == ';') {
                            if !text.is_empty() {
                                out.push((std::mem::take(&mut text), self.style));
                            }
                            self.sgr(&params, theme);
                        }
                    }
                    // OSC, DCS, SOS, PM, APC: everything up to BEL or ESC \.
                    Some(']' | 'P' | 'X' | '^' | '_') => {
                        while let Some(c) = chars.next() {
                            if c == '\x07' {
                                break;
                            }
                            if c == '\x1b' && chars.peek() == Some(&'\\') {
                                chars.next();
                                break;
                            }
                        }
                    }
                    // nF sequences (charset selection): intermediates, then one final.
                    Some(c) if (' '..='/').contains(&c) => {
                        for c in chars.by_ref() {
                            if !(' '..='/').contains(&c) {
                                break;
                            }
                        }
                    }
                    // Any other two-character sequence is dropped whole.
                    _ => {}
                },
                '\t' => {
                    let n = 8 - column % 8;
                    text.extend(std::iter::repeat_n(' ', n));
                    column += n;
                }
                c if dangerous(c) => {}
                c => {
                    text.push(c);
                    column += 1;
                }
            }
        }
        if !text.is_empty() {
            out.push((text, self.style));
        }
        out
    }

    fn sgr(&mut self, params: &str, theme: &Theme) {
        let mut it = params.split(';').map(|p| p.parse::<u16>().unwrap_or(0));
        while let Some(p) = it.next() {
            let indexed = |n: u16| if theme.depth == Depth::None { Color::Reset } else { Color::Indexed(n as u8) };
            let s = self.style;
            self.style = match p {
                0 => Style::new(),
                1 => s.add_modifier(Modifier::BOLD),
                2 => s.add_modifier(Modifier::DIM),
                3 => s.add_modifier(Modifier::ITALIC),
                4 => s.add_modifier(Modifier::UNDERLINED),
                7 => s.add_modifier(Modifier::REVERSED),
                22 => s.remove_modifier(Modifier::BOLD | Modifier::DIM),
                23 => s.remove_modifier(Modifier::ITALIC),
                24 => s.remove_modifier(Modifier::UNDERLINED),
                27 => s.remove_modifier(Modifier::REVERSED),
                30..=37 => s.fg(indexed(p - 30)),
                39 => s.fg(Color::Reset),
                40..=47 => s.bg(indexed(p - 40)),
                49 => s.bg(Color::Reset),
                90..=97 => s.fg(indexed(p - 90 + 8)),
                100..=107 => s.bg(indexed(p - 100 + 8)),
                38 | 48 => {
                    let color = match it.next() {
                        Some(5) => it.next().map(indexed),
                        Some(2) => {
                            let mut v = || it.next().unwrap_or(0).min(255) as u8;
                            let (r, g, b) = (v(), v(), v());
                            Some(match theme.depth {
                                Depth::True => Color::Rgb(r, g, b),
                                Depth::Ansi256 => Color::Indexed(to_256(r, g, b)),
                                Depth::None => Color::Reset,
                            })
                        }
                        _ => None,
                    };
                    match color {
                        Some(c) if p == 38 => s.fg(c),
                        Some(c) => s.bg(c),
                        None => s,
                    }
                }
                _ => s,
            };
        }
    }
}

/// "1.5 MB", as the window writes sizes (powers of 1024).
pub fn bytes(n: f64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n.max(0.0);
    let mut u = 0;
    while v >= 1024.0 && u < units.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 || v >= 100.0 { format!("{v:.0} {}", units[u]) } else { format!("{v:.1} {}", units[u]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME: Theme = Theme { depth: Depth::Ansi256, ascii: false };

    fn plain(segments: &[Segment]) -> String {
        segments.iter().map(|(t, _)| t.as_str()).collect()
    }

    #[test]
    fn names_lose_their_control_characters() {
        assert_eq!(clean("web\x1b[2J\x07\u{9b}1m\u{202e}x\ty"), "web?[2J??1m?x y");
        assert_eq!(clean("پیری 🐳"), "پیری 🐳");
        assert_eq!(clean_lines("a\r\nb\tc"), ["a", "b c"]);
    }

    #[test]
    fn only_colours_survive_in_a_log_line() {
        let mut a = Ansi::default();
        let segs = a.line("\x1b[31mred\x1b[0m ok\x1b[2J\x1b[10;10H\x1b]0;title\x07\x1b]52;c;aGk=\x1b\\\x1bPdcs\x1b\\\x1b(B\x1bc.", &THEME);
        assert_eq!(plain(&segs), "red ok.");
        assert_eq!(segs[0].1.fg, Some(Color::Indexed(1)));
        assert_eq!(segs[1].1.fg, None);
    }

    #[test]
    fn colour_carries_to_the_next_line_and_broken_escapes_show_nothing() {
        let mut a = Ansi::default();
        a.line("\x1b[1;38;2;255;0;0mstart", &THEME);
        assert_eq!(a.line("more", &THEME)[0].1.fg, Some(Color::Indexed(196)));
        assert_eq!(plain(&a.line("cut\x1b[3", &THEME)), "cut");
        assert_eq!(plain(&a.line("10%\r50%\r100%\r", &THEME)), "100%");
        assert_eq!(plain(&a.line("a\tb", &THEME)), "a       b");
    }

    #[test]
    fn sizes_read_like_the_windows() {
        assert_eq!(bytes(0.0), "0 B");
        assert_eq!(bytes(1536.0), "1.5 KB");
        assert_eq!(bytes(200.0 * 1024.0 * 1024.0), "200 MB");
    }
}
