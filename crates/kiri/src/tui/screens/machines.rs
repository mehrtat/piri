//! Machines: the long-lived Linux machines of `piri machine`. The window has no
//! view for them; they are containers with the machine label, so the list comes
//! from the lists, start, stop and delete ask the engine, and create and shell
//! run `piri machine` in the person's terminal.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use serde_json::Value;

use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::machine::LABEL;
use crate::tui::text::clean;
use crate::tui::widgets::{Cell, Column, Row, Table, panel, put};

/// The distros `piri machine create --distro` knows.
const DISTROS: [&str; 7] = ["ubuntu", "debian", "alpine", "fedora", "arch", "rocky", "opensuse"];
/// Lines under the list about the machine under the cursor.
const ABOUT: u16 = 7;

#[derive(Debug, Clone)]
struct Machine {
    id: String,
    /// The machine's name, cleaned.
    name: String,
    /// As the engine gave it, for `piri machine`.
    raw: String,
    image: String,
    state: String,
    status: String,
}

impl Machine {
    fn running(&self) -> bool {
        matches!(self.state.as_str(), "running" | "restarting")
    }
}

#[derive(Debug)]
pub struct Machines {
    table: Table,
    items: Vec<Machine>,
    loaded: bool,
    stopped: bool,
    /// The machines a confirm is about.
    pending: Vec<String>,
    list_area: Rect,
}

impl Default for Machines {
    fn default() -> Machines {
        Machines {
            table: Table::new(vec![
                Column::new("", 1),
                Column::new("NAME", 12).grow(2),
                Column::new("IMAGE", 14).grow(2).optional(1),
                Column::new("STATUS", 16).grow(2),
            ]),
            items: Vec::new(),
            loaded: false,
            stopped: false,
            pending: Vec::new(),
            list_area: Rect::default(),
        }
    }
}

fn text_of(v: &Value) -> String {
    clean(v.as_str().unwrap_or(""))
}

/// This program, to run again as `piri machine …`.
fn piri(args: &[&str]) -> Vec<String> {
    let exe = std::env::current_exe().map_or_else(|_| "piri".to_owned(), |p| p.to_string_lossy().into_owned());
    std::iter::once(exe).chain(["machine"].iter().chain(args).map(|a| (*a).to_owned())).collect()
}

/// A name the engine takes for a container, and that is not read as an option.
fn valid_name(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) && name.len() <= 60 && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// The arguments of `piri machine create` for what the form holds.
fn create_args(values: &[String]) -> Result<Vec<String>, String> {
    let value = |i: usize| values.get(i).map(|v| v.trim()).unwrap_or_default();
    let (name, distro, image, systemd) = (value(0), value(1), value(2), value(3).to_ascii_lowercase());
    if !valid_name(name) {
        return Err("A name starts with a letter or digit and has letters, digits, . _ and -".to_owned());
    }
    let mut args = vec!["create".to_owned(), name.to_owned()];
    if !image.is_empty() {
        if image.starts_with('-') || image.contains(char::is_whitespace) {
            return Err(format!("{} is not an image name", clean(image)));
        }
        args.extend(["--image".to_owned(), image.to_owned()]);
    } else {
        let distro = if distro.is_empty() { "ubuntu" } else { distro };
        if !DISTROS.contains(&distro) {
            return Err(format!("The distros are: {}", DISTROS.join(", ")));
        }
        args.extend(["--distro".to_owned(), distro.to_owned()]);
    }
    match systemd.as_str() {
        "" | "n" | "no" => {}
        "y" | "yes" => args.push("--systemd".to_owned()),
        _ => return Err("systemd: answer yes or no".to_owned()),
    }
    Ok(args)
}

impl Machines {
    fn get(&self, id: &str) -> Option<&Machine> {
        self.items.iter().find(|m| m.id == id)
    }

    fn current(&self) -> Option<&Machine> {
        self.table.current_id().and_then(|id| self.get(id))
    }

