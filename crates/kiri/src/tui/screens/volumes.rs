//! Volumes: the list with sizes (`volumesizes`) and who uses each, one
//! volume's overview and inspect, create, remove (`rmvol`) and prune.

use std::collections::HashMap;
use std::time::SystemTime;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use serde_json::{Map, Value, json};

use super::images::{Holder, TALL, WIDE, age, dots, encode, holders, secret, short_id, text_of, words};
use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::tui::text::{bytes, clean, clean_lines};
use crate::tui::widgets::{Cell, Column, Row, Table, TextView, panel, put, tabs};

const TABS: [&str; 2] = ["Overview", "Inspect"];
const INSPECT: usize = 1;

#[derive(Debug, Default, Clone)]
struct Volume {
    /// As the engine gave it, for what is sent back.
    name: String,
    driver: String,
    mountpoint: String,
    created: String,
    labels: Vec<(String, String)>,
    options: Vec<(String, String)>,
}

impl Volume {
    /// One made without a name: its own is 64 hex digits.
    fn anonymous(&self) -> bool {
        self.labels.iter().any(|(k, _)| k == "com.docker.volume.anonymous") || (self.name.len() == 64 && self.name.bytes().all(|b| b.is_ascii_hexdigit()))
    }

    fn shown(&self) -> String {
        if self.anonymous() { format!("{} (anonymous)", short_id(&self.name)) } else { clean(&self.name) }
    }
}

fn pairs(v: &Value) -> Vec<(String, String)> {
    v.as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_owned))).collect()
}

fn volume(v: &Value) -> Volume {
    Volume {
        name: v["Name"].as_str().unwrap_or("").to_owned(),
        driver: text_of(&v["Driver"]),
        mountpoint: text_of(&v["Mountpoint"]),
        created: v["CreatedAt"].as_str().unwrap_or("").to_owned(),
        labels: pairs(&v["Labels"]),
        options: pairs(&v["Options"]),
    }
}

/// An option as shown: mount options such as `o=…,password=x` carry secrets.
fn option(name: &str, value: &str, show: bool, theme: &Theme) -> String {
    if show {
        return clean(value);
    }
    if secret(name, value) {
        return dots(theme).to_owned();
    }
    let parts: Vec<String> = value
        .split(',')
        .map(|part| match part.split_once('=') {
            Some((k, v)) if secret(k, v) => format!("{k}={}", dots(theme)),
            _ => part.to_owned(),
        })
        .collect();
    clean(&parts.join(","))
}

/// The inspect answer as JSON lines, secrets among its options dotted out.
fn inspect_lines(info: &Value, show: bool, theme: &Theme) -> Vec<String> {
    let mut info = info.clone();
    if let Some(options) = info.get_mut("Options").and_then(Value::as_object_mut) {
        for (name, value) in options.iter_mut() {
            if let Some(text) = value.as_str() {
                *value = option(name, text, show, theme).into();
            }
        }
    }
    clean_lines(&serde_json::to_string_pretty(&info).unwrap_or_default())
}

#[derive(Debug)]
struct Detail {
    name: String,
    tab: usize,
    inspect: Option<Result<Value, String>>,
    text: TextView,
}

#[derive(Debug)]
pub struct Volumes {
    table: Table,
    volumes: Vec<Volume>,
    holders: Vec<Holder>,
    /// Bytes by name; -1 for one that is not on the engine's disk.
    sizes: HashMap<String, i64>,
    measuring: bool,
    loaded: bool,
    /// The engine says it is stopped: what is listed may be old.
    stopped: bool,
    visible: bool,
    wide: bool,
    inside: bool,
    detail: Option<Detail>,
    secrets: bool,
    /// The names a dialog is about.
    pending: Vec<String>,
    tab_spots: Vec<(Rect, usize)>,
    list_area: Rect,
}

