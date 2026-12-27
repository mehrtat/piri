//! Containers: the list with live CPU and memory, grouped by Compose project,
//! and one container's overview, logs, stats, inspect, env, ports, mounts and
//! files.

use std::collections::{HashMap, VecDeque};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde_json::{Value, json};

use super::{Action, Ctx, Field, Menu, Screen, Theme, ToastKind, Tone};
use crate::tui::text::{bytes, clean, clean_lines};
use crate::tui::widgets::{self, Cell, Column, LogView, Row, Table, TextView, gauge, panel, put, sparkline, tabs};

/// From this width the detail is beside the list and both are whole; below
/// it, from this height, under the list; else it opens over the list.
const WIDE: u16 = 120;
const TALL: u16 = 28;
/// Seconds between CPU and memory samples of the list.
const POLL: u8 = 2;
/// The most containers sampled in one round.
const SAMPLED: usize = 64;
const HISTORY: usize = 120;

const TABS: [&str; 8] = ["Overview", "Logs", "Stats", "Inspect", "Env", "Ports", "Mounts", "Files"];
const LOGS: usize = 1;
const STATS: usize = 2;
const INSPECT: usize = 3;
const ENV: usize = 4;
const PORTS: usize = 5;
const MOUNTS: usize = 6;
const FILES: usize = 7;

#[derive(Debug, Default, Clone)]
struct Item {
    id: String,
    /// As shown: cleaned.
    name: String,
    /// As the engine gave it, for what is sent back.
    raw_name: String,
    image: String,
    state: String,
    status: String,
    ports: String,
    project: String,
    service: String,
    command: String,
}

impl Item {
    fn running(&self) -> bool {
        matches!(self.state.as_str(), "running" | "restarting")
    }
    fn paused(&self) -> bool {
        self.state == "paused"
    }
}

/// The list's figures for one container.
#[derive(Debug, Default)]
struct Usage {
    cpu: VecDeque<f64>,
    mem: f64,
    /// The engine's CPU and system counters at the last sample.
    before: Option<(f64, f64)>,
}

fn push(history: &mut VecDeque<f64>, v: f64) {
    history.push_back(v);
    while history.len() > HISTORY {
        history.pop_front();
    }
}

/// The open container's live figures, from the backend's `stats` stream.
#[derive(Debug, Default)]
struct Series {
    cpu: VecDeque<f64>,
    mem: VecDeque<f64>,
    last: Value,
}

