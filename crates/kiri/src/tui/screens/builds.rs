//! Builds: the history with status, duration and cache use; one build's steps,
//! log and layers; a form that starts a build; removing a record and clearing
//! the build cache.

use std::time::{SystemTime, UNIX_EPOCH};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use serde_json::{Value, json};

use super::compose::draw_notes;
use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::tui::text::{bytes, clean, clean_lines};
use crate::tui::widgets::{Cell, Column, LogView, Row, Table, TextView, panel, put, tabs};
use crate::ui::bridge::secret_name;

const TABS: [&str; 3] = ["Steps", "Log", "Layers"];
const STEPS: usize = 0;
const LOG: usize = 1;
const LAYERS: usize = 2;

/// Seconds between readings of the history: while a build runs, else.
const BUSY_EVERY: u8 = 2;
const IDLE_EVERY: u8 = 15;
/// Seconds an unanswered request holds the next one back.
const PATIENCE: u8 = 30;
const CACHE_TAG: &str = "builds-cache";
const NO_CLI: &str = "No docker CLI here (piri-lite): only builds by Piri's own builder are listed. BuildKit's history needs docker with its buildx plugin.";

#[derive(Debug, Clone, Default)]
struct Build {
    source: String,
    builder: String,
    id: String,
    name: String,
    status: String,
    started: String,
    completed: String,
    steps: u64,
    done: u64,
    cached: u64,
}

impl Build {
    fn key(&self) -> String {
        format!("{}/{}/{}", self.source, self.builder, self.id)
    }

    fn running(&self) -> bool {
        self.status.eq_ignore_ascii_case("running")
    }
}

struct Open {
    key: String,
    source: String,
    builder: String,
    id: String,
    tab: usize,
    detail: Option<Value>,
    steps: Table,
    /// The step whose log alone is shown.
    step: Option<usize>,
    log: LogView,
    log_text: String,
    layers: Option<Value>,
    layers_asked: bool,
    text: TextView,
}

impl std::fmt::Debug for Open {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Open").field("key", &self.key).field("tab", &self.tab).finish_non_exhaustive()
    }
}

/// What a yes is about.
#[derive(Debug)]
enum Pending {
    Remove { builder: String, source: String, id: String },
    Prune,
}

#[derive(Debug)]
pub struct Builds {
    table: Table,
    builds: Vec<Build>,
    loaded: bool,
    error: String,
    stopped: Option<String>,
    visible: bool,
    open: Option<Open>,
    inside: bool,
    wide: bool,
    since: u8,
    /// Ticks the history has gone unanswered; 0 when it is not asked.
    asking: u8,
    /// Bytes and records of the build cache.
    cache: Option<(u64, usize)>,
    pruning: bool,
    internal: bool,
    secrets: bool,
    pending: Option<(String, Pending)>,
    asked: u64,
    /// The last build form, to change and send again.
    form: [String; 6],
    /// Whether there is a docker CLI; asked when shown.
    has_cli: fn() -> bool,
    cli: bool,
    tab_spots: Vec<(Rect, usize)>,
    list_area: Rect,
}

impl Default for Builds {
    fn default() -> Builds {
        Builds {
            table: Table::new(vec![
                Column::new("", 1),
                Column::new("NAME", 14).grow(3),
                Column::new("STATUS", 8),
                Column::new("STARTED", 11).optional(3),
                Column::new("TIME", 7).right().optional(1),
                Column::new("STEPS", 7).right().optional(4),
                Column::new("CACHE", 5).right().optional(2),
                Column::new("BUILDER", 7).grow(1).optional(5),
            ]),
            builds: Vec::new(),
            loaded: false,
            error: String::new(),
            stopped: None,
            visible: false,
            open: None,
            inside: false,
            wide: false,
            since: 0,
            asking: 0,
            cache: None,
            pruning: false,
            internal: false,
            secrets: false,
            pending: None,
            asked: 0,
            form: [".".to_owned(), String::new(), String::new(), String::new(), String::new(), "n".to_owned()],
            has_cli: || crate::client::docker_cli().is_some(),
            cli: true,
            tab_spots: Vec::new(),
            list_area: Rect::default(),
        }
    }
}

fn text_of(v: &Value) -> String {
    v.as_str().unwrap_or("").to_owned()
}

/// An RFC 3339 time as seconds since the epoch, with its fraction.
fn seconds(t: &str) -> Option<f64> {
    let whole = crate::daemon::time::parse_unix(t);
    if whole <= 0 {
        return None;
    }
    let fraction = t.split_once('.').map(|(_, rest)| rest.chars().take_while(char::is_ascii_digit).take(9).collect::<String>()).filter(|d| !d.is_empty());
    Some(whole as f64 + fraction.and_then(|d| format!("0.{d}").parse::<f64>().ok()).unwrap_or(0.0))
}

/// How long from `started` to `completed`, or to now while it runs.
fn span(started: &str, completed: &str, running: bool) -> Option<f64> {
    let from = seconds(started)?;
    let to = match seconds(completed) {
        Some(t) => t,
        None if running => SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs_f64(),
        None => return None,
    };
    Some((to - from).max(0.0))
}

