//! What the SYSTEM screens are made of besides `widgets`: the engine's state,
//! numbered tabs, a panel of wrapped lines, lines of common shapes, and the
//! commands of this program that need the real terminal.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use serde_json::Value;

use super::{Theme, Tone};
use crate::tui::text::{clean, clean_lines};
use crate::tui::widgets::{self, Table, panel};

/// One line of anyone's text.
pub fn text_of(v: &Value) -> String {
    clean(v.as_str().unwrap_or(""))
}

pub fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

/// Whether the engine answers, from the backend's `state` events.
#[derive(Debug, Default)]
pub struct Engine {
    pub down: bool,
    why: String,
}

impl Engine {
    /// True when the engine has just come back: ask again.
    pub fn on_event(&mut self, kind: &str, event: &Value) -> bool {
        if kind != "state" {
            return false;
        }
        let was = self.down;
        self.down = event["state"] == "stopped";
        if let Some(e) = event["error"].as_str() {
            self.why = clean(e);
        } else if !self.down {
            self.why.clear();
        }
        was && !self.down
    }

    /// What a page starts with while the engine is stopped.
    pub fn lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        if !self.down {
            return Vec::new();
        }
        let mut out = vec![Line::styled("The engine is not running, or this account cannot reach it (see Setup).", theme.bold(Tone::Err))];
        if !self.why.is_empty() {
            out.push(Line::styled(self.why.clone(), theme.fg(Tone::Warn)));
        }
        out.push(Line::default());
        out
    }
}

pub fn heading(theme: &Theme, text: impl Into<String>) -> Line<'static> {
    Line::styled(text.into(), theme.bold(Tone::Accent))
}

pub fn note(theme: &Theme, text: impl Into<String>) -> Line<'static> {
    Line::styled(text.into(), theme.fg(Tone::Muted))
}

/// An error from the engine, whole, however many lines it has.
pub fn error(theme: &Theme, text: &str) -> Vec<Line<'static>> {
    clean_lines(text.trim_end()).into_iter().map(|l| Line::styled(l, theme.fg(Tone::Err))).collect()
}

pub fn pair(theme: &Theme, label: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![Span::styled(format!("{label:<15}"), theme.fg(Tone::Muted)), Span::raw(value.into())])
}

/// The keys of a page, as many per line as fit in `width`.
pub fn keys(theme: &Theme, width: u16, keys: &[(&str, &str)]) -> Vec<Line<'static>> {
    let mut lines: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    let mut used = 0;
    for (key, what) in keys {
        let w = widgets::width(key) + widgets::width(what) + 3;
        if used + w > width && used > 0 {
            lines.push(Vec::new());
            used = 0;
        }
        let line = lines.last_mut().expect("a line");
        line.push(Span::styled((*key).to_owned(), theme.bold(Tone::Light)));
        line.push(Span::styled(format!(" {what}  "), theme.fg(Tone::Muted)));
        used += w;
    }
    lines.into_iter().map(Line::from).collect()
}

/// The screen's panel; returns the space inside, one column in from the sides.
pub fn body(area: Rect, buf: &mut Buffer, theme: &Theme, title: &str, focused: bool) -> Rect {
    let inside = panel(area, buf, theme, title, focused);
    if inside.width > 2 { Rect::new(inside.x + 1, inside.y, inside.width - 2, inside.height) } else { inside }
}

/// The rows `lines` take when wrapped to `width`.
pub fn rows(lines: &[Line], width: u16) -> u16 {
    let width = usize::from(width.max(1));
    lines.iter().map(|l| l.width().div_ceil(width).max(1)).sum::<usize>().try_into().unwrap_or(u16::MAX)
}

/// The part of `area` below its first `rows` lines, and those lines.
pub fn split(area: Rect, rows: u16) -> (Rect, Rect) {
    let rows = rows.min(area.height);
    (Rect::new(area.x, area.y, area.width, rows), Rect::new(area.x, area.y + rows, area.width, area.height - rows))
}

/// Tabs picked by number or with the left and right arrows.
#[derive(Debug, Default)]
pub struct Tabs {
    pub at: usize,
    spots: Vec<(Rect, usize)>,
}

impl Tabs {
    /// True when the tab changed. Left on the first tab is left to the app,
    /// which goes to the sidebar.
    pub fn key(&mut self, key: KeyEvent, count: usize) -> bool {
        let to = match key.code {
            KeyCode::Char(c @ '1'..='9') => (c as usize - '1' as usize).min(count - 1),
            KeyCode::Right => (self.at + 1).min(count - 1),
            KeyCode::Left => self.at.saturating_sub(1),
            _ => return false,
        };
        let changed = to != self.at;
        self.at = to;
        changed
    }

    pub fn click(&mut self, m: MouseEvent) -> bool {
        if m.kind != MouseEventKind::Down(MouseButton::Left) {
            return false;
        }
        let hit = self.spots.iter().find(|(r, _)| m.row == r.y && m.column >= r.x && m.column < r.right()).map(|&(_, i)| i);
        hit.is_some_and(|i| {
            self.at = i;
            true
        })
    }