impl Default for Volumes {
    fn default() -> Volumes {
        Volumes {
            table: Table::new(vec![
                Column::new("NAME", 14).grow(3),
                Column::new("SIZE", 8).right(),
                Column::new("DRIVER", 6).optional(3),
                Column::new("USED BY", 10).grow(2).optional(1),
                Column::new("CREATED", 7).optional(2),
            ]),
            volumes: Vec::new(),
            holders: Vec::new(),
            sizes: HashMap::new(),
            measuring: false,
            loaded: false,
            stopped: false,
            visible: false,
            wide: false,
            inside: false,
            detail: None,
            secrets: false,
            pending: Vec::new(),
            tab_spots: Vec::new(),
            list_area: Rect::default(),
        }
    }
}

impl Volumes {
    fn get(&self, name: &str) -> Option<&Volume> {
        self.volumes.iter().find(|v| v.name == name)
    }

    /// The containers that mount it, with where and whether they may write.
    fn users(&self, name: &str) -> Vec<(&Holder, String, bool)> {
        self.holders.iter().filter_map(|h| h.volumes.iter().find(|v| v.0 == name).map(|v| (h, v.1.clone(), v.2))).collect()
    }

    fn size(&self, name: &str) -> (String, f64) {
        match self.sizes.get(name) {
            Some(&n) if n >= 0 => (bytes(n as f64), n as f64),
            Some(_) => ("external".to_owned(), -1.0),
            None if self.measuring => ("…".to_owned(), -2.0),
            None => ("?".to_owned(), -2.0),
        }
    }

    fn redraw_rows(&mut self) {
        let now = SystemTime::now();
        let rows: Vec<Row> = self
            .volumes
            .iter()
            .map(|v| {
                let users = self.users(&v.name).iter().map(|u| u.0.name.clone()).collect::<Vec<_>>().join(", ");
                let (size, number) = self.size(&v.name);
                let (created, old) = age(crate::daemon::time::parse_unix(&v.created) as f64, now);
                Row {
                    id: v.name.clone(),
                    group: String::new(),
                    search: format!("{} {users}", clean(&v.name)),
                    cells: vec![
                        Cell::new(v.shown()).tone(if v.anonymous() { Tone::Muted } else { Tone::Normal }),
                        Cell::new(size).number(number),
                        Cell::new(v.driver.clone()).tone(Tone::Muted),
                        Cell::new(users).tone(Tone::Light),
                        Cell::new(created).number(old),
                    ],
                }
            })
            .collect();
        self.table.set_rows(rows);
    }

    fn measure(&mut self, ctx: &mut Ctx) {
        if !self.volumes.is_empty() {
            self.measuring = true;
            ctx.send("volumesizes", Value::Null);
        }
    }

    fn follow(&mut self, ctx: &mut Ctx) {
        if self.detail.as_ref().is_some_and(|d| self.get(&d.name).is_none()) {
            self.detail = None;
            self.inside = false;
        }
        if !self.visible || !self.wide || self.inside {
            return;
        }
        let Some(name) = self.table.current_id().map(str::to_owned) else { return };
        let tab = self.detail.as_ref().map_or(0, |d| d.tab);
        if self.detail.as_ref().is_none_or(|d| d.name != name) {
            self.open(name, tab, ctx);
        }
    }

    fn open(&mut self, name: String, tab: usize, ctx: &mut Ctx) {
        if self.detail.as_ref().is_none_or(|d| d.name != name) {
            self.detail = Some(Detail { name, tab: 0, inspect: None, text: TextView::wrapped() });
        }
        self.select_tab(tab, ctx);
    }

    fn select_tab(&mut self, tab: usize, ctx: &mut Ctx) {
        let Some(d) = &mut self.detail else { return };
        if d.tab != tab {
            d.tab = tab;
            d.text.top();
            d.text.wrap = tab != INSPECT;
        }
        // Asked only when looked at.
        if tab == INSPECT && d.inspect.is_none() {
            ctx.api("GET", format!("/volumes/{}", encode(&d.name)), None, format!("volumes:inspect:{}", d.name));
        }
    }