fn duration(seconds: Option<f64>) -> String {
    let Some(s) = seconds else { return String::new() };
    if s < 60.0 {
        format!("{s:.1}s")
    } else if s < 3600.0 {
        format!("{}m {:02}s", s as u64 / 60, s as u64 % 60)
    } else {
        format!("{}h {:02}m", s as u64 / 3600, s as u64 % 3600 / 60)
    }
}

/// "2026-12-26T08:00:00Z" as "12-26 08:00".
fn when(t: &str) -> String {
    t.get(5..16).map(|s| clean(&s.replace('T', " "))).unwrap_or_default()
}

/// The mark, the word and the colour of a status.
fn kind(status: &str, theme: &Theme) -> (&'static str, &'static str, Tone) {
    let s = status.to_ascii_lowercase();
    if s.starts_with("complet") {
        (theme.glyph("✓", "+"), "done", Tone::Ok)
    } else if s.starts_with("error") || s.starts_with("failed") {
        (theme.glyph("✗", "x"), "failed", Tone::Err)
    } else if s.starts_with("running") {
        (theme.glyph("◌", "~"), "running", Tone::Warn)
    } else {
        (theme.glyph("○", "-"), "canceled", Tone::Muted)
    }
}

/// A step of the Dockerfile reads "[stage 3/9] …"; the rest is the builder's
/// own work.
fn own_work(name: &str) -> bool {
    let Some(inside) = name.strip_prefix('[').and_then(|r| r.split_once(']')).map(|p| p.0) else { return true };
    let count = inside.rsplit(' ').next().unwrap_or(inside);
    !count.split_once('/').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && a.chars().chain(b.chars()).all(|c| c.is_ascii_digit()))
}

/// Words as a shell splits them, quotes holding one together. None when a quote
/// is left open.
fn words(text: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in text.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => out.extend(word.take()),
            None => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    quote.is_none().then_some(out)
}

/// `NAME=value` words whose name says secret, covered: build args show in step
/// names, errors and the layer history.
fn cover(text: &str, show: bool, theme: &Theme) -> String {
    if show {
        return text.to_owned();
    }
    let mut out = Vec::new();
    // The rest of a quoted value that had spaces in it.
    let mut open = None;
    for word in text.split(' ') {
        if let Some(q) = open {
            if word.ends_with(q) {
                open = None;
            }
            continue;
        }
        match word.split_once('=') {
            Some((name, value)) if !value.is_empty() && !value.starts_with('$') && secret_name(name.trim_start_matches('-').trim_matches(['"', '\''])) => {
                out.push(format!("{name}={}", theme.glyph("••••••••", "********")));
                open = value.chars().next().filter(|&q| (q == '"' || q == '\'') && (value.len() == 1 || !value.ends_with(q)));
            }
            _ => out.push(word.to_owned()),
        }
    }
    out.join(" ")
}

fn home_path(path: &str) -> String {
    match (path.strip_prefix('~'), std::env::var("HOME")) {
        (Some(rest), Ok(home)) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}"),
        _ => path.to_owned(),
    }
}

/// `piri build …` from the form: folder, Dockerfile, tags, build args, target,
/// no-cache. The reason when a field cannot be used.
fn build_argv(values: &[String]) -> Result<Vec<String>, &'static str> {
    let field = |i: usize| values.get(i).map(|v| v.trim()).unwrap_or_default();
    let (folder, dockerfile, tags, args, target, no_cache) = (field(0), field(1), field(2), field(3), field(4), field(5));
    if folder.is_empty() {
        return Err("Give the folder to build");
    }
    let remote = folder.contains("://") || folder.starts_with("git@");
    let mut folder = home_path(folder);
    if folder.starts_with('-') {
        folder = format!("./{folder}");
    }
    let exe = std::env::current_exe().map_or_else(|_| "piri".to_owned(), |p| p.to_string_lossy().into_owned());
    let mut argv = vec![exe, "build".to_owned()];
    if !dockerfile.is_empty() {
        let file = home_path(dockerfile);
        // Docker reads -f from where it runs: a name is meant inside the folder.
        let file = if remote || std::path::Path::new(&file).is_absolute() { file } else { std::path::Path::new(&folder).join(file).to_string_lossy().into_owned() };
        argv.extend(["-f".to_owned(), file]);
    }
    for tag in tags.split([' ', ',']).filter(|t| !t.is_empty()) {
        argv.extend(["-t".to_owned(), tag.to_owned()]);
    }
    for arg in words(args).ok_or("A quote in the build args is not closed")? {
        argv.extend(["--build-arg".to_owned(), arg]);
    }
    if !target.is_empty() {
        argv.extend(["--target".to_owned(), target.to_owned()]);
    }
    if matches!(no_cache.to_ascii_lowercase().as_str(), "y" | "yes" | "true") {
        argv.push("--no-cache".to_owned());
    }
    argv.push(folder);
    Ok(argv)
}