    fn redraw_rows(&mut self, theme: &Theme) {
        let rows = self
            .items
            .iter()
            .map(|m| {
                let (mark, tone) = match m.state.as_str() {
                    "running" => (theme.glyph("●", "*"), Tone::Ok),
                    "restarting" | "paused" => (theme.glyph("◑", "="), Tone::Warn),
                    _ => (theme.glyph("○", "-"), Tone::Faint),
                };
                Row {
                    id: m.id.clone(),
                    group: String::new(),
                    search: m.state.clone(),
                    cells: vec![
                        Cell::new(mark).tone(tone),
                        Cell::new(m.name.clone()),
                        Cell::new(m.image.clone()).tone(Tone::Muted),
                        Cell::new(m.status.clone()).tone(if m.running() { Tone::Normal } else { Tone::Muted }),
                    ],
                }
            })
            .collect();
        self.table.set_rows(rows);
    }

    /// Starts, stops or restarts the marked machines, those it fits.
    fn act(&mut self, verb: &'static str, applies: impl Fn(&Machine) -> bool, ctx: &mut Ctx) {
        let ids: Vec<String> = self.table.targets().into_iter().filter(|id| self.get(id).is_some_and(&applies)).collect();
        if ids.is_empty() {
            ctx.toast(ToastKind::Info, format!("Nothing to {verb}"));
        }
        for id in ids {
            ctx.api("POST", format!("/containers/{id}/{verb}"), None, format!("machines:{verb}"));
        }
        self.table.clear_marks();
    }

    fn shell(&self, ctx: &mut Ctx) {
        match self.current() {
            Some(m) if !m.running() => ctx.toast(ToastKind::Info, format!("{} is not running (s starts it)", m.name)),
            Some(m) if !valid_name(&m.raw) => ctx.toast(ToastKind::Info, format!("piri machine cannot take the name {}", m.name)),
            Some(m) => ctx.run(piri(&["shell", &m.raw])),
            None => {}
        }
    }

    fn about(&self, m: &Machine, theme: &Theme) -> Vec<Line<'static>> {
        let pair = |label: &str, value: String| Line::from(vec![Span::styled(format!("{label:<8}"), theme.fg(Tone::Muted)), Span::raw(value)]);
        vec![
            pair("Name", m.name.clone()),
            pair("Image", m.image.clone()),
            pair("Status", m.status.clone()),
            pair("Shell", format!("piri machine shell {}", m.name)),
            Line::styled("The home folders (/home) are this server's.", theme.fg(Tone::Faint)),
        ]
    }
}