    fn targets(&self) -> Vec<String> {
        match &self.detail {
            Some(d) if self.inside => vec![d.name.clone()],
            _ => self.table.targets(),
        }
    }

    fn ask_remove(&mut self, ctx: &mut Ctx) {
        let (used, free): (Vec<String>, Vec<String>) = self.targets().into_iter().partition(|n| !self.users(n).is_empty());
        if free.is_empty() {
            match used.first() {
                Some(name) => {
                    let by = self.users(name).iter().map(|u| u.0.name.clone()).collect::<Vec<_>>().join(", ");
                    ctx.toast(ToastKind::Info, format!("In use by {by}. Remove the container first."));
                }
                None => ctx.toast(ToastKind::Info, "No volume to remove"),
            }
            return;
        }
        let n = free.len();
        let mut body = vec![format!("Remove {n} volume{}? {} data is deleted for good.", if n == 1 { "" } else { "s" }, if n == 1 { "Its" } else { "Their" })];
        if !used.is_empty() {
            body.push(format!("{} in use and left alone.", used.len()));
        }
        body.extend(free.iter().filter_map(|n| self.get(n)).map(|v| format!("  {}  {}", v.shown(), self.size(&v.name).0)));
        self.pending = free;
        ctx.confirm("remove", "Remove volumes", body);
    }

    fn ask_prune(&mut self, all: bool, ctx: &mut Ctx) {
        // As the engine prunes: unused, without driver options, and only the
        // anonymous ones unless all are asked for.
        let gone: Vec<&Volume> = self.volumes.iter().filter(|v| (all || v.anonymous()) && v.options.is_empty() && self.users(&v.name).is_empty()).collect();
        if gone.is_empty() {
            ctx.toast(ToastKind::Info, if all { "No unused volume" } else { "No unused anonymous volume" });
            return;
        }
        let which = if all { "every unused volume, named ones too" } else { "the unused anonymous volumes" };
        let mut body = vec![format!("Remove {which}: {}. Their data is deleted for good.", gone.len())];
        body.extend(gone.iter().map(|v| format!("  {}  {}", v.shown(), self.size(&v.name).0)));
        ctx.confirm(if all { "prune-all" } else { "prune" }, "Prune volumes", body);
    }

    fn ask_create(&mut self, ctx: &mut Ctx) {
        let fields = vec![Field::new("Name (empty: made up)", ""), Field::new("Driver options key=value (empty: a plain volume)", ""), Field::new("Labels key=value", "")];
        ctx.prompt("create", "New volume", fields);
    }