#[derive(Debug, Default)]
struct Files {
    path: String,
    entries: Vec<Value>,
    at: usize,
    loading: bool,
    error: String,
    /// A file's name and its lines.
    preview: Option<(String, Vec<String>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stream {
    None,
    Logs,
    Stats,
}

#[derive(Debug)]
struct Detail {
    id: String,
    tab: usize,
    info: Option<Value>,
    logs: LogView,
    stream: Stream,
    text: TextView,
    series: Series,
    files: Files,
}

impl Detail {
    fn new(id: String, tab: usize) -> Detail {
        Detail { id, tab, info: None, logs: LogView::new(), stream: Stream::None, text: TextView::wrapped(), series: Series::default(), files: Files::default() }
    }
}

impl Default for Containers {
    fn default() -> Containers {
        Containers::new()
    }
}

#[derive(Debug)]
pub struct Containers {
    table: Table,
    items: Vec<Item>,
    usage: HashMap<String, Usage>,
    detail: Option<Detail>,
    /// Keys go to the detail, not the list.
    inside: bool,
    wide: bool,
    visible: bool,
    loaded: bool,
    since_poll: u8,
    secrets: bool,
    start_errors: HashMap<String, String>,
    /// The containers a dialog is about.
    pending: Vec<String>,
    tab_spots: Vec<(Rect, usize)>,
    list_area: Rect,
}

fn text_of(v: &Value) -> String {
    clean(v.as_str().unwrap_or(""))
}

fn ports_of(c: &Value, theme: &Theme) -> String {
    let arrow = theme.glyph("→", "->");
    let mut all: Vec<String> = Vec::new();
    for p in c["Ports"].as_array().into_iter().flatten() {
        let private = p["PrivatePort"].as_u64().unwrap_or(0);
        let kind = p["Type"].as_str().unwrap_or("tcp");
        let suffix = if kind == "tcp" { String::new() } else { format!("/{}", clean(kind)) };
        let one = match p["PublicPort"].as_u64() {
            Some(public) => format!("{public}{arrow}{private}{suffix}"),
            None => format!("{private}{suffix}"),
        };
        // IPv4 and IPv6 bindings of one port read the same.
        if !all.contains(&one) {
            all.push(one);
        }
    }
    all.join(", ")
}

/// The engine's status sentence as a short age and its length in seconds
/// (for sorting): "Up 3 hours (healthy)" is "3h", "Exited (1) 2 days ago" is
/// "exit 1".
fn uptime(state: &str, status: &str) -> (String, f64) {
    if let Some(rest) = status.strip_prefix("Exited (") {
        return (format!("exit {}", clean(rest.split(')').next().unwrap_or(""))), -1.0);
    }
    let Some(up) = status.strip_prefix("Up ") else { return (clean(state), -1.0) };
    let up = up.split(" (").next().unwrap_or(up);
    let number = up.split(' ').find_map(|w| w.parse::<u32>().ok()).unwrap_or(1);
    let units: [(&str, &str, u32); 7] = [("second", "s", 1), ("minute", "m", 60), ("hour", "h", 3600), ("day", "d", 86_400), ("week", "w", 604_800), ("month", "mo", 2_592_000), ("year", "y", 31_536_000)];
    match units.iter().find(|(word, ..)| up.contains(word)) {
        Some(&(_, short, seconds)) => (format!("{number}{short}"), f64::from(number) * f64::from(seconds)),
        None => (clean(up), 0.0),
    }
}

/// The page leaves these out too: the engine's own probes and buildx's workers.
fn hidden(c: &Value) -> bool {
    c["Labels"]["io.kiri.probe"].is_string() || c["Names"][0].as_str().is_some_and(|n| n.trim_start_matches('/').starts_with("buildx_buildkit_"))
}

fn item(c: &Value, theme: &Theme) -> Item {
    let raw_name = c["Names"][0].as_str().unwrap_or("").trim_start_matches('/').to_owned();
    let id = c["Id"].as_str().unwrap_or("").to_owned();
    let name = if raw_name.is_empty() { id.chars().take(12).collect() } else { clean(&raw_name) };
    Item {
        name,
        raw_name,
        image: text_of(&c["Image"]),
        state: text_of(&c["State"]),
        status: text_of(&c["Status"]),
        ports: ports_of(c, theme),
        project: text_of(&c["Labels"]["com.docker.compose.project"]),
        service: text_of(&c["Labels"]["com.docker.compose.service"]),
        command: text_of(&c["Command"]),
        id,
    }
}

/// Whether a variable's value is kept off the screen until asked for.
fn secret(name: &str, value: &str) -> bool {
    let name = name.to_ascii_uppercase();
    ["PASS", "SECRET", "TOKEN", "KEY", "PWD", "CREDENTIAL", "AUTH", "PRIVATE", "DSN", "COOKIE", "SALT", "SIGNATURE", "WEBHOOK"].iter().any(|w| name.contains(w))
        // A password inside an address: scheme://user:password@host.
        || value.split_once("://").is_some_and(|(_, rest)| rest.split('/').next().is_some_and(|authority| authority.contains(':') && authority.contains('@')))
}

fn masked(env: &str, show: bool, theme: &Theme) -> (String, String) {
    let (name, value) = env.split_once('=').unwrap_or((env, ""));
    let value = if !show && !value.is_empty() && secret(name, value) { theme.glyph("••••••••", "********").to_owned() } else { clean(value) };
    (clean(name), value)
}

/// The inspect answer as JSON lines, with secret variables masked unless shown.
fn inspect_lines(info: &Value, show: bool, theme: &Theme) -> Vec<String> {
    let mut info = info.clone();
    if !show && let Some(env) = info.pointer_mut("/Config/Env").and_then(Value::as_array_mut) {
        for e in env {
            let (name, value) = masked(e.as_str().unwrap_or(""), false, theme);
            *e = format!("{name}={value}").into();
        }
    }
    clean_lines(&serde_json::to_string_pretty(&info).unwrap_or_default())
}

fn state_mark(item: &Item, theme: &Theme) -> (&'static str, Tone) {
    match item.state.as_str() {
        "running" => (theme.glyph("●", "*"), Tone::Ok),
        "paused" => (theme.glyph("◑", "="), Tone::Warn),
        "restarting" => (theme.glyph("◌", "~"), Tone::Warn),
        "dead" => (theme.glyph("✗", "x"), Tone::Err),
        _ => (theme.glyph("○", "-"), Tone::Faint),
    }
}

fn pair(theme: &Theme, label: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![Span::styled(format!("{label:<11}"), theme.fg(Tone::Muted)), Span::raw(value.into())])
}

impl Containers {
    pub fn new() -> Containers {
        Containers {
            table: Table::new(vec![
                Column::new("", 1),
                Column::new("NAME", 12).grow(2),
                Column::new("IMAGE", 10).grow(4).optional(3),
                Column::new("UPTIME", 7).optional(4),
                Column::new("PORTS", 8).grow(1).optional(5),
                Column::new("CPU", 9).optional(2),
                Column::new("MEM", 7).right().optional(1),
            ]),
            items: Vec::new(),
            usage: HashMap::new(),
            detail: None,
            inside: false,
            wide: false,
            visible: false,
            loaded: false,
            since_poll: 0,
            secrets: false,
            start_errors: HashMap::new(),
            pending: Vec::new(),
            tab_spots: Vec::new(),
            list_area: Rect::default(),
        }
    }