impl Screen for Machines {
    fn id(&self) -> &'static str {
        "machines"
    }
    fn title(&self) -> &'static str {
        "Machines"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        ctx.send("refresh", Value::Null);
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        match kind {
            "lists" => {
                let mut items: Vec<Machine> = event["containers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| {
                        let raw = c["Labels"][LABEL].as_str()?.to_owned();
                        Some(Machine {
                            id: c["Id"].as_str().unwrap_or("").to_owned(),
                            name: clean(&raw),
                            raw,
                            image: text_of(&c["Image"]),
                            state: text_of(&c["State"]),
                            status: text_of(&c["Status"]),
                        })
                    })
                    .collect();
                items.sort_by(|a, b| a.name.cmp(&b.name));
                (self.loaded, self.stopped) = (true, false);
                self.items = items;
                self.redraw_rows(&ctx.theme);
            }
            "state" => self.stopped = event["state"] == "stopped",
            "tui-api" if event["ok"] == true && event["tag"].as_str().is_some_and(|t| t.starts_with("machines:")) => {
                let done = match event["tag"].as_str() {
                    Some("machines:delete") => "Machine deleted",
                    Some("machines:start") => "Machine started",
                    Some("machines:stop") => "Machine stopped",
                    _ => "Machine restarted",
                };
                ctx.toast(ToastKind::Ok, done);
                ctx.send("refresh", Value::Null);
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        match key.code {
            KeyCode::Char('n') => ctx.prompt(
                "create",
                "New machine",
                vec![
                    Field::new("Name", ""),
                    Field::new(format!("Distro ({})", DISTROS.join(" ")), "ubuntu"),
                    Field::new("Or an image (leave empty for the distro)", ""),
                    Field::new("Run systemd in it (yes/no)", "no"),
                ],
            ),
            KeyCode::Enter | KeyCode::Char('e') => self.shell(ctx),
            KeyCode::Char('s') => self.act("start", |m| !m.running(), ctx),
            KeyCode::Char('S') => self.act("stop", Machine::running, ctx),
            KeyCode::Char('r') => self.act("restart", |_| true, ctx),
            KeyCode::Char('y') => {
                if let Some(m) = self.current() {
                    ctx.copy(format!("piri machine shell {}", m.name));
                }
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                self.pending = self.table.targets();
                let names: Vec<String> = self.pending.iter().filter_map(|id| self.get(id)).map(|m| m.name.clone()).collect();
                if names.is_empty() {
                    return true;
                }
                let mut body = vec![
                    format!("Delete {}?", names.join(", ")),
                    "Everything installed or saved inside it is lost.".to_owned(),
                    "The home folders under /home stay: they are this server's.".to_owned(),
                ];
                if self.pending.iter().any(|id| self.get(id).is_some_and(Machine::running)) {
                    body.push("A running one is stopped by force.".to_owned());
                }
                ctx.confirm("delete", "Delete machine", body);
            }
            _ => return self.table.key(key),
        }
        true
    }

    fn on_mouse(&mut self, m: MouseEvent, _ctx: &mut Ctx) {
        let inside = self.list_area;
        let over = m.column >= inside.x && m.column < inside.right() && m.row >= inside.y && m.row < inside.bottom();
        if over || m.kind != MouseEventKind::Down(MouseButton::Left) {
            self.table.mouse(m);
        }
    }

    fn on_filter(&mut self, filter: &str) {
        self.table.set_filter(filter);
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        if tag == "delete" {
            for id in std::mem::take(&mut self.pending) {
                ctx.api("DELETE", format!("/containers/{id}?force=1&v=1"), None, "machines:delete");
            }
            self.table.clear_marks();
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        if tag != "create" {
            return;
        }
        match create_args(&values) {
            Ok(args) => ctx.run(piri(&args.iter().map(String::as_str).collect::<Vec<_>>())),
            Err(why) => ctx.toast(ToastKind::Error, why),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let running = self.items.iter().filter(|m| m.running()).count();
        let mut title = format!("Machines {running}/{} running", self.items.len());
        if self.table.marked() > 0 {
            title += &format!(", {} marked", self.table.marked());
        }
        let inside = panel(area, buf, theme, &title, focused);
        if inside.width < 4 || inside.height == 0 {
            return;
        }
        self.list_area = inside;
        if self.stopped {
            put(buf, inside.x + 1, inside.y, inside.width - 2, "The engine is not running, or this account cannot reach it.", theme.fg(Tone::Err), theme);
            return;
        }
        let about = self.current().map(|m| self.about(m, theme)).filter(|_| inside.height > ABOUT + 5);
        let list = if about.is_some() { Rect::new(inside.x, inside.y, inside.width, inside.height - ABOUT) } else { inside };
        self.list_area = list;
        let empty = if self.loaded { "No machines. n makes one." } else { "Waiting for the engine…" };
        self.table.render(list, buf, theme, focused, empty);
        if let Some(lines) = about {
            let rule = theme.glyph("─", "-").repeat(inside.width as usize);
            put(buf, inside.x, list.bottom(), inside.width, &rule, theme.fg(Tone::Faint), theme);
            for (i, line) in lines.iter().enumerate() {
                crate::tui::widgets::put_line(buf, inside.x + 2, list.bottom() + 1 + i as u16, inside.width - 2, line);
            }
        }
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        vec![
            Action::new("n", C('n'), "new machine").hint(),
            Action::new("e", C('e'), "shell").hint(),
            Action::new("s", C('s'), "start").hint(),
            Action::new("S", C('S'), "stop").hint(),
            Action::new("d", C('d'), "delete").hint(),
            Action::new("r", C('r'), "restart"),
            Action::new("y", C('y'), "copy the shell command"),
            Action::new("space", C(' '), "mark"),
            Action::new("o O", C('o'), "sort, reverse"),
        ]
    }

    fn count(&self) -> Option<usize> {
        self.loaded.then_some(self.items.len())
    }
}

#[cfg(test)]
#[path = "machines_tests.rs"]
mod tests;