    /// Draws them at the top of `area` and returns what is left under them.
    pub fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, names: &[&str], focused: bool) -> Rect {
        if area.height < 3 {
            return area;
        }
        self.spots = widgets::tabs(Rect::new(area.x, area.y, area.width, 1), buf, theme, names, self.at, focused);
        split(area, 2).1
    }
}

/// Moving in a list: true when the key was one. Marks and sorting are not for
/// these pages.
pub fn table_move(table: &mut Table, key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown | KeyCode::Home | KeyCode::End | KeyCode::Char('j' | 'k' | 'g' | 'G')) && table.key(key)
}

/// This program, to run again with other words.
pub fn piri(args: &[&str]) -> Vec<String> {
    let exe = std::env::current_exe().map_or_else(|_| "piri".to_owned(), |p| p.to_string_lossy().into_owned());
    std::iter::once(exe).chain(args.iter().map(|a| (*a).to_owned())).collect()
}

/// `argv` as root: with sudo, unless this already is root.
pub fn as_root(argv: Vec<String>) -> Vec<String> {
    // SAFETY: geteuid only reads this process's credentials.
    if unsafe { libc::geteuid() } == 0 { argv } else { std::iter::once("sudo".to_owned()).chain(argv).collect() }
}

/// What the screens' tests share.
#[cfg(test)]
pub mod testing {
    use ratatui::buffer::Buffer;
    use ratatui::crossterm::event::{KeyCode, KeyEvent};
    use ratatui::layout::Rect;
    use serde_json::Value;

    use super::super::{Ctx, Screen, registry};
    use crate::tui::app::App;
    use crate::tui::ctx::{Output, Request};
    use crate::tui::theme::{Depth, Theme};

    pub const THEME: Theme = Theme { depth: Depth::Ansi256, ascii: false };

    pub fn event(screen: &mut dyn Screen, event: Value) -> Ctx {
        let mut ctx = Ctx::default();
        let kind = event["type"].as_str().unwrap_or("").to_owned();
        screen.on_event(&kind, &event, &mut ctx);
        ctx
    }

    pub fn press(screen: &mut dyn Screen, code: KeyCode) -> Ctx {
        let mut ctx = Ctx::default();
        screen.on_key(KeyEvent::from(code), &mut ctx);
        ctx
    }

    pub fn key(screen: &mut dyn Screen, c: char) -> Ctx {
        press(screen, KeyCode::Char(c))
    }

    pub fn entered(screen: &mut dyn Screen) -> Ctx {
        let mut ctx = Ctx::default();
        screen.enter(&mut ctx);
        ctx
    }

    pub fn confirmed(screen: &mut dyn Screen, tag: &str) -> Ctx {
        let mut ctx = Ctx::default();
        screen.on_confirm(tag, &mut ctx);
        ctx
    }

    pub fn answered(screen: &mut dyn Screen, tag: &str, values: &[&str]) -> Ctx {
        let mut ctx = Ctx::default();
        screen.on_prompt(tag, values.iter().map(|v| (*v).to_owned()).collect(), &mut ctx);
        ctx
    }

    /// The commands sent to the backend.
    pub fn sent(ctx: &Ctx) -> Vec<Value> {
        ctx.output.iter().filter_map(|o| if let Output::Send(s) = o { serde_json::from_str(s).ok() } else { None }).collect()
    }

    /// The tag of the confirm asked for, and its text.
    pub fn asked(ctx: &Ctx) -> (String, String) {
        ctx.requests.iter().find_map(|r| if let Request::Confirm { tag, title, body } = r { Some((tag.clone(), format!("{title}\n{}", body.join("\n")))) } else { None }).unwrap_or_default()
    }

    pub fn render(screen: &mut dyn Screen, width: u16, height: u16) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        screen.render(buf.area, &mut buf, &THEME, true);
        text(&buf)
    }

    pub fn text(buf: &Buffer) -> String {
        buf.content.chunks(buf.area.width as usize).map(|row| row.iter().map(|c| c.symbol()).collect::<String>().trim_end().to_owned()).collect::<Vec<_>>().join("\n")
    }

    /// The whole window at 120x35 on screen `id` after `events` and `keys`;
    /// written to `PIRI_TUI_SYSTEM_SNAPSHOTS/<name>.txt` when that is set.
    pub fn window_snapshot(name: &str, id: &str, events: &[Value], keys: &[KeyCode]) {
        let Some(dir) = std::env::var_os("PIRI_TUI_SYSTEM_SNAPSHOTS") else { return };
        let mut app = App::new(THEME, registry(), "server".to_owned());
        let index = registry().iter().position(|(_, s)| s.id() == id).expect("a screen");
        app.show(index);
        for e in events {
            app.event(e.clone());
        }
        for &k in keys {
            app.key(KeyEvent::from(k));
        }
        let mut buf = Buffer::empty(Rect::new(0, 0, 120, 35));
        app.render(buf.area, &mut buf);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.txt")), text(&buf) + "\n").unwrap();
    }
}