    fn get(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    fn rows(&self, theme: &Theme) -> Vec<Row> {
        let grouped = self.items.iter().any(|i| !i.project.is_empty());
        self.items
            .iter()
            .map(|i| {
                let (mark, tone) = state_mark(i, theme);
                let usage = self.usage.get(&i.id).filter(|_| i.running() || i.paused());
                let (cpu, mem) = match usage {
                    Some(u) => {
                        let now = u.cpu.back().copied();
                        let cpu = now.map_or_else(String::new, |v| format!("{} {v:>3.0}%", sparkline(&u.cpu, 4, 100.0, theme)));
                        (Cell::new(cpu).tone(Tone::Light).number(now.unwrap_or(0.0)), Cell::new(if u.mem > 0.0 { bytes(u.mem) } else { String::new() }).number(u.mem))
                    }
                    None => (Cell::new("").number(-1.0), Cell::new("").number(-1.0)),
                };
                Row {
                    id: i.id.clone(),
                    group: if grouped { i.project.clone() } else { String::new() },
                    search: format!("{} {} {}", i.id, i.state, i.service),
                    cells: vec![
                        Cell::new(mark).tone(tone),
                        Cell::new(i.name.clone()),
                        Cell::new(i.image.clone()).tone(Tone::Muted),
                        {
                            let (age, seconds) = uptime(&i.state, &i.status);
                            let tone = if i.status.contains("(unhealthy)") { Tone::Warn } else if i.running() { Tone::Normal } else { Tone::Muted };
                            Cell::new(age).tone(tone).number(seconds)
                        },
                        Cell::new(i.ports.clone()),
                        cpu,
                        mem,
                    ],
                }
            })
            .collect()
    }

    fn redraw_rows(&mut self, theme: &Theme) {
        let rows = self.rows(theme);
        self.table.set_rows(rows);
    }

    fn poll(&mut self, ctx: &mut Ctx) {
        self.since_poll = 0;
        let running: Vec<String> = self.items.iter().filter(|i| i.running()).map(|i| i.id.clone()).take(SAMPLED).collect();
        if !running.is_empty() {
            ctx.stats(running);
        }
    }

    /// Starts and stops the backend's streams to match what is on screen: it
    /// has one log stream and one stats stream.
    fn streams(&mut self, ctx: &mut Ctx) {
        let visible = self.visible;
        let Some(d) = &mut self.detail else { return };
        let want = match d.tab {
            LOGS if visible => Stream::Logs,
            STATS if visible => Stream::Stats,
            _ => Stream::None,
        };
        if want == d.stream {
            return;
        }
        match d.stream {
            Stream::Logs => ctx.send("logsstop", Value::Null),
            Stream::Stats => ctx.send("statsstop", Value::Null),
            Stream::None => {}
        }
        match want {
            Stream::Logs => {
                d.logs.clear();
                ctx.send("logs", json!({"id": d.id}));
            }
            Stream::Stats => {
                d.series = Series::default();
                ctx.send("stats", json!({"id": d.id}));
            }
            Stream::None => {}
        }
        d.stream = want;
    }

    fn close(&mut self, ctx: &mut Ctx) {
        if let Some(mut d) = self.detail.take() {
            match std::mem::replace(&mut d.stream, Stream::None) {
                Stream::Logs => ctx.send("logsstop", Value::Null),
                Stream::Stats => ctx.send("statsstop", Value::Null),
                Stream::None => {}
            }
        }
        self.inside = false;
    }

    /// Shows the container `id` in the detail pane, on `tab`.
    fn open(&mut self, id: String, tab: usize, ctx: &mut Ctx) {
        if self.detail.as_ref().is_none_or(|d| d.id != id) {
            let inside = self.inside;
            self.close(ctx);
            self.inside = inside;
            ctx.send("inspect", json!({"id": id}));
            self.detail = Some(Detail::new(id, tab));
        }
        self.select_tab(tab, ctx);
    }

    fn select_tab(&mut self, tab: usize, ctx: &mut Ctx) {
        let Some(d) = &mut self.detail else { return };
        if d.tab != tab {
            d.tab = tab;
            d.text.top();
            // JSON and the environment are read line by line.
            d.text.wrap = tab != INSPECT;
        }
        if tab == FILES && d.files.path.is_empty() {
            self.list_files("/".to_owned(), ctx);
        }
        self.streams(ctx);
    }

    fn list_files(&mut self, path: String, ctx: &mut Ctx) {
        let Some(d) = &mut self.detail else { return };
        let Some(name) = self.items.iter().find(|i| i.id == d.id).map(|i| i.raw_name.clone()) else { return };
        d.files = Files { path: path.clone(), loading: true, ..Files::default() };
        ctx.send("files", json!({"name": name, "path": path}));
    }

    /// Beside the list, the detail follows the cursor; a closed or gone
    /// container's detail closes.
    fn follow(&mut self, ctx: &mut Ctx) {
        if self.detail.as_ref().is_some_and(|d| self.get(&d.id).is_none()) {
            self.close(ctx);
        }
        if !self.visible || !self.wide || self.inside {
            return;
        }
        let Some(id) = self.table.current_id().map(str::to_owned) else { return };
        let tab = self.detail.as_ref().map_or(0, |d| d.tab);
        if self.detail.as_ref().is_none_or(|d| d.id != id) {
            self.open(id, tab, ctx);
        }
    }

    /// What an action is about: the open container while in it, else the
    /// marked rows or the one under the cursor.
    fn targets(&self) -> Vec<String> {
        match &self.detail {
            Some(d) if self.inside => vec![d.id.clone()],
            _ => self.table.targets(),
        }
    }

    fn names(&self, ids: &[String]) -> Vec<String> {
        ids.iter().filter_map(|id| self.get(id)).map(|i| i.name.clone()).collect()
    }

    fn act(&mut self, action: &str, applies: impl Fn(&Item) -> bool, ctx: &mut Ctx) {
        let ids: Vec<String> = self.targets().into_iter().filter(|id| self.get(id).is_some_and(&applies)).collect();
        if ids.is_empty() {
            ctx.toast(ToastKind::Info, format!("Nothing to {action}"));
        }
        for id in ids {
            ctx.send("container", json!({"action": action, "id": id}));
        }
        self.table.clear_marks();
    }

    /// The actions on containers, the same from the list and the detail.
    fn action_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        match key.code {
            KeyCode::Char('s') => self.act("start", |i| !i.running() && !i.paused(), ctx),
            KeyCode::Char('S') => self.act("stop", |i| i.running() || i.paused(), ctx),
            KeyCode::Char('r') => self.act("restart", |_| true, ctx),
            KeyCode::Char('p') => {
                // Paused ones resume; running ones pause.
                let paused = self.targets().iter().any(|id| self.get(id).is_some_and(Item::paused));
                if paused {
                    self.act("unpause", Item::paused, ctx);
                } else {
                    self.act("pause", Item::running, ctx);
                }
            }
            KeyCode::Char('K') => {
                self.pending = self.targets().into_iter().filter(|id| self.get(id).is_some_and(|i| i.running() || i.paused())).collect();
                if self.pending.is_empty() {
                    ctx.toast(ToastKind::Info, "Nothing to kill");
                } else {
                    let mut body = vec!["Kill without giving it time to stop:".to_owned()];
                    body.extend(self.names(&self.pending).into_iter().map(|n| format!("  {n}")));
                    ctx.confirm("kill", "Kill", body);
                }
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                self.pending = self.targets();
                if self.pending.is_empty() {
                    return true;
                }
                let n = self.pending.len();
                let mut body = vec![format!("Remove {n} container{} and {} anonymous volumes?", if n == 1 { "" } else { "s" }, if n == 1 { "its" } else { "their" })];
                if self.pending.iter().any(|id| self.get(id).is_some_and(|i| i.running() || i.paused())) {
                    body.push("Running ones are stopped by force.".to_owned());
                }
                body.extend(self.names(&self.pending).into_iter().map(|n| format!("  {n}")));
                ctx.confirm("remove", "Remove", body);
            }
            KeyCode::Char('n') => {
                let ids = self.targets();
                match ids.first().and_then(|id| self.get(id)) {
                    Some(i) if ids.len() == 1 => {
                        let field = Field::new("New name", i.raw_name.clone());
                        self.pending = ids.clone();
                        ctx.prompt("rename", "Rename", vec![field]);
                    }
                    _ => ctx.toast(ToastKind::Info, "Rename one container at a time"),
                }
            }
            KeyCode::Char('e') => {
                let id = match &self.detail {
                    Some(d) if self.inside => Some(d.id.clone()),
                    _ => self.table.current_id().map(str::to_owned),
                };
                match id.and_then(|id| self.get(&id)) {
                    Some(i) if i.running() => ctx.shell(i.id.clone(), i.name.clone()),
                    Some(i) => ctx.toast(ToastKind::Info, format!("{} is not running", i.name)),
                    None => {}
                }
            }
            _ => return false,
        }
        true
    }

