//! Plugins: what is installed, with each one's state, permissions, settings
//! and activity; the directory (asked for only when opened) and a folder or
//! `.kpkg` file, installed after a yes to the permissions it asks.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use serde_json::{Map, Value, json};

use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::plugins::manifest::valid_id;
use crate::tui::text::clean;
use crate::tui::widgets::{Cell, Column, Row, Table, TextView, panel, put, tabs};

const TABS: [&str; 3] = ["1 Installed", "2 Directory", "3 Activity"];
const INSTALLED: usize = 0;
const DIRECTORY: usize = 1;
const ACTIVITY: usize = 2;
const FILTERS: [&str; 3] = ["all", "http", "problems"];
/// Activity lines asked for at once.
const PAGE: usize = 200;
/// From this width the plugin under the cursor is described beside the list.
const WIDE: u16 = 90;
/// Seconds between two readings of the list.
const POLL: u8 = 3;

/// A plugin being added: asked about, then installed.
#[derive(Debug, Default)]
struct Adding {
    req: String,
    /// The directory's id, or "" for a folder or file at `path`.
    id: String,
    path: String,
    /// What the engine read from it: its name, permissions and digest.
    plugin: Option<Value>,
    error: String,
    installing: bool,
}

#[derive(Debug)]
pub struct Plugins {
    tab: usize,
    table: Table,
    items: Vec<Value>,
    loaded: bool,
    error: String,
    stopped: bool,
    /// The plugin whose page has the keys.
    inside: Option<String>,
    detail: TextView,
    /// The plugin whose settings are open.
    settings: Option<String>,
    settings_table: Table,
    /// Why the engine did not take a plugin's settings, by id and key.
    refused: HashMap<String, Map<String, Value>>,
    directory: Table,
    catalog: Option<Vec<Value>>,
    catalog_loading: bool,
    catalog_error: String,
    adding: Option<Adding>,
    preview: TextView,
    requests: u64,
    activity: Vec<Value>,
    /// Whose activity, or "" for all.
    scope: String,
    filter_at: usize,
    offset: usize,
    total: usize,
    sequence: u64,
    activity_view: TextView,
    activity_loaded: bool,
    /// The plugin a confirm is about.
    pending: String,
    visible: bool,
    since: u8,
    tab_spots: Vec<(Rect, usize)>,
    list_area: Rect,
}

impl Default for Plugins {
    fn default() -> Plugins {
        Plugins {
            tab: INSTALLED,
            table: Table::new(vec![Column::new("", 1), Column::new("NAME", 12).grow(3), Column::new("VERSION", 7).optional(3), Column::new("STATE", 8), Column::new("RUNS", 9).optional(2)]),
            items: Vec::new(),
            loaded: false,
            error: String::new(),
            stopped: false,
            inside: None,
            detail: TextView::wrapped(),
            settings: None,
            settings_table: Table::new(vec![Column::new("SETTING", 14).grow(2), Column::new("VALUE", 16).grow(3)]),
            refused: HashMap::new(),
            directory: Table::new(vec![
                Column::new("NAME", 12).grow(2),
                Column::new("BY", 8).optional(3),
                Column::new("KIND", 10).optional(2),
                Column::new("VERSION", 7).optional(1),
                Column::new("", 9),
                Column::new("ABOUT", 16).grow(5).optional(4),
            ]),
            catalog: None,
            catalog_loading: false,
            catalog_error: String::new(),
            adding: None,
            preview: TextView::wrapped(),
            requests: 0,
            activity: Vec::new(),
            scope: String::new(),
            filter_at: 0,
            offset: 0,
            total: 0,
            sequence: 0,
            activity_view: TextView::default(),
            activity_loaded: false,
            pending: String::new(),
            visible: false,
            since: 0,
            tab_spots: Vec::new(),
            list_area: Rect::default(),
        }
    }
}

fn text_of(v: &Value) -> String {
    clean(v.as_str().unwrap_or(""))
}

fn texts(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().map(text_of).filter(|s| !s.is_empty()).collect()
}

/// A value as the page writes it, for a setting's `when`.
fn plain(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A setting is shown when every setting it names has the value it wants.
fn shown(setting: &Value, all: &[Value]) -> bool {
    setting["when"].as_object().into_iter().flatten().all(|(key, want)| {
        let value = all.iter().find(|s| s["key"] == key.as_str()).map(|s| plain(&s["value"])).unwrap_or_default();
        value == plain(want)
    })
}

fn state_of(p: &Value, theme: &Theme) -> (&'static str, String, Tone) {
    let state = p["state"].as_str().unwrap_or("");
    if p["on"] != true {
        return (theme.glyph("○", "-"), "off".to_owned(), Tone::Faint);
    }
    match state {
        "ready" | "running" | "static" | "" => (theme.glyph("●", "*"), "on".to_owned(), Tone::Ok),
        "failed" => (theme.glyph("✗", "x"), "failed".to_owned(), Tone::Err),
        other => (theme.glyph("◌", "~"), clean(other), Tone::Warn),
    }
}

fn runs(p: &Value) -> &'static str {
    match p["runs"].as_str() {
        Some("container") => "container",
        Some("wasm") => "wasm",
        _ => "",
    }
}