    fn action_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        match key.code {
            KeyCode::Char('c') => self.ask_create(ctx),
            KeyCode::Char('d') | KeyCode::Delete => self.ask_remove(ctx),
            KeyCode::Char('z') => self.ask_prune(false, ctx),
            KeyCode::Char('Z') => self.ask_prune(true, ctx),
            KeyCode::Char('r') => {
                self.sizes.clear();
                self.measure(ctx);
                self.redraw_rows();
            }
            KeyCode::Char('i') => {
                let Some(name) = self.targets().into_iter().next() else { return true };
                self.inside = true;
                self.open(name, INSPECT, ctx);
            }
            _ => return false,
        }
        true
    }

    fn detail_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let Some(d) = &self.detail else {
            self.inside = false;
            return false;
        };
        let tab = d.tab;
        match key.code {
            KeyCode::Tab | KeyCode::Right | KeyCode::BackTab | KeyCode::Left => self.select_tab((tab + 1) % TABS.len(), ctx),
            KeyCode::Char(c @ '1'..='2') => self.select_tab(c as usize - '1' as usize, ctx),
            KeyCode::Char('x') => self.secrets = !self.secrets,
            KeyCode::Char('y') => {
                let text = match (&d.inspect, tab) {
                    (Some(Ok(info)), INSPECT) => inspect_lines(info, self.secrets, &ctx.theme).join("\n"),
                    _ => d.name.clone(),
                };
                ctx.copy(text);
            }
            KeyCode::Esc => {
                self.inside = false;
                if !self.wide {
                    self.detail = None;
                }
            }
            _ if self.action_key(key, ctx) => {}
            _ => return self.detail.as_mut().is_some_and(|d| d.text.key(key)),
        }
        true
    }

    fn lines(&self, d: &Detail, theme: &Theme) -> Vec<Line<'static>> {
        if d.tab == INSPECT {
            return match &d.inspect {
                None => vec![Line::styled("Loading…", theme.fg(Tone::Muted))],
                Some(Err(why)) => vec![Line::styled(why.clone(), theme.fg(Tone::Err))],
                Some(Ok(info)) => inspect_lines(info, self.secrets, theme).into_iter().map(Line::raw).collect(),
            };
        }
        let Some(v) = self.get(&d.name) else { return Vec::new() };
        let pair = |label: &str, value: String| Line::from(vec![Span::styled(format!("{label:<11}"), theme.fg(Tone::Muted)), Span::raw(value)]);
        let mut lines = vec![
            pair("Name", clean(&v.name)),
            pair("Driver", v.driver.clone()),
            pair("Size", self.size(&v.name).0),
            pair("Created", clean(&v.created)),
            pair("Mounted at", v.mountpoint.clone()),
        ];
        for (title, of, masked) in [("Options", &v.options, true), ("Labels", &v.labels, false)] {
            if of.is_empty() {
                continue;
            }
            lines.push(Line::styled(title, theme.fg(Tone::Faint)));
            lines.extend(of.iter().map(|(k, val)| Line::raw(format!("  {}={}", clean(k), if masked { option(k, val, self.secrets, theme) } else { clean(val) }))));
        }
        let users = self.users(&v.name);
        lines.push(Line::default());
        if users.is_empty() {
            lines.push(Line::styled("No container uses it", theme.fg(Tone::Muted)));
        } else {
            lines.push(Line::styled("Used by", theme.fg(Tone::Faint)));
            lines.extend(users.into_iter().map(|(h, at, rw)| {
                Line::from(vec![
                    Span::styled(format!("  {}", h.name), theme.fg(Tone::Light)),
                    Span::raw(format!("  {at}")),
                    Span::styled(format!("{}{}", if rw { "" } else { "  read only" }, if h.live { "  running" } else { "" }), theme.fg(Tone::Faint)),
                ])
            }));
        }
        lines
    }

    fn render_detail(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let Some(mut d) = self.detail.take() else {
            panel(area, buf, theme, "Volume", focused);
            return;
        };
        let title = self.get(&d.name).map(Volume::shown).unwrap_or_default();
        let inside = panel(area, buf, theme, &title, focused);
        if inside.width > 4 && inside.height > 2 {
            let pad = Rect::new(inside.x + 1, inside.y, inside.width - 2, inside.height);
            self.tab_spots = tabs(Rect::new(pad.x, pad.y, pad.width, 1), buf, theme, &TABS, d.tab, focused);
            let gap = if pad.height > 12 { 2 } else { 1 };
            let lines = self.lines(&d, theme);
            d.text.render(Rect::new(pad.x, pad.y + gap, pad.width, pad.height - gap), buf, &lines);
        }
        self.detail = Some(d);
    }
}

/// `key=value` words as a JSON object.
fn object(line: &str) -> Result<Map<String, Value>, String> {
    words(line)?
        .into_iter()
        .map(|w| w.split_once('=').filter(|(k, _)| !k.is_empty()).map(|(k, v)| (k.to_owned(), v.into())).ok_or_else(|| format!("Write key=value, not {w}")))
        .collect()
}