    fn detail_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let Some(d) = &mut self.detail else { return false };
        let tab = d.tab;
        if tab == LOGS {
            if d.logs.typing() {
                return d.logs.key(key);
            }
            // n is "next match" once something was searched for.
            if (key.code != KeyCode::Char('n') || d.logs.searching()) && d.logs.key(key) {
                return true;
            }
        }
        match key.code {
            KeyCode::Tab | KeyCode::Right => self.select_tab((tab + 1) % TABS.len(), ctx),
            KeyCode::BackTab | KeyCode::Left => self.select_tab((tab + TABS.len() - 1) % TABS.len(), ctx),
            KeyCode::Char(c @ '1'..='8') => self.select_tab(c as usize - '1' as usize, ctx),
            KeyCode::Char('x') if matches!(tab, ENV | INSPECT) => self.secrets = !self.secrets,
            KeyCode::Char('y') => self.copy(ctx),
            KeyCode::Char('h') if tab == FILES && d.files.preview.is_none() && d.files.path != "/" => self.files_up(ctx),
            KeyCode::Backspace if tab == FILES => self.files_up(ctx),
            KeyCode::Enter if tab == FILES => self.files_enter(ctx),
            KeyCode::Esc if tab == FILES && d.files.preview.is_some() => {
                d.files.preview = None;
                d.text.top();
            }
            KeyCode::Down | KeyCode::Char('j') if tab == FILES && d.files.preview.is_none() => d.files.at = (d.files.at + 1).min(d.files.entries.len().saturating_sub(1)),
            KeyCode::Up | KeyCode::Char('k') if tab == FILES && d.files.preview.is_none() => d.files.at = d.files.at.saturating_sub(1),
            KeyCode::Esc => {
                self.inside = false;
                if !self.wide {
                    self.close(ctx);
                }
            }
            _ if self.action_key(key, ctx) => {}
            _ => return d_text(&mut self.detail, key),
        }
        true
    }

    fn files_up(&mut self, ctx: &mut Ctx) {
        let Some(d) = &mut self.detail else { return };
        if d.files.preview.take().is_some() {
            d.text.top();
            return;
        }
        if d.files.path != "/" {
            let up = d.files.path.rsplit_once('/').map_or("/", |(up, _)| if up.is_empty() { "/" } else { up }).to_owned();
            self.list_files(up, ctx);
        }
    }

    fn files_enter(&mut self, ctx: &mut Ctx) {
        let Some(d) = &mut self.detail else { return };
        if d.files.preview.is_some() {
            return;
        }
        let Some(entry) = d.files.entries.get(d.files.at) else { return };
        let path = format!("{}/{}", d.files.path.trim_end_matches('/'), entry["name"].as_str().unwrap_or(""));
        if entry["dir"] == true {
            self.list_files(path, ctx);
        } else if let Some(name) = self.items.iter().find(|i| i.id == d.id).map(|i| i.raw_name.clone()) {
            ctx.send("preview", json!({"name": name, "path": path}));
        }
    }