/// The permissions asked, the warnings first.
fn permissions(p: &Value) -> Vec<String> {
    let mut all = texts(&p["perms"]);
    if all.is_empty() {
        all = texts(&p["sites"]).into_iter().map(|s| format!("Reach {s}")).collect();
    }
    all.sort_by_key(|line| !line.starts_with("Warning"));
    all
}

fn signature(p: &Value) -> &'static str {
    if p["signed"] == true || p["verified"] == true { "verified" } else { "not verified" }
}

fn heading(theme: &Theme, text: &str) -> Line<'static> {
    Line::styled(text.to_owned(), theme.bold(Tone::Accent))
}

fn pair(theme: &Theme, label: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![Span::styled(format!("{label:<10}"), theme.fg(Tone::Muted)), Span::raw(value.into())])
}

fn permission_lines(p: &Value, theme: &Theme) -> Vec<Line<'static>> {
    let all = permissions(p);
    if all.is_empty() {
        return vec![Line::styled("  Nothing listed", theme.fg(Tone::Muted))];
    }
    all.into_iter()
        .map(|line| {
            let tone = if line.starts_with("Warning") { Tone::Warn } else { Tone::Normal };
            Line::styled(format!("  {line}"), theme.fg(tone))
        })
        .collect()
}

/// How long ago `at` (milliseconds since 1970) was.
fn ago(at: u64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let s = now.saturating_sub(at / 1000);
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

impl Plugins {
    fn get(&self, id: &str) -> Option<&Value> {
        self.items.iter().find(|p| p["id"] == id)
    }

    /// The plugin an action is about: the open one, else the one under the cursor.
    fn selected(&self) -> Option<String> {
        self.inside.clone().or_else(|| self.table.current_id().map(str::to_owned))
    }

    fn name_of(&self, id: &str) -> String {
        self.get(id).map(|p| text_of(&p["name"])).filter(|n| !n.is_empty()).unwrap_or_else(|| clean(id))
    }

    fn redraw(&mut self, theme: &Theme) {
        let rows = self
            .items
            .iter()
            .map(|p| {
                let (mark, word, tone) = state_of(p, theme);
                Row {
                    id: p["id"].as_str().unwrap_or("").to_owned(),
                    group: String::new(),
                    search: format!("{} {}", text_of(&p["id"]), text_of(&p["description"])),
                    cells: vec![
                        Cell::new(mark).tone(tone),
                        Cell::new(text_of(&p["name"])),
                        Cell::new(text_of(&p["version"])).tone(Tone::Muted),
                        Cell::new(word).tone(tone),
                        Cell::new(runs(p)).tone(Tone::Muted),
                    ],
                }
            })
            .collect();
        self.table.set_rows(rows);
        self.redraw_settings(theme);
        self.redraw_directory();
    }

    fn redraw_directory(&mut self) {
        let rows = self
            .catalog
            .iter()
            .flatten()
            .map(|p| {
                let id = p["id"].as_str().unwrap_or("").to_owned();
                let installed = self.get(&id).map(|have| if have["version"] == p["version"] { "installed" } else { "update" });
                let (word, tone) = match installed {
                    Some("installed") => ("installed", Tone::Ok),
                    Some(other) => (other, Tone::Warn),
                    None => ("", Tone::Normal),
                };
                let about = text_of(&p["description"]);
                Row {
                    id,
                    group: String::new(),
                    search: format!("{about} {}", text_of(&p["category"])),
                    cells: vec![
                        Cell::new(text_of(&p["name"])),
                        Cell::new(text_of(&p["publisher"])).tone(if signature(p) == "verified" { Tone::Muted } else { Tone::Warn }),
                        Cell::new(text_of(&p["category"])).tone(Tone::Muted),
                        Cell::new(text_of(&p["version"])).tone(Tone::Faint),
                        Cell::new(word).tone(tone),
                        Cell::new(about).tone(Tone::Muted),
                    ],
                }
            })
            .collect();
        self.directory.set_rows(rows);
    }

    fn settings_of(&self, id: &str) -> Vec<Value> {
        let all = self.get(id).and_then(|p| p["settings"].as_array()).cloned().unwrap_or_default();
        all.iter().filter(|s| shown(s, &all)).cloned().collect()
    }

    fn setting(&self) -> Option<(String, Value)> {
        let id = self.settings.clone()?;
        let key = self.settings_table.current_id()?.to_owned();
        let setting = self.settings_of(&id).into_iter().find(|s| s["key"] == key.as_str())?;
        Some((id, setting))
    }

    fn value_text(setting: &Value, theme: &Theme) -> (String, Tone) {
        match setting["type"].as_str().unwrap_or("") {
            "secret" if setting["set"] == true => (theme.glyph("•••••••• set", "******** set").to_owned(), Tone::Normal),
            "secret" => ("not set".to_owned(), Tone::Faint),
            "switch" if setting["value"] == true => ("on".to_owned(), Tone::Ok),
            "switch" => ("off".to_owned(), Tone::Muted),
            _ => (clean(&plain(&setting["value"])), Tone::Normal),
        }
    }

    fn redraw_settings(&mut self, theme: &Theme) {
        let Some(id) = self.settings.clone() else { return };
        let refused = self.refused.get(&id).cloned().unwrap_or_default();
        let rows = self
            .settings_of(&id)
            .iter()
            .map(|s| {
                let key = s["key"].as_str().unwrap_or("").to_owned();
                let (value, tone) = match refused.get(&key) {
                    Some(why) => (format!("not saved: {}", text_of(why)), Tone::Err),
                    None => Self::value_text(s, theme),
                };
                Row { id: key.clone(), group: String::new(), search: key, cells: vec![Cell::new(text_of(&s["label"])), Cell::new(value).tone(tone)] }
            })
            .collect();
        self.settings_table.set_rows(rows);
    }

    fn ask_list(ctx: &mut Ctx) {
        ctx.api("GET", "/kiri/plugins", None, "plugins:list");
    }

    fn ask_catalog(&mut self, ctx: &mut Ctx) {
        self.catalog_loading = true;
        self.catalog_error.clear();
        ctx.api("GET", "/kiri/plugins/catalog", None, "plugins:catalog");
    }

    fn ask_activity(&mut self, ctx: &mut Ctx) {
        self.sequence += 1;
        ctx.send("plugin", json!({"action": "activity", "id": self.scope, "value": {"filter": FILTERS[self.filter_at], "offset": self.offset, "limit": PAGE, "seq": self.sequence}}));
    }

    fn select_tab(&mut self, tab: usize, ctx: &mut Ctx) {
        self.tab = tab;
        self.inside = None;
        self.settings = None;
        // The directory is somebody else's server: asked only from here.
        if tab == DIRECTORY && self.catalog.is_none() && !self.catalog_loading {
            self.ask_catalog(ctx);
        }
        if tab == ACTIVITY {
            self.ask_activity(ctx);
        }
    }

    /// Asks the engine to read a plugin: from the directory it is downloaded
    /// and checked, nothing runs.
    fn prepare(&mut self, id: &str, path: &str, ctx: &mut Ctx) {
        self.requests += 1;
        let req = self.requests.to_string();
        let value = if path.is_empty() { json!({"id": id, "req": req}) } else { json!({"path": path, "req": req}) };
        let id = if path.is_empty() { id } else { "" };
        self.adding = Some(Adding { req, id: id.to_owned(), path: path.to_owned(), ..Adding::default() });
        self.preview.top();
        ctx.send("plugin", json!({"action": "prompt", "id": id, "value": value}));
    }

    /// The yes or no before an install, the permissions in it.
    fn confirm_install(&self, ctx: &mut Ctx) {
        let Some(a) = &self.adding else { return };
        let Some(p) = a.plugin.as_ref().filter(|_| !a.installing) else { return };
        let name = text_of(&p["name"]);
        let mut body = vec![format!("{name} {} by {}, {}.", text_of(&p["version"]), text_of(&p["publisher"]), signature(p)), "It asks to:".to_owned()];
        body.extend(permissions(p).into_iter().map(|l| format!("  {l}")));
        ctx.confirm("install", format!("Install {name}?"), body);
    }

    fn toggle(&mut self, ctx: &mut Ctx) {
        let Some(id) = self.selected().filter(|id| valid_id(id)) else { return };
        let Some(on) = self.get(&id).map(|p| p["on"] == true) else { return };
        let verb = if on { "off" } else { "on" };
        ctx.api("POST", format!("/kiri/plugins/{id}/{verb}"), None, format!("plugins:{verb}"));
    }

    fn ask_remove(&mut self, ctx: &mut Ctx) {
        let Some(id) = self.selected().filter(|id| valid_id(id)) else { return };
        let name = self.name_of(&id);
        self.pending = id;
        ctx.confirm("remove", "Remove plugin", vec![format!("Remove {name}?"), "Its settings and saved secrets are deleted with it.".to_owned()]);
    }

    fn open_settings(&mut self, ctx: &mut Ctx) {
        let Some(id) = self.selected() else { return };
        if self.settings_of(&id).is_empty() {
            ctx.toast(ToastKind::Info, format!("{} has no settings", self.name_of(&id)));
            return;
        }
        self.settings = Some(id);
        let theme = ctx.theme;
        self.redraw_settings(&theme);
    }

    fn save(&mut self, id: &str, key: &str, value: Value, ctx: &mut Ctx) {
        if let Some(refused) = self.refused.get_mut(id) {
            refused.remove(key);
        }
        let mut values = Map::new();
        values.insert(key.to_owned(), value);
        ctx.send("plugin", json!({"action": "set", "id": id, "value": values}));
    }

    fn edit_setting(&mut self, ctx: &mut Ctx) {
        let Some((id, s)) = self.setting() else { return };
        let key = s["key"].as_str().unwrap_or("").to_owned();
        let label = text_of(&s["label"]);
        let kind = s["type"].as_str().unwrap_or("");
        if kind == "switch" {
            let on = s["value"] == true;
            return self.save(&id, &key, json!(!on), ctx);
        }
        let field = match kind {
            "secret" => Field::secret(format!("{label} (empty keeps it)")),
            "choice" => Field::new(format!("{label} ({})", texts(&s["choices"]).join(", ")), plain(&s["value"])),
            _ => Field::new(label.clone(), plain(&s["value"])),
        };
        self.pending = key;
        ctx.prompt("setting", format!("{}: {label}", self.name_of(&id)), vec![field]);
    }

    fn settings_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        match key.code {
            KeyCode::Esc => self.settings = None,
            KeyCode::Enter => self.edit_setting(ctx),
            KeyCode::Char('x') => {
                if let Some((_, s)) = self.setting().filter(|(_, s)| s["type"] == "secret" && s["set"] == true) {
                    self.pending = s["key"].as_str().unwrap_or("").to_owned();
                    ctx.confirm("clear", "Forget the secret", vec![format!("Delete the saved {}?", text_of(&s["label"])), "It cannot be read back.".to_owned()]);
                }
            }
            KeyCode::Char('y') => {
                if let Some((_, s)) = self.setting() {
                    let link = text_of(&s["link"]);
                    if link.is_empty() {
                        ctx.toast(ToastKind::Info, "This setting has no link");
                    } else {
                        ctx.copy(link);
                    }
                }
            }
            _ => return self.settings_table.key(key),
        }
        true
    }

    fn preview_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        match key.code {
            KeyCode::Esc => self.adding = None,
            KeyCode::Char('a') | KeyCode::Enter => self.confirm_install(ctx),
            _ => return self.preview.key(key),
        }
        true
    }

    fn plugin_lines(&self, p: &Value, theme: &Theme) -> Vec<Line<'static>> {
        let id = p["id"].as_str().unwrap_or("");
        let (mark, word, tone) = state_of(p, theme);
        let mut lines = vec![
            Line::from(vec![Span::styled(text_of(&p["name"]), theme.bold(Tone::Light)), Span::styled(format!("  {mark} {word}"), theme.fg(tone))]),
            Line::styled(format!("by {}, {}, version {}", text_of(&p["publisher"]), signature(p), text_of(&p["version"])), theme.fg(Tone::Muted)),
        ];
        let error = text_of(&p["error"]);
        if !error.is_empty() {
            lines.push(Line::styled(error, theme.fg(Tone::Err)));
        }
        let about = text_of(&p["description"]);
        if !about.is_empty() {
            lines.push(Line::raw(about));
        }
        let status = &p["status"];
        if status.is_object() {
            lines.push(Line::default());
            lines.push(Line::raw(text_of(&status["text"])));
            lines.extend(status["lines"].as_array().into_iter().flatten().map(|l| Line::raw(format!("  {}", text_of(&l["text"])))));
        }
        lines.push(Line::default());
        lines.push(heading(theme, "Permissions"));
        lines.extend(permission_lines(p, theme));
        let shares: Vec<Line<'static>> = p["shares"].as_object().into_iter().flatten().map(|(_, s)| Line::raw(format!("  {}  {}", text_of(&s["label"]), text_of(&s["url"])))).collect();
        if !shares.is_empty() {
            lines.push(Line::default());
            lines.push(heading(theme, "Public links it opened"));
            lines.extend(shares);
        }
        let containers = texts(&p["containers"]);
        if !containers.is_empty() {
            lines.push(Line::default());
            lines.push(pair(theme, "Containers", containers.join(", ")));
        }
        let settings = self.settings_of(id);
        if !settings.is_empty() {
            lines.push(Line::default());
            lines.push(heading(theme, "Settings (c changes them)"));
            for s in &settings {
                let (value, tone) = Self::value_text(s, theme);
                lines.push(Line::from(vec![Span::raw(format!("  {}  ", text_of(&s["label"]))), Span::styled(value, theme.fg(tone))]));
            }
        }
        lines
    }

    fn preview_lines(&self, a: &Adding, theme: &Theme) -> Vec<Line<'static>> {
        let muted = |s: &str| Line::styled(s.to_owned(), theme.fg(Tone::Muted));
        let mut lines = Vec::new();
        if let Some(p) = &a.plugin {
            lines.push(Line::styled(format!("{} {}", text_of(&p["name"]), text_of(&p["version"])), theme.bold(Tone::Light)));
            lines.push(Line::styled(format!("by {}, {}", text_of(&p["publisher"]), signature(p)), theme.fg(if signature(p) == "verified" { Tone::Muted } else { Tone::Warn })));
            lines.push(Line::raw(text_of(&p["description"])));
            lines.push(Line::default());
            lines.push(heading(theme, "It asks to"));
            lines.extend(permission_lines(p, theme));
            lines.push(Line::default());
        }
        if !a.error.is_empty() {
            lines.push(Line::styled(a.error.clone(), theme.fg(Tone::Err)));
            lines.push(muted("Esc goes back."));
        } else if a.installing {
            lines.push(muted("Installing…"));
        } else if a.plugin.is_some() {
            lines.push(Line::styled("a installs it (asks first), Esc goes back.", theme.bold(Tone::Accent)));
        } else if a.path.is_empty() {
            lines.push(muted("Downloading and checking it. Nothing runs."));
        } else {
            lines.push(muted("Reading it…"));
        }
        lines
    }

    fn activity_lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        if !self.activity_loaded {
            return vec![Line::styled("Loading…", theme.fg(Tone::Muted))];
        }
        if self.activity.is_empty() {
            return vec![Line::styled("Nothing yet", theme.fg(Tone::Muted))];
        }
        self.activity
            .iter()
            .map(|a| {
                let ok = a["ok"] == true;
                let id = a["id"].as_str().unwrap_or("");
                Line::from(vec![
                    Span::styled(format!("{:>4} ", ago(a["at"].as_u64().unwrap_or(0))), theme.fg(Tone::Faint)),
                    Span::styled(if ok { theme.glyph("✓ ", "+ ") } else { theme.glyph("✗ ", "x ") }, theme.fg(if ok { Tone::Ok } else { Tone::Err })),
                    Span::styled(format!("{} ", self.name_of(id)), theme.fg(Tone::Light)),
                    Span::styled(format!("{} ", text_of(&a["kind"])), theme.fg(Tone::Muted)),
                    Span::raw(text_of(&a["text"])),
                    Span::styled(format!(" {} ms", a["ms"].as_u64().unwrap_or(0)), theme.fg(Tone::Faint)),
                ])
            })
            .collect()
    }

    fn render_installed(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let wide = area.width >= WIDE;
        let list = if wide { Rect::new(area.x, area.y, area.width * 9 / 20, area.height) } else { area };
        let empty = if !self.loaded { "Waiting for the engine…" } else { "No plugins. 2 opens the directory, i adds a folder." };
        if wide || self.inside.is_none() {
            self.list_area = list;
            self.table.render(list, buf, theme, focused && self.inside.is_none(), empty);
        }
        if !wide && self.inside.is_none() {
            return;
        }
        let at = if wide { Rect::new(list.right() + 2, area.y, area.width.saturating_sub(list.width + 2), area.height) } else { area };
        if let Some(p) = self.selected().and_then(|id| self.get(&id).cloned()) {
            let lines = self.plugin_lines(&p, theme);
            self.detail.render(at, buf, &lines);
        }
    }

    fn render_settings(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let Some(id) = self.settings.clone() else { return };
        put(buf, area.x, area.y, area.width, &format!("Settings of {}", self.name_of(&id)), theme.bold(Tone::Light), theme);
        let help_rows = 4.min(area.height.saturating_sub(4));
        let list = Rect::new(area.x, area.y + 1, area.width, area.height.saturating_sub(1 + help_rows));
        self.settings_table.render(list, buf, theme, focused, "No settings");
        if let Some((_, s)) = self.setting() {
            let mut lines = vec![Line::styled(text_of(&s["help"]), theme.fg(Tone::Muted))];
            let key = s["key"].as_str().unwrap_or("");
            if let Some(why) = self.refused.get(&id).and_then(|r| r.get(key)) {
                lines.insert(0, Line::styled(format!("Not saved: {}", text_of(why)), theme.fg(Tone::Err)));
            }
            let link = text_of(&s["link"]);
            if !link.is_empty() {
                lines.push(Line::styled(format!("{link}  (y copies)"), theme.fg(Tone::Light)));
            }
            TextView::wrapped().render(Rect::new(area.x, list.bottom(), area.width, help_rows), buf, &lines);
        }
    }
}