impl Screen for Volumes {
    fn id(&self) -> &'static str {
        "volumes"
    }
    fn title(&self) -> &'static str {
        "Volumes"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        self.measure(ctx);
        self.redraw_rows();
        self.follow(ctx);
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        self.visible = false;
        if !self.wide {
            self.inside = false;
            self.detail = None;
        }
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        self.follow(ctx);
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        match kind {
            "state" => self.stopped = event["state"] == "stopped",
            "lists" => {
                self.holders = holders(event);
                if let Some(all) = event["volumes"].as_array() {
                    let mut volumes: Vec<Volume> = all.iter().map(volume).collect();
                    volumes.sort_by(|a, b| (a.anonymous(), &a.name).cmp(&(b.anonymous(), &b.name)));
                    let new = volumes.iter().any(|v| self.get(&v.name).is_none());
                    self.volumes = volumes;
                    self.loaded = true;
                    if new && self.visible {
                        self.measure(ctx);
                    }
                }
                self.redraw_rows();
                self.follow(ctx);
            }
            "volumesizes" => {
                self.measuring = false;
                self.sizes = event["sizes"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_i64()?))).collect();
                self.redraw_rows();
            }
            "tui-api" => {
                let Some(tag) = event["tag"].as_str().and_then(|t| t.strip_prefix("volumes:")) else { return };
                let ok = event["ok"] == true;
                let (kind, name) = tag.split_once(':').unwrap_or((tag, ""));
                match kind {
                    "inspect" => {
                        if let Some(d) = self.detail.as_mut().filter(|d| d.name == name) {
                            d.inspect = Some(if ok { Ok(event["body"].clone()) } else { Err(clean(event["error"].as_str().unwrap_or("the engine refused"))) });
                        }
                    }
                    "create" if ok => {
                        ctx.toast(ToastKind::Ok, format!("Created volume {}", text_of(&event["body"]["Name"])));
                        ctx.send("refresh", Value::Null);
                    }
                    "prune" if ok => {
                        let n = event["body"]["VolumesDeleted"].as_array().map_or(0, Vec::len);
                        ctx.toast(ToastKind::Ok, format!("Removed {n} volume{}", if n == 1 { "" } else { "s" }));
                        ctx.send("refresh", Value::Null);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if self.inside {
            return self.detail_key(key, ctx);
        }
        let current = self.table.current_id().map(str::to_owned);
        match key.code {
            KeyCode::Enter | KeyCode::Char('l') => {
                if let Some(name) = current {
                    let tab = self.detail.as_ref().map_or(0, |d| d.tab);
                    self.inside = true;
                    self.open(name, tab, ctx);
                }
            }
            KeyCode::Char(c @ '1'..='2') if self.wide => self.select_tab(c as usize - '1' as usize, ctx),
            KeyCode::Char('y') => {
                if let Some(name) = current {
                    ctx.copy(name);
                }
            }
            _ if self.action_key(key, ctx) => {}
            _ => {
                if !self.table.key(key) {
                    return false;
                }
                self.follow(ctx);
            }
        }
        true
    }

    fn on_mouse(&mut self, m: MouseEvent, ctx: &mut Ctx) {
        let inside = |r: Rect| m.column >= r.x && m.column < r.right() && m.row >= r.y && m.row < r.bottom();
        let click = m.kind == MouseEventKind::Down(MouseButton::Left);
        if let Some(&(_, tab)) = self.tab_spots.iter().find(|(r, _)| click && inside(*r)) {
            if self.detail.is_some() {
                self.inside = true;
                self.select_tab(tab, ctx);
            }
            return;
        }
        if inside(self.list_area) {
            let hit = self.table.mouse(m);
            if hit || !click {
                self.inside = false;
                self.follow(ctx);
            }
            return;
        }
        if let Some(d) = &mut self.detail {
            if click {
                self.inside = true;
            }
            d.text.mouse(m);
        }
    }

    fn on_filter(&mut self, filter: &str) {
        self.inside = false;
        self.table.set_filter(filter);
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        let names = std::mem::take(&mut self.pending);
        match tag {
            "remove" => {
                for name in names {
                    ctx.send("rmvol", json!({"name": name}));
                }
                self.table.clear_marks();
            }
            "prune" => ctx.api("POST", "/volumes/prune", None, "volumes:prune"),
            "prune-all" => ctx.api("POST", format!("/volumes/prune?filters={}", encode(r#"{"all":["true"]}"#)), None, "volumes:prune"),
            _ => {}
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        if tag != "create" {
            return;
        }
        let value = |i: usize| values.get(i).map_or("", |v| v.trim());
        match (object(value(1)), object(value(2))) {
            (Ok(options), Ok(labels)) => {
                let body = json!({"Name": value(0), "Driver": "local", "DriverOpts": options, "Labels": labels});
                ctx.api("POST", "/volumes/create", Some(body), "volumes:create");
            }
            (Err(why), _) | (_, Err(why)) => ctx.toast(ToastKind::Error, why),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        self.tab_spots.clear();
        self.list_area = Rect::default();
        let beside = area.width >= WIDE;
        self.wide = beside || (area.height >= TALL && area.width >= 60);
        if !self.wide && self.inside {
            self.render_detail(area, buf, theme, focused);
            return;
        }
        let list = if beside {
            Rect::new(area.x, area.y, area.width - (area.width * 2 / 5).max(54), area.height)
        } else if self.wide {
            Rect::new(area.x, area.y, area.width, area.height / 2)
        } else {
            area
        };
        self.list_area = list;
        let total: i64 = self.volumes.iter().filter_map(|v| self.sizes.get(&v.name)).filter(|n| **n > 0).sum();
        let mut title = if self.loaded { format!("Volumes {}", self.volumes.len()) } else { "Volumes".to_owned() };
        if self.stopped {
            title += ", engine stopped";
        }
        if total > 0 {
            title += &format!(", {}", bytes(total as f64));
        }
        if self.table.marked() > 0 {
            title += &format!(", {} marked", self.table.marked());
        }
        let inside = panel(list, buf, theme, &title, focused && !(self.wide && self.inside));
        let empty = if self.stopped { "The engine is stopped." } else if self.loaded { "No volumes. c creates one." } else { "Waiting for the engine…" };
        self.table.render(inside, buf, theme, focused && !self.inside, empty);
        if self.measuring && inside.height > 2 {
            put(buf, inside.x + 2, inside.bottom() - 1, inside.width - 2, "measuring sizes…", theme.fg(Tone::Faint), theme);
        }
        if self.wide {
            let detail = if beside { Rect::new(list.right(), area.y, area.width - list.width, area.height) } else { Rect::new(area.x, list.bottom(), area.width, area.height - list.height) };
            self.render_detail(detail, buf, theme, focused && self.inside);
        }
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        let mut all = if self.inside {
            vec![
                Action::new("Esc", KeyCode::Esc, "back").hint(),
                Action::new("Tab", KeyCode::Tab, "next tab").hint(),
                Action::new("x", C('x'), "show or hide secrets"),
                Action::new("y", C('y'), "copy name or inspect"),
            ]
        } else {
            vec![
                Action::new("Enter", KeyCode::Enter, "details").hint(),
                Action::new("space", C(' '), "mark"),
                Action::new("a", C('a'), "mark all"),
                Action::new("o O", C('o'), "sort, reverse"),
                Action::new("y", C('y'), "copy name"),
            ]
        };
        all.extend([
            Action::new("c", C('c'), "create").hint(),
            Action::new("d", C('d'), "remove").hint(),
            Action::new("i", C('i'), "inspect"),
            Action::new("z", C('z'), "prune anonymous").hint(),
            Action::new("Z", C('Z'), "prune all unused"),
            Action::new("r", C('r'), "measure sizes again"),
        ]);
        all
    }

    fn count(&self) -> Option<usize> {
        self.loaded.then_some(self.volumes.len())
    }
}

#[cfg(test)]
#[path = "volumes_tests.rs"]
mod tests;