    fn copy(&mut self, ctx: &mut Ctx) {
        let Some(d) = &self.detail else { return };
        let text = match d.tab {
            LOGS => d.logs.text(),
            INSPECT => d.info.as_ref().map(|i| inspect_lines(i, self.secrets, &ctx.theme).join("\n")).unwrap_or_default(),
            _ => d.id.clone(),
        };
        ctx.copy(text);
    }

    fn lines(&self, d: &Detail, theme: &Theme) -> Vec<Line<'static>> {
        let Some(item) = self.get(&d.id) else { return Vec::new() };
        let info = d.info.as_ref();
        let waiting = || vec![Line::styled("Loading…", theme.fg(Tone::Muted))];
        match d.tab {
            INSPECT => info.map_or_else(waiting, |i| inspect_lines(i, self.secrets, theme).into_iter().map(Line::raw).collect()),
            ENV => info.map_or_else(waiting, |i| {
                let env = i["Config"]["Env"].as_array().cloned().unwrap_or_default();
                let mut lines = vec![Line::styled(if self.secrets { "x hides secrets" } else { "x shows secrets" }, theme.fg(Tone::Faint))];
                lines.extend(env.iter().map(|e| {
                    let (name, value) = masked(e.as_str().unwrap_or(""), self.secrets, theme);
                    Line::from(vec![Span::styled(name, theme.fg(Tone::Light)), Span::styled("=", theme.fg(Tone::Faint)), Span::raw(value)])
                }));
                lines
            }),
            PORTS => info.map_or_else(waiting, |i| {
                let mut lines = Vec::new();
                for (port, bound) in i["NetworkSettings"]["Ports"].as_object().into_iter().flatten() {
                    let port = clean(port);
                    match bound.as_array().filter(|a| !a.is_empty()) {
                        Some(all) => lines.extend(all.iter().map(|b| {
                            let ip = text_of(&b["HostIp"]);
                            let ip = if ip.is_empty() { "0.0.0.0".to_owned() } else { ip };
                            Line::raw(format!("{ip}:{} {} {port}", text_of(&b["HostPort"]), theme.glyph("→", "->")))
                        })),
                        None => lines.push(Line::styled(format!("{port} (not published)"), theme.fg(Tone::Muted))),
                    }
                }
                for (network, n) in i["NetworkSettings"]["Networks"].as_object().into_iter().flatten() {
                    lines.push(pair(theme, "network", format!("{}  {}", clean(network), text_of(&n["IPAddress"]))));
                }
                if lines.is_empty() {
                    lines.push(Line::styled("No ports", theme.fg(Tone::Muted)));
                }
                lines
            }),
            MOUNTS => info.map_or_else(waiting, |i| {
                let mut lines = Vec::new();
                for m in i["Mounts"].as_array().into_iter().flatten() {
                    let source = if m["Type"] == "volume" { text_of(&m["Name"]) } else { text_of(&m["Source"]) };
                    lines.push(Line::from(vec![
                        Span::styled(text_of(&m["Destination"]), theme.fg(Tone::Light)),
                        Span::styled(format!("  {}{}", text_of(&m["Type"]), if m["RW"] == false { ", read only" } else { "" }), theme.fg(Tone::Faint)),
                    ]));
                    lines.push(Line::raw(format!("  {source}")));
                }
                if lines.is_empty() {
                    lines.push(Line::styled("No mounts", theme.fg(Tone::Muted)));
                }
                lines
            }),
            _ => {
                let (mark, tone) = state_mark(item, theme);
                let mut lines = vec![Line::from(vec![Span::styled(format!("{mark} {}", item.state), theme.bold(tone)), Span::styled(format!("  {}", item.status), theme.fg(Tone::Muted))])];
                if let Some(why) = self.start_errors.get(&item.id) {
                    lines.push(Line::styled(format!("Start failed: {why}"), theme.fg(Tone::Err)));
                }
                lines.push(pair(theme, "Image", item.image.clone()));
                lines.push(pair(theme, "ID", item.id.chars().take(12).collect::<String>()));
                if !item.project.is_empty() {
                    lines.push(pair(theme, "Compose", format!("{} / {}", item.project, item.service)));
                }
                if !item.ports.is_empty() {
                    lines.push(pair(theme, "Ports", item.ports.clone()));
                }
                lines.push(pair(theme, "Command", item.command.clone()));
                if let Some(i) = info {
                    lines.push(pair(theme, "Created", text_of(&i["Created"])));
                    let restart = text_of(&i["HostConfig"]["RestartPolicy"]["Name"]);
                    lines.push(pair(theme, "Restart", if restart.is_empty() { "no".to_owned() } else { restart }));
                    if let Some(health) = i["State"]["Health"]["Status"].as_str() {
                        lines.push(pair(theme, "Health", clean(health)));
                    }
                    if !item.running() && !item.paused() {
                        lines.push(pair(theme, "Exit code", i["State"]["ExitCode"].as_i64().map(|c| c.to_string()).unwrap_or_default()));
                    }
                    let error = text_of(&i["State"]["Error"]);
                    if !error.is_empty() {
                        lines.push(Line::styled(error, theme.fg(Tone::Err)));
                    }
                }
                if let Some(u) = self.usage.get(&item.id).filter(|_| item.running())
                    && let Some(cpu) = u.cpu.back()
                {
                    lines.push(Line::default());
                    lines.push(pair(theme, "CPU", format!("{} {cpu:.1}%", sparkline(&u.cpu, 24, 100.0, theme))));
                    lines.push(pair(theme, "Memory", bytes(u.mem)));
                }
                lines
            }
        }
    }

    fn stats_lines(&self, d: &Detail, cells: u16, theme: &Theme) -> Vec<Line<'static>> {
        let s = &d.series;
        if s.last.is_null() {
            let why = if self.get(&d.id).is_some_and(Item::running) { "Waiting for the first sample…" } else { "The container is not running." };
            return vec![Line::styled(why, theme.fg(Tone::Muted))];
        }
        let n = |k: &str| s.last[k].as_f64().unwrap_or(0.0);
        let wide = (cells as usize).saturating_sub(2).clamp(10, HISTORY);
        let (mem, limit) = (n("mem"), n("limit"));
        let ratio = if limit > 0.0 { mem / limit } else { 0.0 };
        // Bars to the highest seen, so a quiet container still shows its shape.
        let cpu_top = s.cpu.iter().copied().fold(1.0, f64::max);
        let mem_top = s.mem.iter().copied().fold(1.0, f64::max);
        vec![
            pair(theme, "CPU", format!("{:.1}% of {:.0} CPUs", n("cpu"), n("cpus"))),
            Line::styled(sparkline(&s.cpu, wide, cpu_top, theme), theme.fg(Tone::Light)),
            Line::default(),
            pair(theme, "Memory", format!("{} of {}", bytes(mem), bytes(limit))),
            Line::styled(format!("{} {:.0}%", gauge(ratio, wide.saturating_sub(6), theme), ratio * 100.0), theme.fg(if ratio > 0.9 { Tone::Err } else { Tone::Ok })),
            Line::styled(sparkline(&s.mem, wide, mem_top, theme), theme.fg(Tone::Ok)),
            Line::default(),
            pair(theme, "Network", format!("received {}  sent {}", bytes(n("rx")), bytes(n("tx")))),
            pair(theme, "Disk", format!("read {}  written {}", bytes(n("read")), bytes(n("write")))),
            pair(theme, "Processes", format!("{:.0}", n("pids"))),
        ]
    }

    fn render_files(d: &mut Detail, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let f = &d.files;
        let title = match &f.preview {
            Some((name, _)) => name.clone(),
            None => clean(&f.path),
        };
        put(buf, area.x, area.y, area.width, &title, theme.bold(Tone::Light), theme);
        let body = Rect::new(area.x, area.y + 1, area.width, area.height.saturating_sub(1));
        if let Some((_, lines)) = &f.preview {
            let lines: Vec<Line<'_>> = lines.iter().map(|l| Line::raw(l.as_str())).collect();
            d.text.render(body, buf, &lines);
            return;
        }
        let message = if f.loading { "Loading…" } else if !f.error.is_empty() { f.error.as_str() } else if f.entries.is_empty() { "Empty" } else { "" };
        if !message.is_empty() {
            put(buf, body.x, body.y, body.width, message, theme.fg(Tone::Muted), theme);
            return;
        }
        let room = body.height as usize;
        let top = f.at.saturating_sub(room.saturating_sub(1));
        for (row, (i, e)) in f.entries.iter().enumerate().skip(top).take(room).enumerate() {
            let y = body.y + row as u16;
            let dir = e["dir"] == true;
            let style = if i == f.at { theme.selected(focused) } else { Style::new() };
            buf.set_style(Rect::new(body.x, y, body.width, 1), style);
            let name = format!("{}{}", text_of(&e["name"]), if dir { "/" } else { "" });
            let name_style = if dir { style.patch(theme.fg(Tone::Light)) } else { style };
            put(buf, body.x, y, body.width.saturating_sub(10), &name, name_style, theme);
            if !dir {
                let size = bytes(e["size"].as_f64().unwrap_or(0.0));
                let w = widgets::width(&size);
                put(buf, body.right().saturating_sub(w), y, w, &size, style.patch(theme.fg(Tone::Faint)), theme);
            }
        }
    }

    fn render_detail(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let Some(mut d) = self.detail.take() else {
            panel(area, buf, theme, "Container", focused);
            return;
        };
        let name = self.get(&d.id).map(|i| i.name.clone()).unwrap_or_default();
        let inside = panel(area, buf, theme, &name, focused);
        if inside.width > 4 && inside.height > 2 {
            let pad = Rect::new(inside.x + 1, inside.y, inside.width - 2, inside.height);
            self.tab_spots = tabs(Rect::new(pad.x, pad.y, pad.width, 1), buf, theme, &TABS, d.tab, focused);
            let body = Rect::new(pad.x, pad.y + 2, pad.width, pad.height - 2);
            match d.tab {
                LOGS => d.logs.render(body, buf, theme),
                STATS => {
                    let lines = self.stats_lines(&d, body.width, theme);
                    d.text.render(body, buf, &lines);
                }
                FILES => Self::render_files(&mut d, body, buf, theme, focused),
                _ => {
                    let lines = self.lines(&d, theme);
                    d.text.render(body, buf, &lines);
                }
            }
        }
        self.detail = Some(d);
    }
}