/// The cache's size as the window counts it: the builder's records, and what
/// BuildKit's volume holds when that is more.
fn cache_of(df: &Value) -> (u64, usize) {
    let (mut own, mut buildkit, mut records) = (0, 0, 0);
    for b in df["BuildCache"].as_array().into_iter().flatten() {
        let size = b["Size"].as_u64().unwrap_or(0);
        let id = b["ID"].as_str().unwrap_or("");
        let hex = id.strip_prefix("sha256:").unwrap_or(id).split('.').next().unwrap_or("");
        records += 1;
        if b["Description"].as_str().is_some_and(|d| d.starts_with("kiri ")) || (hex.len() == 64 && hex.bytes().all(|c| c.is_ascii_hexdigit())) {
            own += size;
        } else {
            buildkit += size;
        }
    }
    let volumes: u64 = df["Volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["Name"].as_str().is_some_and(|n| n.starts_with("buildx_buildkit_") && n.ends_with("_state")))
        .filter_map(|v| v["UsageData"]["Size"].as_u64())
        .sum();
    (own + buildkit.max(volumes), records)
}

fn detail_steps(detail: &Value) -> &[Value] {
    detail["steps"].as_array().map_or(&[], Vec::as_slice)
}

impl Builds {
    fn get(&self, key: &str) -> Option<&Build> {
        self.builds.iter().find(|b| b.key() == key)
    }

    fn running(&self) -> bool {
        self.builds.iter().any(Build::running)
    }

    fn redraw(&mut self, theme: &Theme) {
        let rows = self
            .builds
            .iter()
            .map(|b| {
                let (mark, word, tone) = kind(&b.status, theme);
                let took = span(&b.started, &b.completed, b.running());
                let cache = (b.steps > 0).then(|| b.cached * 100 / b.steps);
                let name = if b.name.is_empty() { &b.id } else { &b.name };
                Row {
                    id: b.key(),
                    group: String::new(),
                    search: format!("{} {word}", clean(&b.id)),
                    cells: vec![
                        Cell::new(mark).tone(tone),
                        Cell::clean(name),
                        Cell::new(word).tone(tone),
                        Cell::new(when(&b.started)).tone(Tone::Muted).number(seconds(&b.started).unwrap_or(0.0)),
                        Cell::new(duration(took)).number(took.unwrap_or(-1.0)),
                        Cell::new(format!("{}/{}", b.done, b.steps)).number(b.steps as f64),
                        Cell::new(cache.map_or_else(String::new, |c| format!("{c}%"))).number(cache.map_or(-1.0, |c| c as f64)),
                        Cell::clean(&b.builder).tone(Tone::Faint),
                    ],
                }
            })
            .collect();
        self.table.set_rows(rows);
    }

    fn ask_list(&mut self, ctx: &mut Ctx) {
        self.asking = 1;
        self.since = 0;
        ctx.send("builds", Value::Null);
    }

    fn ask_cache(ctx: &mut Ctx) {
        ctx.api("GET", "/kiri/disk-usage", None, CACHE_TAG);
    }

    fn ask_detail(o: &Open, ctx: &mut Ctx) {
        ctx.send("build", json!({"name": o.builder, "source": o.source, "id": o.id}));
    }

    fn open_build(&mut self, key: &str, ctx: &mut Ctx) {
        if self.open.as_ref().is_some_and(|o| o.key == key) {
            return;
        }
        let Some(b) = self.get(key) else { return };
        let open = Open {
            key: key.to_owned(),
            source: b.source.clone(),
            builder: b.builder.clone(),
            id: b.id.clone(),
            tab: STEPS,
            detail: None,
            steps: Table::new(vec![Column::new("", 1), Column::new("STEP", 16).grow(1), Column::new("TIME", 7).right()]),
            step: None,
            log: LogView::new(),
            log_text: String::new(),
            layers: None,
            layers_asked: false,
            text: TextView::wrapped(),
        };
        Self::ask_detail(&open, ctx);
        self.open = Some(open);
    }

    fn select_tab(&mut self, tab: usize, ctx: &mut Ctx) {
        let (theme, show) = (ctx.theme, self.secrets);
        let Some(o) = &mut self.open else { return };
        if o.tab != tab {
            o.tab = tab;
            o.text.top();
        }
        if tab == LOG {
            Self::fill_log(o, show, &theme, false);
        }
        let running = o.detail.as_ref().is_some_and(|d| d["status"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("running")));
        if tab == LAYERS && !o.layers_asked && !running {
            o.layers_asked = true;
            ctx.send("buildlayers", json!({"name": o.builder, "source": o.source, "id": o.id}));
        }
    }

    fn redraw_steps(o: &mut Open, internal: bool, show: bool, theme: &Theme) {
        let Some(detail) = &o.detail else { return };
        let all = detail_steps(detail);
        // Without a Dockerfile step to show, everything is.
        let show_all = internal || all.iter().all(|s| own_work(s["name"].as_str().unwrap_or("")));
        let rows = all
            .iter()
            .enumerate()
            .filter(|(_, s)| show_all || !own_work(s["name"].as_str().unwrap_or("")) || !s["error"].is_null())
            .map(|(i, s)| {
                let (started, completed) = (s["started"].as_str().unwrap_or(""), s["completed"].as_str().unwrap_or(""));
                let (mark, tone, time) = if !s["error"].is_null() {
                    (theme.glyph("✗", "x"), Tone::Err, "failed".to_owned())
                } else if s["cached"] == true {
                    (theme.glyph("↯", "c"), Tone::Light, "cached".to_owned())
                } else if started.is_empty() {
                    (theme.glyph("−", "-"), Tone::Faint, "skipped".to_owned())
                } else if completed.is_empty() {
                    (theme.glyph("◌", "~"), Tone::Warn, duration(span(started, completed, true)))
                } else {
                    (theme.glyph("✓", "+"), Tone::Ok, duration(span(started, completed, false)))
                };
                Row {
                    id: i.to_string(),
                    group: String::new(),
                    search: String::new(),
                    cells: vec![Cell::new(mark).tone(tone), Cell::new(cover(&clean(s["name"].as_str().unwrap_or("")), show, theme)), Cell::new(time).tone(if tone == Tone::Err { Tone::Err } else { Tone::Muted })],
                }
            })
            .collect();
        o.steps.set_rows(rows);
    }

    /// The log's text: each step's output under its name, then why it failed.
    fn log_of(detail: &Value, only: Option<usize>, show: bool, theme: &Theme) -> String {
        let mut out = String::new();
        for (i, s) in detail_steps(detail).iter().enumerate() {
            if only.is_some_and(|n| n != i) {
                continue;
            }
            let note = if s["cached"] == true { " (cached)" } else { "" };
            out.push_str(&format!("\x1b[0m\x1b[1;36m{}\x1b[0m{note}\n", cover(&clean(s["name"].as_str().unwrap_or("")), show, theme)));
            let log = s["log"].as_str().unwrap_or("");
            if !log.is_empty() {
                out.push_str(log.trim_end_matches('\n'));
                out.push('\n');
            }
            if let Some(e) = s["error"].as_str() {
                out.push_str(&format!("\x1b[0m\x1b[31m{}\x1b[0m\n", cover(&clean(e), show, theme)));
            }
        }
        if only.is_none()
            && let Some(message) = detail["error"]["message"].as_str()
        {
            out.push_str(&format!("\x1b[0m\x1b[31m{}\x1b[0m\n", cover(&clean_lines(message).join("\n"), show, theme)));
            if let Some(source) = detail["error"]["source"].as_str().filter(|s| !s.is_empty()) {
                out.push_str(&cover(&clean_lines(source.trim_end()).join("\n"), show, theme));
                out.push('\n');
            }
        }
        out
    }

    /// Fills the log, unless the person has scrolled or is searching it.
    fn fill_log(o: &mut Open, show: bool, theme: &Theme, force: bool) {
        let Some(detail) = &o.detail else { return };
        let text = Self::log_of(detail, o.step, show, theme);
        if !force && (text == o.log_text || (!o.log_text.is_empty() && (!o.log.follow || o.log.typing() || o.log.searching()))) {
            return;
        }
        o.log.clear();
        o.log.push(false, &text, theme);
        o.log_text = text;
    }

    fn form(&mut self, ctx: &mut Ctx) {
        let labels = ["Folder to build", "Dockerfile (in the folder; empty: Dockerfile)", "Tags (name:tag)", "Build args (NAME=value NAME2=\"two words\")", "Target stage", "No cache (y/n)"];
        let fields = labels.iter().zip(&self.form).map(|(l, v)| Field::new(*l, v.clone())).collect();
        ctx.prompt("builds-new", "Build an image", fields);
    }

    fn confirm(&mut self, what: Pending, title: &str, body: Vec<String>, ctx: &mut Ctx) {
        self.asked += 1;
        let tag = format!("builds-{}", self.asked);
        ctx.confirm(tag.clone(), title, body);
        self.pending = Some((tag, what));
    }

    fn target(&self) -> Option<Build> {
        let key = match &self.open {
            Some(o) if self.inside => o.key.as_str(),
            _ => self.table.current_id()?,
        };
        self.get(key).cloned()
    }

    fn remove(&mut self, ctx: &mut Ctx) {
        let Some(b) = self.target() else { return };
        if b.running() {
            return ctx.toast(ToastKind::Info, "It is still running");
        }
        let name = clean(if b.name.is_empty() { &b.id } else { &b.name });
        let body = vec![name, "Its record, steps and log are deleted from the history. Images it made stay.".to_owned()];
        self.confirm(Pending::Remove { builder: b.builder, source: b.source, id: b.id }, "Remove this build?", body, ctx);
    }

    fn prune(&mut self, ctx: &mut Ctx) {
        if self.pruning {
            return ctx.toast(ToastKind::Info, "Already clearing the build cache");
        }
        let size = self.cache.map_or_else(|| "All of the build cache is deleted.".to_owned(), |(size, records)| format!("Deletes all build cache: {} in {records} records.", bytes(size as f64)));
        let body = vec![size, "The next builds download and run everything again.".to_owned(), "Images, containers, volumes and the history stay.".to_owned()];
        self.confirm(Pending::Prune, "Clear the build cache?", body, ctx);
    }

    /// The actions that are the same from the list and the detail.
    fn action_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        match key.code {
            KeyCode::Char('b') => self.form(ctx),
            KeyCode::Char('d') => self.remove(ctx),
            KeyCode::Char('P') => self.prune(ctx),
            KeyCode::Char('R') => {
                self.ask_list(ctx);
                Self::ask_cache(ctx);
                if let Some(o) = &mut self.open {
                    o.layers = None;
                    o.layers_asked = false;
                    Self::ask_detail(o, ctx);
                    let tab = o.tab;
                    self.select_tab(tab, ctx);
                }
            }
            _ => return false,
        }
        true
    }

    fn detail_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let theme = ctx.theme;
        let (internal, show) = (self.internal, self.secrets);
        let Some(o) = &mut self.open else {
            self.inside = false;
            return false;
        };
        let tab = o.tab;
        match tab {
            LOG => {
                if o.log.typing() {
                    return o.log.key(key);
                }
                match key.code {
                    KeyCode::Char('y') => {
                        ctx.copy(o.log.text());
                        return true;
                    }
                    // Back to every step's output.
                    KeyCode::Char('A') => {
                        o.step = None;
                        Self::fill_log(o, show, &theme, true);
                        return true;
                    }
                    _ if o.log.key(key) => return true,
                    _ => {}
                }
            }
            STEPS => {
                if key.code == KeyCode::Enter {
                    o.step = o.steps.current_id().and_then(|i| i.parse().ok());
                    Self::fill_log(o, show, &theme, true);
                    self.select_tab(LOG, ctx);
                    return true;
                }
                if key.code == KeyCode::Char('i') {
                    self.internal = !internal;
                    Self::redraw_steps(o, self.internal, show, &theme);
                    return true;
                }
                if !matches!(key.code, KeyCode::Char(' ' | 'a')) && o.steps.key(key) {
                    return true;
                }
            }
            _ => {
                if o.text.key(key) {
                    return true;
                }
            }
        }
        let id = o.id.clone();
        match key.code {
            KeyCode::Esc => self.inside = false,
            KeyCode::Tab => self.select_tab((tab + 1) % TABS.len(), ctx),
            KeyCode::BackTab => self.select_tab((tab + TABS.len() - 1) % TABS.len(), ctx),
            KeyCode::Char(c @ '1'..='3') => self.select_tab(c as usize - '1' as usize, ctx),
            KeyCode::Char('y') => ctx.copy(id),
            KeyCode::Char('x') => {
                self.secrets = !show;
                Self::redraw_steps(o, internal, !show, &theme);
                Self::fill_log(o, !show, &theme, true);
            }
            _ => return false,
        }
        true
    }

    fn matches(o: &Open, event: &Value) -> bool {
        event["id"].as_str() == Some(o.id.as_str()) && event["source"].as_str().is_none_or(|s| s.is_empty() || s == o.source)
    }

    fn meta_lines(&self, o: &Open, theme: &Theme) -> Vec<Line<'static>> {
        let muted = |t: String| Line::styled(t, theme.fg(Tone::Muted));
        let Some(d) = &o.detail else { return vec![muted("Loading the steps…".to_owned())] };
        let listed = self.get(&o.key);
        let status = d["status"].as_str().or_else(|| listed.map(|b| b.status.as_str())).unwrap_or("");
        let message = d["error"]["message"].as_str().unwrap_or("");
        let canceled = message.to_ascii_lowercase().contains("cancel");
        let (mark, word, tone) = kind(if canceled { "canceled" } else { status }, theme);
        let (started, completed) = (d["started"].as_str().unwrap_or(""), d["completed"].as_str().unwrap_or(""));
        let mut head = vec![Span::styled(format!("{mark} {word}"), theme.bold(tone))];
        let count = |k: &str| d[k].as_u64();
        let mut facts = vec![duration(span(started, completed, word == "running")), if started.is_empty() { String::new() } else { format!("{} UTC", when(started)) }];
        if let (Some(done), Some(total)) = (count("done"), count("total")) {
            facts.push(format!("steps {done}/{total}, {} cached", count("cached").unwrap_or(0)));
        }
        head.extend(facts.iter().filter(|f| !f.is_empty()).map(|f| Span::styled(format!("  {f}"), theme.fg(Tone::Muted))));
        let mut lines = vec![Line::from(head)];
        if !message.is_empty() {
            if !self.cli && message.contains("no docker CLI") {
                lines.push(Line::styled(NO_CLI, theme.fg(Tone::Warn)));
            } else {
                let step = d["error"]["step"].as_str().filter(|s| !s.is_empty()).map(|s| format!("{}: ", clean(s))).unwrap_or_default();
                lines.push(Line::styled(cover(&format!("{step}{}", clean_lines(message).join(" ")), self.secrets, theme), theme.fg(tone)));
                for l in clean_lines(d["error"]["source"].as_str().unwrap_or("").trim_end()) {
                    if !l.is_empty() {
                        lines.push(muted(cover(&l, self.secrets, theme)));
                    }
                }
            }
        }
        for w in d["warnings"].as_array().into_iter().flatten() {
            let line = w["line"].as_u64().map_or_else(String::new, |l| format!(" (line {l})"));
            let detail = w["detail"].as_str().filter(|s| !s.is_empty()).map(|s| format!(": {s}")).unwrap_or_default();
            let url = w["url"].as_str().filter(|s| !s.is_empty()).map(|s| format!("  {s}")).unwrap_or_default();
            lines.push(Line::styled(clean(&format!("warning: {}{line}{detail}{url}", w["text"].as_str().unwrap_or(""))), theme.fg(Tone::Warn)));
        }
        if let Some(waiting) = d["waiting"].as_str().filter(|w| !w.is_empty()) {
            lines.push(Line::styled(clean(waiting), theme.fg(Tone::Warn)));
        }
        let context = d["context"].as_str().unwrap_or("");
        if !context.is_empty() {
            let file = d["dockerfile"].as_str().filter(|f| !f.is_empty()).map(|f| format!("  {f}")).unwrap_or_default();
            lines.push(muted(clean(&format!("{context}{file}"))));
        }
        lines.push(Line::styled(format!("# {}", clean(&o.id)), theme.fg(Tone::Faint)));
        lines
    }

    fn layer_lines(&self, o: &Open, theme: &Theme) -> Vec<Line<'static>> {
        let muted = |t: &str| Line::styled(t.to_owned(), theme.fg(Tone::Muted));
        let Some(l) = &o.layers else {
            return vec![muted(if o.layers_asked { "Reading the image…" } else { "The image is read when the build has ended." })];
        };
        if let Some(error) = l["error"].as_str() {
            let error = if !self.cli && error.contains("no docker CLI") { NO_CLI.to_owned() } else { clean_lines(error).join(" ") };
            return vec![Line::styled(error, theme.fg(Tone::Err))];
        }
        if let Some(why) = l["unavailable"].as_str() {
            return vec![muted(&clean(why))];
        }
        let images = l["images"].as_array().map_or(&[][..], Vec::as_slice);
        if images.is_empty() {
            return vec![muted("This build made no image: it failed before exporting, or only filled the cache.")];
        }
        let mut lines = Vec::new();
        for image in images {
            let size = bytes(image["size"].as_f64().unwrap_or(0.0));
            lines.push(Line::styled(clean(&format!("{}  {size} compressed", image["platform"].as_str().unwrap_or(""))), theme.bold(Tone::Light)));
            // As the Dockerfile reads: the base image first.
            for layer in image["layers"].as_array().into_iter().flatten() {
                let size = if layer["empty"] == true { String::new() } else { bytes(layer["size"].as_f64().unwrap_or(0.0)) };
                let base = layer["base"] == true;
                lines.push(Line::from(vec![
                    Span::styled(format!("{size:>9} {} ", if base { "base" } else { "    " }), theme.fg(if base { Tone::Faint } else { Tone::Ok })),
                    Span::styled(cover(&clean(layer["by"].as_str().unwrap_or("")), self.secrets, theme), theme.fg(if base { Tone::Faint } else { Tone::Normal })),
                ]));
            }
            let c = &image["config"];
            let list = |v: &Value| v.as_array().map(|a| a.iter().filter_map(Value::as_str).map(clean).collect::<Vec<_>>().join(" ")).unwrap_or_default();
            for (label, value) in [("Entrypoint", list(&c["entrypoint"])), ("Cmd", list(&c["cmd"])), ("Workdir", clean(c["workdir"].as_str().unwrap_or(""))), ("User", clean(c["user"].as_str().unwrap_or(""))), ("Ports", list(&c["ports"])), ("Volumes", list(&c["volumes"]))] {
                if !value.is_empty() {
                    lines.push(Line::from(vec![Span::styled(format!("{label:<11}"), theme.fg(Tone::Muted)), Span::raw(value)]));
                }
            }
            for e in c["env"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                let (name, value) = e.split_once('=').unwrap_or((e, ""));
                let hide = !self.secrets && !value.is_empty() && (secret_name(name) || value.split_once("://").is_some_and(|(_, r)| r.split('/').next().is_some_and(|a| a.contains(':') && a.contains('@'))));
                let value = if hide { theme.glyph("••••••••", "********").to_owned() } else { clean(value) };
                lines.push(Line::from(vec![Span::styled("Env        ", theme.fg(Tone::Muted)), Span::raw(format!("{}={value}", clean(name)))]));
            }
            lines.push(Line::default());
        }
        for m in l["materials"].as_array().into_iter().flatten() {
            if let Some(uri) = m["URI"].as_str() {
                lines.push(muted(&clean(&format!("from {uri}"))));
            }
        }
        lines
    }

    fn render_detail(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let Some(mut o) = self.open.take() else { return };
        let name = self.get(&o.key).map(|b| clean(if b.name.is_empty() { &b.id } else { &b.name })).unwrap_or_else(|| clean(&o.id));
        let inside = panel(area, buf, theme, &name, focused);
        if inside.width > 4 && inside.height > 3 {
            let pad = Rect::new(inside.x + 1, inside.y, inside.width - 2, inside.height);
            self.tab_spots = tabs(Rect::new(pad.x, pad.y, pad.width, 1), buf, theme, &TABS, o.tab, focused);
            let body = Rect::new(pad.x, pad.y + 2, pad.width, pad.height - 2);
            match o.tab {
                STEPS => {
                    // Half for what it is, the rest for its steps; the log has the whole error.
                    let used = draw_notes(body, buf, &self.meta_lines(&o, theme), (body.height / 2).max(1));
                    if o.detail.is_some() {
                        let table = Rect::new(body.x, body.y + used, body.width, body.height - used);
                        let empty = if self.get(&o.key).is_some_and(Build::running) { "No steps yet" } else { "No steps" };
                        o.steps.render(table, buf, theme, focused, empty);
                    }
                }
                LOG => {
                    let head = match o.step {
                        Some(_) => "one step · A shows all · / search · y copy",
                        None => "all steps · / search · y copy",
                    };
                    let head = if theme.ascii { head.replace('·', "|") } else { head.to_owned() };
                    put(buf, body.x, body.y, body.width, &head, theme.fg(Tone::Faint), theme);
                    let log = Rect::new(body.x, body.y + 1, body.width, body.height.saturating_sub(1));
                    if o.detail.is_some() {
                        o.log.render(log, buf, theme);
                    } else {
                        put(buf, log.x, log.y, log.width, "Loading…", theme.fg(Tone::Muted), theme);
                    }
                }
                _ => {
                    let lines = self.layer_lines(&o, theme);
                    o.text.render(body, buf, &lines);
                }
            }
        }
        self.open = Some(o);
    }
}