impl Screen for Plugins {
    fn id(&self) -> &'static str {
        "plugins"
    }
    fn title(&self) -> &'static str {
        "Plugins"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        self.since = 0;
        Self::ask_list(ctx);
        if self.tab == ACTIVITY {
            self.ask_activity(ctx);
        }
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        self.visible = false;
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        self.since += 1;
        if self.since >= POLL {
            self.since = 0;
            ctx.send("plugin", json!({"action": "list"}));
            if self.tab == ACTIVITY {
                self.ask_activity(ctx);
            }
        }
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        let theme = ctx.theme;
        match kind {
            "state" => self.stopped = event["state"] == "stopped",
            "plugins" => {
                self.items = event["plugins"].as_array().cloned().unwrap_or_default();
                (self.loaded, self.error) = (true, String::new());
                if self.inside.as_ref().is_some_and(|id| self.get(id).is_none()) {
                    self.inside = None;
                }
                if self.settings.as_ref().is_some_and(|id| self.get(id).is_none()) {
                    self.settings = None;
                }
                self.redraw(&theme);
                // The one being installed is there, with what was agreed to.
                let added = self.adding.as_ref().filter(|a| a.installing).and_then(|a| a.plugin.as_ref()).and_then(|wanted| {
                    let have = self.get(wanted["id"].as_str()?)?;
                    (have["digest"] == wanted["digest"]).then(|| (text_of(&have["name"]), have["on"] == true))
                });
                if let Some((name, on)) = added {
                    self.adding = None;
                    ctx.toast(ToastKind::Ok, if on { format!("Installed {name}") } else { format!("Installed {name}. o turns it on.") });
                }
            }
            "plugin-prompt" => {
                let Some(a) = &mut self.adding else { return };
                if event["req"].as_str() != Some(a.req.as_str()) || a.installing {
                    return;
                }
                match event["error"].as_str() {
                    Some(error) => a.error = clean(error),
                    None => a.plugin = Some(event["plugin"].clone()),
                }
            }
            "plugin-install" => {
                let error = text_of(&event["error"]);
                match &mut self.adding {
                    Some(a) => {
                        a.installing = false;
                        a.error = error;
                    }
                    None => ctx.toast(ToastKind::Error, error),
                }
            }
            "plugin-settings-saved" => {
                if let Some(id) = event["id"].as_str() {
                    self.refused.remove(id);
                    ctx.toast(ToastKind::Ok, "Saved");
                    ctx.send("plugin", json!({"action": "list"}));
                }
            }
            "plugin-settings-error" => {
                let Some(id) = event["id"].as_str() else { return };
                let errors = event["errors"].as_object().cloned().unwrap_or_default();
                let first = errors.values().next().map(text_of).unwrap_or_default();
                ctx.toast(ToastKind::Error, if first.is_empty() { "The settings were not saved".to_owned() } else { format!("Not saved: {first}") });
                self.refused.insert(id.to_owned(), errors);
                self.redraw_settings(&theme);
            }
            "plugin-activity" if event["seq"].as_u64() == Some(self.sequence) => {
                self.activity = event["lines"].as_array().cloned().unwrap_or_default();
                self.total = event["total"].as_u64().unwrap_or(0) as usize;
                self.activity_loaded = true;
                // The page emptied: back to the newest.
                if self.activity.is_empty() && self.offset > 0 {
                    self.offset = 0;
                }
            }
            "tui-api" => {
                let ok = event["ok"] == true;
                let body = &event["body"];
                let error = text_of(&event["error"]);
                match event["tag"].as_str() {
                    Some("plugins:list") if ok => {
                        let list = json!({"type": "plugins", "plugins": body["plugins"]});
                        self.on_event("plugins", &list, ctx);
                    }
                    Some("plugins:list") => self.error = error,
                    Some("plugins:catalog") => {
                        self.catalog_loading = false;
                        if ok {
                            self.catalog = Some(body["plugins"].as_array().cloned().unwrap_or_default());
                            self.redraw_directory();
                        } else {
                            self.catalog_error = error;
                        }
                    }
                    Some("plugins:on" | "plugins:off" | "plugins:remove") if ok => ctx.send("plugin", json!({"action": "list"})),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        if self.adding.is_some() {
            return self.preview_key(key, ctx);
        }
        if self.settings.is_some() {
            return self.settings_key(key, ctx);
        }
        match key.code {
            KeyCode::Char(c @ '1'..='3') => {
                self.select_tab(c as usize - '1' as usize, ctx);
                return true;
            }
            KeyCode::Char('i') => {
                ctx.prompt("add", "Add a plugin", vec![Field::new("Folder or .kpkg file on this server", "")]);
                return true;
            }
            _ => {}
        }
        match self.tab {
            INSTALLED => match key.code {
                KeyCode::Char('o') => self.toggle(ctx),
                KeyCode::Char('d') | KeyCode::Delete => self.ask_remove(ctx),
                KeyCode::Char('c') => self.open_settings(ctx),
                KeyCode::Char('A') => {
                    if let Some(id) = self.selected() {
                        self.scope = id;
                        (self.offset, self.activity_loaded) = (0, false);
                        self.select_tab(ACTIVITY, ctx);
                    }
                }
                KeyCode::Char('y') => match self.selected() {
                    Some(id) => ctx.copy(id),
                    None => return false,
                },
                KeyCode::Enter if self.inside.is_none() => {
                    self.inside = self.selected();
                    self.detail.top();
                }
                KeyCode::Esc if self.inside.is_some() => self.inside = None,
                _ if self.inside.is_some() => return self.detail.key(key),
                _ => {
                    self.detail.top();
                    return self.table.key(key);
                }
            },
            DIRECTORY => match key.code {
                KeyCode::Enter => {
                    let entry = self.directory.current_id().and_then(|id| self.catalog.iter().flatten().find(|p| p["id"] == id)).cloned();
                    if let Some(p) = entry {
                        let id = p["id"].as_str().unwrap_or("");
                        // A catalog of this server's own folders names their path.
                        let path = p["path"].as_str().unwrap_or("");
                        if path.is_empty() && !valid_id(id) {
                            ctx.toast(ToastKind::Error, "The directory's entry has no usable id");
                        } else {
                            self.prepare(id, path, ctx);
                        }
                    }
                }
                KeyCode::Char('r') => {
                    if !self.catalog_loading {
                        self.ask_catalog(ctx);
                    }
                }
                _ => return self.directory.key(key),
            },
            _ => match key.code {
                KeyCode::Char('f') => {
                    self.filter_at = (self.filter_at + 1) % FILTERS.len();
                    (self.offset, self.activity_loaded) = (0, false);
                    self.ask_activity(ctx);
                }
                KeyCode::Char('n') if self.offset + PAGE < self.total => {
                    self.offset += PAGE;
                    self.ask_activity(ctx);
                }
                KeyCode::Char('p') if self.offset > 0 => {
                    self.offset = self.offset.saturating_sub(PAGE);
                    self.ask_activity(ctx);
                }
                KeyCode::Esc if !self.scope.is_empty() => {
                    self.scope.clear();
                    (self.offset, self.activity_loaded) = (0, false);
                    self.ask_activity(ctx);
                }
                KeyCode::Char('y') => {
                    let lines: Vec<String> = self.activity_lines(&ctx.theme).iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
                    ctx.copy(lines.join("\n"));
                }
                _ => return self.activity_view.key(key),
            },
        }
        true
    }

    fn on_mouse(&mut self, m: MouseEvent, ctx: &mut Ctx) {
        let inside = |r: Rect| m.column >= r.x && m.column < r.right() && m.row >= r.y && m.row < r.bottom();
        let click = m.kind == MouseEventKind::Down(MouseButton::Left);
        if self.adding.is_some() {
            return self.preview.mouse(m);
        }
        if let Some(&(_, tab)) = self.tab_spots.iter().find(|(r, _)| click && inside(*r)) {
            return self.select_tab(tab, ctx);
        }
        if self.settings.is_some() {
            self.settings_table.mouse(m);
        } else if self.tab == DIRECTORY {
            self.directory.mouse(m);
        } else if self.tab == ACTIVITY {
            self.activity_view.mouse(m);
        } else if inside(self.list_area) {
            if self.table.mouse(m) {
                self.inside = None;
                self.detail.top();
            }
        } else {
            self.detail.mouse(m);
        }
    }

    fn on_filter(&mut self, filter: &str) {
        self.inside = None;
        match self.tab {
            DIRECTORY => self.directory.set_filter(filter),
            _ => self.table.set_filter(filter),
        }
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        match tag {
            "remove" => {
                let id = std::mem::take(&mut self.pending);
                if valid_id(&id) {
                    ctx.api("DELETE", format!("/kiri/plugins/{id}"), None, "plugins:remove");
                    self.inside = None;
                }
            }
            "clear" => {
                let key = std::mem::take(&mut self.pending);
                if let Some(id) = self.settings.clone() {
                    self.save(&id, &key, json!(""), ctx);
                }
            }
            "install" => {
                let Some(a) = &mut self.adding else { return };
                let Some(p) = &a.plugin else { return };
                // The digest of what was shown: anything else is refused.
                let value = if a.path.is_empty() { json!({"id": a.id, "sha256": p["digest"]}) } else { json!({"path": a.path, "sha256": p["digest"]}) };
                a.installing = true;
                a.error.clear();
                ctx.send("plugin", json!({"action": "install", "id": a.id, "value": value}));
            }
            _ => {}
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        let typed = values.into_iter().next().unwrap_or_default();
        match tag {
            "add" => {
                let path = typed.trim().to_owned();
                if !path.starts_with('/') {
                    ctx.toast(ToastKind::Error, "Give the full path, starting with /");
                } else {
                    self.prepare("", &path, ctx);
                }
            }
            "setting" => {
                let key = std::mem::take(&mut self.pending);
                let Some(id) = self.settings.clone() else { return };
                let Some(s) = self.settings_of(&id).into_iter().find(|s| s["key"] == key.as_str()) else { return };
                let value = match s["type"].as_str().unwrap_or("") {
                    "secret" if typed.is_empty() => return,
                    "number" => match typed.trim().parse::<i64>().map(Value::from).ok().or_else(|| typed.trim().parse::<f64>().ok().filter(|n| n.is_finite()).map(Value::from)) {
                        Some(n) => n,
                        None => return ctx.toast(ToastKind::Error, "That is not a number"),
                    },
                    _ => json!(typed),
                };
                self.save(&id, &key, value, ctx);
                let theme = ctx.theme;
                self.redraw_settings(&theme);
            }
            _ => {}
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let inside = panel(area, buf, theme, "Plugins", focused);
        self.tab_spots.clear();
        self.list_area = Rect::default();
        if inside.width < 8 || inside.height < 4 {
            return;
        }
        let pad = Rect::new(inside.x + 1, inside.y, inside.width - 2, inside.height);
        if self.stopped {
            put(buf, pad.x, pad.y, pad.width, "The engine is not running, or this account cannot reach it.", theme.fg(Tone::Err), theme);
            return;
        }
        self.tab_spots = tabs(Rect::new(pad.x, pad.y, pad.width, 1), buf, theme, &TABS, self.tab, focused);
        let mut body = Rect::new(pad.x, pad.y + 2, pad.width, pad.height - 2);
        if let Some(a) = &self.adding {
            let lines = self.preview_lines(a, theme);
            return self.preview.render(body, buf, &lines);
        }
        if self.settings.is_some() {
            return self.render_settings(body, buf, theme, focused);
        }
        let error = match self.tab {
            DIRECTORY => &self.catalog_error,
            _ => &self.error,
        };
        if !error.is_empty() {
            let lines = vec![Line::styled(error.clone(), theme.fg(Tone::Err))];
            let rows = body.height.min(4);
            TextView::wrapped().render(Rect::new(body.x, body.y, body.width, rows), buf, &lines);
            body = Rect::new(body.x, body.y + rows, body.width, body.height - rows);
        }
        match self.tab {
            INSTALLED => self.render_installed(body, buf, theme, focused),
            DIRECTORY => {
                put(buf, body.x, body.y, body.width, "Piri's plugin directory (runkiri.com). Enter reads one; nothing installs without a yes.", theme.fg(Tone::Faint), theme);
                let list = Rect::new(body.x, body.y + 1, body.width, body.height.saturating_sub(1));
                let empty = if self.catalog_loading {
                    "Loading the directory…"
                } else if self.catalog.is_some() {
                    "The directory is empty or unreachable. r asks again."
                } else {
                    "r loads the directory."
                };
                self.list_area = list;
                self.directory.render(list, buf, theme, focused, empty);
            }
            _ => {
                let whose = if self.scope.is_empty() { "all plugins".to_owned() } else { self.name_of(&self.scope) };
                let pages = if self.total > PAGE { format!(", {}-{} of {}", self.offset + 1, (self.offset + PAGE).min(self.total), self.total) } else { String::new() };
                put(buf, body.x, body.y, body.width, &format!("{whose}, showing {}{pages}", FILTERS[self.filter_at]), theme.fg(Tone::Faint), theme);
                let lines = self.activity_lines(theme);
                self.activity_view.render(Rect::new(body.x, body.y + 1, body.width, body.height.saturating_sub(1)), buf, &lines);
            }
        }
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        if self.adding.is_some() {
            return vec![Action::new("a", C('a'), "install").hint(), Action::new("Esc", KeyCode::Esc, "back").hint()];
        }
        if self.settings.is_some() {
            return vec![
                Action::new("Enter", KeyCode::Enter, "change").hint(),
                Action::new("x", C('x'), "forget a secret").hint(),
                Action::new("y", C('y'), "copy the setting's link"),
                Action::new("Esc", KeyCode::Esc, "back").hint(),
            ];
        }
        let mut all = match self.tab {
            INSTALLED => vec![
                Action::new("o", C('o'), "on or off").hint(),
                Action::new("Enter", KeyCode::Enter, "details").hint(),
                Action::new("c", C('c'), "settings").hint(),
                Action::new("d", C('d'), "remove").hint(),
                Action::new("A", C('A'), "its activity"),
                Action::new("y", C('y'), "copy its id"),
            ],
            DIRECTORY => vec![Action::new("Enter", KeyCode::Enter, "read and install").hint(), Action::new("r", C('r'), "load again").hint()],
            _ => vec![
                Action::new("f", C('f'), "all, http or problems").hint(),
                Action::new("n", C('n'), "older").hint(),
                Action::new("p", C('p'), "newer").hint(),
                Action::new("y", C('y'), "copy the lines"),
            ],
        };
        all.extend([
            Action::new("1", C('1'), "installed"),
            Action::new("2", C('2'), "directory").hint(),
            Action::new("3", C('3'), "activity").hint(),
            Action::new("i", C('i'), "add a folder or .kpkg").hint(),
        ]);
        all
    }

    fn count(&self) -> Option<usize> {
        self.loaded.then_some(self.items.len())
    }
}

#[cfg(test)]
#[path = "plugins_tests.rs"]
mod tests;