fn d_text(detail: &mut Option<Detail>, key: KeyEvent) -> bool {
    detail.as_mut().is_some_and(|d| d.text.key(key))
}

impl Screen for Containers {
    fn id(&self) -> &'static str {
        "containers"
    }
    fn title(&self) -> &'static str {
        "Containers"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        self.poll(ctx);
        self.follow(ctx);
        self.streams(ctx);
    }

    fn leave(&mut self, ctx: &mut Ctx) {
        self.visible = false;
        self.streams(ctx);
        if !self.wide {
            self.close(ctx);
        }
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        self.since_poll += 1;
        if self.since_poll >= POLL {
            self.poll(ctx);
        }
        self.follow(ctx);
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        let theme = ctx.theme;
        let id = event["id"].as_str().unwrap_or("");
        let open = self.detail.as_ref().is_some_and(|d| d.id == id);
        match kind {
            "lists" => {
                let mut items: Vec<Item> = event["containers"].as_array().into_iter().flatten().filter(|c| !hidden(c)).map(|c| item(c, &theme)).collect();
                // Compose projects first, by name; the rest after.
                items.sort_by(|a, b| (a.project.is_empty(), &a.project, &a.name).cmp(&(b.project.is_empty(), &b.project, &b.name)));
                let first = !self.loaded;
                self.loaded = true;
                // A state change makes the open container's details stale.
                let changed = self.detail.as_ref().and_then(|d| {
                    let (old, new) = (self.get(&d.id)?, items.iter().find(|i| i.id == d.id)?);
                    (old.state != new.state).then(|| (d.id.clone(), new.running()))
                });
                self.usage.retain(|id, _| items.iter().any(|i| &i.id == id));
                self.items = items;
                self.redraw_rows(&theme);
                if let Some((id, running)) = changed {
                    ctx.send("inspect", json!({"id": id}));
                    // Started again: follow the new run.
                    if running && let Some(d) = &mut self.detail {
                        d.stream = Stream::None;
                        self.streams(ctx);
                    }
                }
                self.follow(ctx);
                if first && self.visible {
                    self.poll(ctx);
                }
            }
            "tui-stats" => {
                let s = &event["stats"];
                let n = |v: &Value| v.as_f64().unwrap_or(0.0);
                let now = (n(&s["cpu_stats"]["cpu_usage"]["total_usage"]), n(&s["cpu_stats"]["system_cpu_usage"]));
                let usage = self.usage.entry(id.to_owned()).or_default();
                if let Some((total, system)) = usage.before.replace(now)
                    && now.1 > system
                {
                    // Of all the CPUs, as the stats tab and the window say it.
                    push(&mut usage.cpu, ((now.0 - total).max(0.0) / (now.1 - system) * 100.0).min(100.0));
                }
                usage.mem = (n(&s["memory_stats"]["usage"]) - n(&s["memory_stats"]["stats"]["inactive_file"])).max(0.0);
                self.redraw_rows(&theme);
            }
            "inspect" if open => {
                if let Some(d) = &mut self.detail {
                    d.info = Some(event["info"].clone());
                }
            }
            "logs" if open => {
                if let Some(d) = &mut self.detail {
                    for part in event["parts"].as_array().into_iter().flatten() {
                        d.logs.push(part["e"] == true, part["t"].as_str().unwrap_or(""), &theme);
                    }
                }
            }
            "logs-end" if open => {
                if let Some(d) = &mut self.detail {
                    d.logs.note("-- the log stream ended --", &theme);
                }
            }
            "stats" if open => {
                if let Some(d) = &mut self.detail
                    && event["first"] != true
                {
                    push(&mut d.series.cpu, event["cpu"].as_f64().unwrap_or(0.0));
                    push(&mut d.series.mem, event["mem"].as_f64().unwrap_or(0.0));
                    d.series.last = event.clone();
                }
            }
            "startfailed" => {
                self.start_errors.insert(id.to_owned(), clean(event["error"].as_str().unwrap_or("")));
            }
            "files" => {
                if let Some(d) = &mut self.detail
                    && self.items.iter().any(|i| i.id == d.id && Some(i.raw_name.as_str()) == event["name"].as_str())
                    && event["path"].as_str() == Some(d.files.path.as_str())
                {
                    d.files.loading = false;
                    d.files.error = text_of(&event["error"]);
                    d.files.entries = event["entries"].as_array().cloned().unwrap_or_default();
                    d.files.at = 0;
                }
            }
            "preview" => {
                if let Some(d) = &mut self.detail
                    && self.items.iter().any(|i| i.id == d.id && Some(i.raw_name.as_str()) == event["name"].as_str())
                    && d.tab == FILES
                {
                    let lines = match (event["text"].as_str(), event["error"].as_str()) {
                        (Some(text), _) => clean_lines(text),
                        (None, Some(error)) => vec![clean(error)],
                        _ => vec!["Binary or too large to show.".to_owned()],
                    };
                    d.files.preview = Some((text_of(&event["path"]), lines));
                    d.text.top();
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
            // Enter opens the menu (`menu`), whose first line is this.
            KeyCode::Right | KeyCode::Char('l') => {
                if let Some(id) = current {
                    let tab = if key.code == KeyCode::Char('l') { LOGS } else { self.detail.as_ref().map_or(0, |d| d.tab) };
                    self.inside = true;
                    self.open(id, tab, ctx);
                }
            }
            KeyCode::Char(c @ '1'..='8') if self.wide => self.select_tab(c as usize - '1' as usize, ctx),
            KeyCode::Char('y') => {
                let ids = self.table.targets();
                if !ids.is_empty() {
                    ctx.copy(ids.join(" "));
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

    fn on_paste(&mut self, _text: &str, _ctx: &mut Ctx) {}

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
            if hit && m.kind == MouseEventKind::Down(MouseButton::Right) {
                self.table.mark_follows_cursor();
            }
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
            if d.tab == LOGS { d.logs.mouse(m) } else { d.text.mouse(m) }
        }
    }

    fn on_filter(&mut self, filter: &str) {
        self.inside = false;
        self.table.set_filter(filter);
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        for id in std::mem::take(&mut self.pending) {
            match tag {
                "remove" => ctx.send("container", json!({"action": "remove", "id": id})),
                // The backend has no kill: asked of the engine itself.
                "kill" => ctx.api("POST", format!("/containers/{id}/kill"), None, "kill"),
                _ => {}
            }
        }
        self.table.clear_marks();
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        let name = values.first().map(|v| v.trim()).unwrap_or_default();
        if tag == "rename"
            && !name.is_empty()
            && let Some(id) = std::mem::take(&mut self.pending).first()
            && self.get(id).is_some_and(|i| i.raw_name != name)
        {
            ctx.send("container", json!({"action": "rename", "id": id, "name": name}));
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let beside = area.width >= WIDE;
        // Whether the detail is on screen with the list.
        self.wide = beside || (area.height >= TALL && area.width >= 60);
        self.tab_spots.clear();
        self.list_area = Rect::default();
        if !self.wide && self.inside {
            self.render_detail(area, buf, theme, focused);
            return;
        }
        // Beside it, the detail has room for its tabs and the list keeps the rest.
        let list = if beside {
            Rect::new(area.x, area.y, area.width - (area.width * 2 / 5).max(54), area.height)
        } else if self.wide {
            Rect::new(area.x, area.y, area.width, area.height * 2 / 5)
        } else {
            area
        };
        self.list_area = list;
        let running = self.items.iter().filter(|i| i.running()).count();
        let mut title = format!("Containers {running}/{} running", self.items.len());
        if self.table.marked() > 0 {
            title += &format!(", {} marked", self.table.marked());
        }
        let inside = panel(list, buf, theme, &title, focused && !(self.wide && self.inside));
        let empty = if self.loaded { "No containers. Run one with: piri run -d nginx" } else { "Waiting for the engine…" };
        self.table.render(inside, buf, theme, focused && !self.inside, empty);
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
                Action::new("Tab 1-8", KeyCode::Tab, "next tab").hint(),
                Action::new("e", C('e'), "shell").hint(),
                Action::new("y", C('y'), "copy (logs, inspect or ID)"),
                Action::new("x", C('x'), "show or hide secrets"),
                Action::new("f", C('f'), "logs: follow"),
                Action::new("w", C('w'), "logs: wrap"),
                Action::new("/", C('/'), "logs: search"),
                Action::new("n N", C('n'), "logs: next, previous match"),
            ]
        } else {
            vec![
                Action::new("Enter", KeyCode::Enter, "menu").hint(),
                Action::new("→", KeyCode::Right, "details"),
                Action::new("l", C('l'), "logs").hint(),
                Action::new("e", C('e'), "shell").hint(),
                Action::new("space", C(' '), "mark"),
                Action::new("a", C('a'), "mark all"),
                Action::new("o O", C('o'), "sort, reverse"),
                Action::new("y", C('y'), "copy ID"),
            ]
        };
        all.extend([
            Action::new("s", C('s'), "start").hint(),
            Action::new("S", C('S'), "stop").hint(),
            Action::new("r", C('r'), "restart").hint(),
            Action::new("p", C('p'), "pause / unpause"),
            Action::new("K", C('K'), "kill"),
            Action::new("n", C('n'), "rename"),
            Action::new("d", C('d'), "remove").hint(),
        ]);
        all
    }

    fn menu(&self, click: Option<(u16, u16)>) -> Option<Menu> {
        use KeyCode::Char as C;
        if self.inside {
            return None;
        }
        let at = self.table.menu_spot(self.list_area, click)?;
        let about = self.table.targets();
        let chosen: Vec<&Item> = about.iter().filter_map(|id| self.get(id)).collect();
        // Details, logs, a shell and a new name are of the row under the cursor.
        let one = match &chosen[..] {
            [] => return None,
            [i] if self.table.current_id() == Some(i.id.as_str()) => Some(*i),
            _ => None,
        };
        let mut items = Vec::new();
        if let Some(i) = one {
            items.extend([Action::new("→", KeyCode::Right, "Details"), Action::new("l", C('l'), "Logs")]);
            if i.running() {
                items.push(Action::new("e", C('e'), "Shell"));
            }
        } else {
            // First, so that Enter pressed twice stops nothing.
            items.push(Action::new("y", C('y'), "Copy IDs"));
        }
        if chosen.iter().any(|i| !i.running() && !i.paused()) {
            items.push(Action::new("s", C('s'), "Start"));
        }
        let live = chosen.iter().any(|i| i.running() || i.paused());
        if live {
            items.push(Action::new("S", C('S'), "Stop"));
        }
        items.push(Action::new("r", C('r'), "Restart"));
        if live {
            items.push(Action::new("p", C('p'), if chosen.iter().any(|i| i.paused()) { "Unpause" } else { "Pause" }));
        }
        if one.is_some() {
            items.extend([Action::new("n", C('n'), "Rename"), Action::new("y", C('y'), "Copy ID")]);
        }
        if live {
            items.push(Action::new("K", C('K'), "Kill").danger());
        }
        items.push(Action::new("d", C('d'), "Remove").danger());
        let title = match &chosen[..] {
            [i] => i.name.clone(),
            all => format!("{} containers", all.len()),
        };
        Some(Menu { title, about, at, items })
    }

    fn count(&self) -> Option<usize> {
        self.loaded.then_some(self.items.len())
    }
}

#[cfg(test)]
#[path = "containers_tests.rs"]
mod tests;