impl Screen for Builds {
    fn id(&self) -> &'static str {
        "builds"
    }
    fn title(&self) -> &'static str {
        "Builds"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        self.cli = (self.has_cli)();
        self.ask_list(ctx);
        Self::ask_cache(ctx);
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        self.visible = false;
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        self.since = self.since.saturating_add(1);
        if self.asking > 0 {
            self.asking = if self.asking >= PATIENCE { 0 } else { self.asking + 1 };
        }
        let every = if self.running() { BUSY_EVERY } else { IDLE_EVERY };
        if self.since >= every && self.asking == 0 {
            self.ask_list(ctx);
            let running = self.open.as_ref().and_then(|o| self.get(&o.key)).is_some_and(Build::running);
            if running && let Some(o) = &self.open {
                Self::ask_detail(o, ctx);
            }
        }
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        let theme = ctx.theme;
        let error = event["error"].as_str().map(|e| clean_lines(e).join(" "));
        match kind {
            "builds" => {
                self.asking = 0;
                let was_loaded = std::mem::replace(&mut self.loaded, true);
                self.error = error.unwrap_or_default();
                // A failed reading is not an empty history.
                if !self.error.is_empty() {
                    return;
                }
                let builds: Vec<Build> = event["builds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|b| Build {
                        source: text_of(&b["source"]),
                        builder: text_of(&b["builder"]),
                        id: text_of(&b["id"]),
                        name: text_of(&b["name"]),
                        status: text_of(&b["status"]),
                        started: text_of(&b["started"]),
                        completed: text_of(&b["completed"]),
                        steps: b["steps"].as_u64().unwrap_or(0),
                        done: b["done"].as_u64().unwrap_or(0),
                        cached: b["cached"].as_u64().unwrap_or(0),
                    })
                    .collect();
                // A build that ended since: its steps once more, and the cache.
                let ended = self.open.as_ref().is_some_and(|o| self.get(&o.key).is_some_and(Build::running) && builds.iter().any(|b| b.key() == o.key && !b.running()));
                // A new record (the form's, or anyone's) or the last one ending.
                let new = was_loaded && builds.iter().any(|b| self.get(&b.key()).is_none());
                let finished = new || (self.running() && !builds.iter().any(Build::running));
                self.builds = builds;
                self.redraw(&theme);
                if let Some(o) = &self.open {
                    if self.get(&o.key).is_none() {
                        self.open = None;
                        self.inside = false;
                    } else if ended {
                        Self::ask_detail(o, ctx);
                    }
                }
                if finished && self.visible {
                    Self::ask_cache(ctx);
                }
            }
            "build" => {
                let (internal, show) = (self.internal, self.secrets);
                let Some(o) = self.open.as_mut().filter(|o| Self::matches(o, event)) else { return };
                o.detail = Some(event.clone());
                Self::redraw_steps(o, internal, show, &theme);
                if o.tab == LOG {
                    Self::fill_log(o, show, &theme, false);
                }
            }
            "buildlayers" => {
                if let Some(o) = self.open.as_mut().filter(|o| Self::matches(o, event)) {
                    o.layers = Some(event.clone());
                }
            }
            "buildpruned" => {
                self.pruning = false;
                match error {
                    Some(e) => ctx.toast(ToastKind::Error, format!("Couldn't clear the build cache: {e}")),
                    None => {
                        let freed = event["freed"].as_f64().unwrap_or(0.0);
                        ctx.toast(ToastKind::Ok, format!("Build cache cleared: freed {}", bytes(freed)));
                    }
                }
                Self::ask_cache(ctx);
            }
            "tui-api" if event["tag"] == CACHE_TAG && event["ok"] == true => self.cache = Some(cache_of(&event["body"])),
            "state" => match event["state"].as_str() {
                Some("stopped") => self.stopped = Some(error.unwrap_or_default()),
                Some(state) => {
                    if self.stopped.take().is_some() && state == "running" && self.visible {
                        self.ask_list(ctx);
                        Self::ask_cache(ctx);
                    }
                }
                None => {}
            },
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        if self.inside {
            return self.detail_key(key, ctx) || self.action_key(key, ctx);
        }
        let current = self.table.current_id().map(str::to_owned);
        match key.code {
            KeyCode::Enter | KeyCode::Char('l') => {
                let Some(id) = current else { return true };
                self.open_build(&id, ctx);
                self.inside = true;
                if key.code == KeyCode::Char('l') {
                    self.select_tab(LOG, ctx);
                }
            }
            KeyCode::Char('y') => {
                if let Some(b) = self.target() {
                    ctx.copy(b.id);
                }
            }
            KeyCode::Char(' ' | 'a') => {}
            _ => return self.action_key(key, ctx) || self.table.key(key),
        }
        true
    }

    fn on_mouse(&mut self, m: MouseEvent, ctx: &mut Ctx) {
        let inside = |r: Rect| m.column >= r.x && m.column < r.right() && m.row >= r.y && m.row < r.bottom();
        let click = m.kind == MouseEventKind::Down(MouseButton::Left);
        if let Some(&(_, tab)) = self.tab_spots.iter().find(|(r, _)| click && inside(*r)) {
            self.inside = true;
            self.select_tab(tab, ctx);
            return;
        }
        if inside(self.list_area) {
            let hit = self.table.mouse(m);
            if hit || !click {
                self.inside = false;
            }
            return;
        }
        if let Some(o) = &mut self.open {
            if click {
                self.inside = true;
            }
            match o.tab {
                STEPS => {
                    o.steps.mouse(m);
                }
                LOG => o.log.mouse(m),
                _ => o.text.mouse(m),
            }
        }
    }

    fn on_filter(&mut self, filter: &str) {
        self.inside = false;
        self.table.set_filter(filter);
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        let Some((_, what)) = self.pending.take_if(|(t, _)| t == tag) else { return };
        match what {
            Pending::Remove { builder, source, id } => ctx.send("rmbuild", json!({"name": builder, "source": source, "id": id})),
            Pending::Prune => {
                self.pruning = true;
                ctx.send("buildprune", Value::Null);
            }
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        if tag != "builds-new" || values.len() != self.form.len() {
            return;
        }
        for (kept, value) in self.form.iter_mut().zip(&values) {
            kept.clone_from(value);
        }
        match build_argv(&values) {
            Ok(argv) => {
                ctx.run(argv);
                // Read the history as soon as the terminal is back.
                self.since = IDLE_EVERY;
                self.asking = 0;
            }
            Err(why) => ctx.toast(ToastKind::Error, why),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let beside = area.width >= 130;
        self.wide = beside || (area.height >= 28 && area.width >= 60);
        self.tab_spots.clear();
        self.list_area = Rect::default();
        if !self.wide && self.inside {
            self.render_detail(area, buf, theme, focused);
            return;
        }
        let split = self.wide && self.open.is_some();
        let list = if split && beside {
            Rect::new(area.x, area.y, area.width / 2, area.height)
        } else if split {
            let rows = self.builds.len() as u16 + 4;
            Rect::new(area.x, area.y, area.width, rows.clamp(6, (area.height / 3).max(6)))
        } else {
            area
        };
        self.list_area = list;
        let mut title = format!("Builds {}", self.builds.len());
        if self.pruning {
            title += ", clearing the cache…";
        } else if let Some((size, _)) = self.cache {
            title += &format!(", cache {}", bytes(size as f64));
        }
        let inside = panel(list, buf, theme, &title, focused && !(split && self.inside));
        let mut banner = Vec::new();
        if let Some(why) = &self.stopped {
            banner.push(Line::styled(format!("The engine is stopped. {why}"), theme.fg(Tone::Err)));
        }
        if !self.cli {
            banner.push(Line::styled(NO_CLI, theme.fg(Tone::Warn)));
        }
        if !self.error.is_empty() {
            banner.push(Line::styled(self.error.clone(), theme.fg(Tone::Err)));
        }
        let notes = Rect::new(inside.x + 1, inside.y, inside.width.saturating_sub(2), inside.height);
        let used = draw_notes(notes, buf, &banner, inside.height / 2);
        let table = Rect::new(inside.x, inside.y + used, inside.width, inside.height - used);
        let empty = if self.loaded { "No builds yet. b starts one." } else { "Reading build history…" };
        self.table.render(table, buf, theme, focused && !self.inside, empty);
        if split {
            let detail = if beside { Rect::new(list.right(), area.y, area.width - list.width, area.height) } else { Rect::new(area.x, list.bottom(), area.width, area.height - list.height) };
            self.render_detail(detail, buf, theme, focused && self.inside);
        }
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        let mut all = Vec::new();
        match self.open.as_ref().filter(|_| self.inside) {
            Some(o) => {
                all.push(Action::new("Esc", KeyCode::Esc, "back").hint());
                all.push(Action::new("Tab 1-3", KeyCode::Tab, "next tab").hint());
                match o.tab {
                    STEPS => all.extend([Action::new("Enter", KeyCode::Enter, "step's log").hint(), Action::new("i", C('i'), "internal steps")]),
                    LOG => all.extend([Action::new("/", C('/'), "search the log").hint(), Action::new("A", C('A'), "every step's log"), Action::new("f", C('f'), "follow"), Action::new("w", C('w'), "wrap")]),
                    _ => {}
                }
                all.extend([Action::new("y", C('y'), "copy (log or ID)"), Action::new("x", C('x'), "show or hide secrets")]);
            }
            None => all.extend([
                Action::new("Enter", KeyCode::Enter, "details").hint(),
                Action::new("l", C('l'), "log").hint(),
                Action::new("y", C('y'), "copy ID"),
                Action::new("o O", C('o'), "sort, reverse"),
            ]),
        }
        all.extend([
            Action::new("b", C('b'), "build").hint(),
            Action::new("d", C('d'), "remove").hint(),
            Action::new("P", C('P'), "clear the cache").hint(),
            Action::new("R", C('R'), "reload"),
        ]);
        all
    }

    fn count(&self) -> Option<usize> {
        self.loaded.then_some(self.builds.len())
    }
}

#[cfg(test)]
#[path = "builds_tests.rs"]
mod tests;
