//! Compose: the projects with their state, and one project's services, combined
//! logs, file, what Apply would do, and variables.
//!
//! The file and the variables are kept as the backend gave them (`raw`) for
//! what is sent back; only copies are cleaned for the screen. Nothing is
//! written before a yes: Apply, restore, saving variables, down and forget all
//! ask.

use std::collections::{BTreeMap, HashMap, HashSet};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde_json::{Value, json};

use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::tui::text::{clean, clean_lines};
use crate::tui::widgets::{self, Cell, Column, LogView, Row, Table, TextView, panel, put, tabs};
use crate::ui::bridge::secret_name;

const TABS: [&str; 5] = ["Services", "Logs", "File", "Plan", "Variables"];
const SERVICES: usize = 0;
const LOGS: usize = 1;
const FILE: usize = 2;
const PLAN: usize = 3;
const VARS: usize = 4;

/// The row of the services table that stands for the whole project. No
/// service can be named so.
const ALL: &str = "*";
/// Seconds between readings of the logs while they are shown.
const LOG_EVERY: u8 = 5;
/// Seconds an unanswered request holds the next one back.
const PATIENCE: u8 = 60;
/// Log lines kept for filtering again by service.
const KEPT_LOGS: usize = 2000;
/// Progress lines of an Apply kept and shown.
const KEPT_PROGRESS: usize = 200;
const NO_CLI: &str = "No docker CLI here (piri-lite): planning, applying, down and combined logs need docker with its compose plugin.";
const EDIT_LOST: &str = "The edit not applied yet is lost.";
const PROJECT_LABEL: &str = "com.docker.compose.project";
const ENV_LABEL: &str = "com.docker.compose.project.environment_file";

#[derive(Debug, Clone, Default)]
struct Service {
    /// As the backend gave it, for what is sent back.
    name: String,
    image: String,
    ports: String,
    depends: String,
    builds: bool,
}

#[derive(Debug, Clone, Default)]
struct Member {
    service: String,
    id: String,
    state: String,
}

impl Member {
    fn running(&self) -> bool {
        matches!(self.state.as_str(), "running" | "restarting")
    }
}

#[derive(Debug, Clone, Default)]
struct Project {
    name: String,
    dir: String,
    files: Vec<String>,
    services: Vec<Service>,
    members: Vec<Member>,
    error: String,
    notes: Vec<String>,
    by_name: bool,
}

impl Project {
    fn running(&self) -> usize {
        self.members.iter().filter(|m| m.running()).count()
    }

    fn members_of<'a>(&'a self, service: &'a str) -> impl Iterator<Item = &'a Member> {
        self.members.iter().filter(move |m| service == ALL || m.service == service)
    }

    /// The services of the file, then those only containers still have.
    fn service_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.services.iter().map(|s| s.name.clone()).collect();
        for m in &self.members {
            if !m.service.is_empty() && !names.contains(&m.service) {
                names.push(m.service.clone());
            }
        }
        names
    }
}

#[derive(Debug, Default)]
struct File {
    path: String,
    /// As read: what an edit starts from and what Apply sends back.
    text: String,
    hash: String,
    mtime: Value,
    restore: bool,
    error: String,
}

#[derive(Debug)]
struct Draft {
    text: String,
    /// The hash of the file the edit started from.
    base: String,
}

#[derive(Debug, Default)]
struct Step {
    service: String,
    act: String,
    what: Vec<String>,
    from: String,
    to: String,
}

#[derive(Debug, Default)]
struct Plan {
    steps: Vec<Step>,
    warnings: Vec<String>,
    /// The line Compose or the YAML reader points at, and what it says.
    error: Option<(Option<usize>, String)>,
    by_name: bool,
}

#[derive(Debug, Default)]
struct Variables {
    values: BTreeMap<String, String>,
    /// What the file uses: name, required, its default.
    used: Vec<(String, bool, bool)>,
    text: Option<String>,
}

#[derive(Debug, Default)]
struct Apply {
    running: bool,
    cancelling: bool,
    states: BTreeMap<String, String>,
    lines: Vec<String>,
    /// How it ended: what to say and in which tone.
    result: Vec<(Tone, String)>,
}

struct Open {
    name: String,
    tab: usize,
    services: Table,
    logs: LogView,
    lines: Vec<(String, String, String)>,
    /// Only this service's lines.
    only: Option<String>,
    logs_wait: u8,
    logs_since: u8,
    logs_loaded: bool,
    logs_error: String,
    file: Option<File>,
    draft: Option<Draft>,
    plan: Option<Plan>,
    /// The plan asked for and not yet answered, else the one held.
    seq: u64,
    planning: bool,
    plan_wanted: bool,
    edit_wanted: bool,
    vars: Option<Variables>,
    vars_error: String,
    saving_vars: bool,
    /// What was typed as its variables and is not saved: the editor opens on it.
    typed_vars: Option<String>,
    text: TextView,
    /// Scroll the file to the plan's error line at the next draw.
    jump: Option<usize>,
}

impl std::fmt::Debug for Open {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Open").field("name", &self.name).field("tab", &self.tab).finish_non_exhaustive()
    }
}

impl Open {
    fn new(name: String) -> Open {
        Open {
            name,
            tab: SERVICES,
            services: Table::new(vec![
                Column::new("", 1),
                Column::new("SERVICE", 10).grow(2),
                Column::new("STATE", 11),
                Column::new("IMAGE", 10).grow(4).optional(2),
                Column::new("PORTS", 8).grow(1).optional(3),
                Column::new("NEEDS", 8).grow(1).optional(4),
            ]),
            logs: LogView::new(),
            lines: Vec::new(),
            only: None,
            logs_wait: 0,
            logs_since: 0,
            logs_loaded: false,
            logs_error: String::new(),
            file: None,
            draft: None,
            plan: None,
            seq: 0,
            planning: false,
            plan_wanted: false,
            edit_wanted: false,
            vars: None,
            vars_error: String::new(),
            saving_vars: false,
            typed_vars: None,
            text: TextView::default(),
            jump: None,
        }
    }

    /// The draft, else the file as read.
    fn text_now(&self) -> Option<&str> {
        let file = self.file.as_ref().filter(|f| f.error.is_empty())?;
        Some(self.draft.as_ref().map_or(file.text.as_str(), |d| d.text.as_str()))
    }

    /// The file is no longer the one the draft was made from.
    fn conflict(&self) -> bool {
        matches!((&self.draft, &self.file), (Some(d), Some(f)) if f.error.is_empty() && d.base != f.hash)
    }
}

/// What a yes is about.
#[derive(Debug)]
enum Pending {
    Down(String),
    Forget(String),
    Apply(String),
    Restore(String),
    Discard(String),
    /// The Apply of this project.
    Cancel(String),
    /// The pulls of these images.
    CancelPulls(Vec<String>),
    Variables { name: String, vars: Value, text: String },
    Remove(Vec<String>),
    Run(Vec<String>),
}

#[derive(Debug)]
pub struct Compose {
    table: Table,
    projects: Vec<Project>,
    loaded: bool,
    error: String,
    /// Why the engine does not answer.
    stopped: Option<String>,
    open: Option<Open>,
    /// Edits not applied of projects not open now.
    drafts: HashMap<String, Draft>,
    inside: bool,
    wide: bool,
    visible: bool,
    /// Ticks a list request has gone unanswered; 0 when none is out.
    asking: u8,
    stale: bool,
    signature: String,
    env_files: HashMap<String, Vec<String>>,
    /// A project's action under way.
    busy: HashMap<String, &'static str>,
    failures: HashMap<String, String>,
    applies: HashMap<String, Apply>,
    /// Images asked for with Pull, and how far each is.
    pulls: HashMap<String, Option<u8>>,
    open_next: Option<String>,
    /// The dialog's tag and what it does on yes.
    pending: Option<(String, Pending)>,
    asked: u64,
    seq: u64,
    secrets: bool,
    /// Whether there is a docker CLI; asked when shown.
    has_cli: fn() -> bool,
    cli: bool,
    last_path: String,
    tab_spots: Vec<(Rect, usize)>,
    list_area: Rect,
}

impl Default for Compose {
    fn default() -> Compose {
        Compose {
            table: Table::new(vec![
                Column::new("", 1),
                Column::new("PROJECT", 12).grow(2),
                Column::new("STATE", 14),
                Column::new("SERVICES", 8).right().optional(2),
                Column::new("FOLDER", 12).grow(4).optional(3),
            ]),
            projects: Vec::new(),
            loaded: false,
            error: String::new(),
            stopped: None,
            open: None,
            drafts: HashMap::new(),
            inside: false,
            wide: false,
            visible: false,
            asking: 0,
            stale: false,
            signature: String::new(),
            env_files: HashMap::new(),
            busy: HashMap::new(),
            failures: HashMap::new(),
            applies: HashMap::new(),
            pulls: HashMap::new(),
            open_next: None,
            pending: None,
            asked: 0,
            seq: 0,
            secrets: false,
            has_cli: || crate::client::docker_cli().is_some(),
            cli: true,
            last_path: String::new(),
            tab_spots: Vec::new(),
            list_area: Rect::default(),
        }
    }
}

fn text_of(v: &Value) -> String {
    v.as_str().unwrap_or("").to_owned()
}

fn list_of(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

fn project(v: &Value) -> Project {
    let services = v["services"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| Service {
            name: text_of(&s["name"]),
            image: text_of(&s["image"]),
            ports: clean(&list_of(&s["ports"]).join(", ")),
            depends: clean(&list_of(&s["depends"]).join(", ")),
            builds: s["build"].as_str().is_some_and(|b| !b.is_empty()),
        })
        .collect();
    let members = v["containers"].as_array().into_iter().flatten().map(|c| Member { service: text_of(&c["service"]), id: text_of(&c["id"]), state: text_of(&c["state"]) }).collect();
    let mut notes: Vec<String> = [&v["warn"]["text"], &v["namewarn"]["text"], &v["namefolder"]["text"]].iter().filter_map(|n| n.as_str()).map(clean).collect();
    notes.dedup();
    Project {
        name: text_of(&v["name"]),
        dir: text_of(&v["dir"]),
        files: list_of(&v["files"]),
        services,
        members,
        error: v["error"].as_str().map(|e| clean_lines(e).join(" ")).unwrap_or_default(),
        notes,
        by_name: v["byname"] == true,
    }
}

/// An address with a password in it: scheme://user:password@host.
fn url_password(value: &str) -> bool {
    value.split_once("://").is_some_and(|(_, rest)| rest.split('/').next().is_some_and(|authority| authority.contains(':') && authority.contains('@')))
}

fn is_secret(name: &str, value: &str) -> bool {
    secret_name(name.trim().trim_matches(['"', '\''])) || url_password(value)
}

/// `${NAME}` or `$NAME` alone: it names a variable and holds nothing.
fn reference(value: &str) -> bool {
    let v = value.trim().trim_matches(['"', '\'']);
    let name = v.strip_prefix("${").and_then(|v| v.strip_suffix('}')).or_else(|| v.strip_prefix('$'));
    name.is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

fn mask(theme: &Theme) -> &'static str {
    theme.glyph("••••••••", "********")
}

/// Where a YAML line's comment starts: a `#` outside quotes, at the start or
/// after a space.
fn comment_at(s: &str) -> usize {
    let mut quote = None;
    let mut before = ' ';
    for (i, c) in s.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            // A quote opens only where a value can start.
            None if (c == '"' || c == '\'') && matches!(before, ' ' | ':' | '[' | '{' | ',' | '=' | '-') => quote = Some(c),
            None if c == '#' && before == ' ' => return i,
            None => {}
        }
        before = c;
    }
    s.len()
}

/// The key of a line's body and where its value starts: `key: value`, or
/// `KEY=value` as an item of an environment list.
fn split_key(body: &str, item: bool) -> Option<(&str, usize)> {
    let inner = body.strip_prefix(['"', '\'']).unwrap_or(body);
    let skipped = body.len() - inner.len();
    if item
        && let Some(eq) = inner.find('=')
        && !inner[..eq].contains([' ', ':'])
    {
        return Some((&body[skipped..skipped + eq], skipped + eq + 1));
    }
    let colon = body.match_indices(':').map(|(i, _)| i).find(|&i| body[i + 1..].is_empty() || body[i + 1..].starts_with([' ', '\t']))?;
    Some((&body[..colon], colon + 1))
}

/// The file as lines with their numbers and simple colours, secret values
/// covered unless asked for.
fn yaml_lines(text: &str, show: bool, bad: Option<usize>, theme: &Theme) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    // The indent of a secret whose value goes on over deeper lines.
    let mut block: Option<usize> = None;
    let digits = text.split('\n').count().to_string().len().max(3);
    for (n, raw) in clean_lines(text.strip_suffix('\n').unwrap_or(text)).into_iter().enumerate() {
        let number = n + 1;
        let at = bad == Some(number);
        let gutter = Span::styled(format!("{number:>digits$}{}", if at { '>' } else { ' ' }), theme.fg(if at { Tone::Err } else { Tone::Faint }));
        let trimmed = raw.trim_start();
        let indent = raw.len() - trimmed.len();
        let mut spans = vec![gutter];
        if block.is_some_and(|b| trimmed.is_empty() || indent > b) {
            spans.push(Span::raw(if trimmed.is_empty() { String::new() } else { format!("{}{}", " ".repeat(indent), mask(theme)) }));
        } else {
            block = None;
            let (body, comment) = trimmed.split_at(comment_at(trimmed));
            let body_end = body.trim_end().len();
            let (body, gap) = body.split_at(body_end);
            let (item, body) = match body.strip_prefix("- ") {
                Some(rest) => (true, rest),
                None => (false, body),
            };
            spans.push(Span::raw(" ".repeat(indent)));
            if item {
                spans.push(Span::styled("- ", theme.fg(Tone::Muted)));
            }
            match split_key(body, item) {
                Some((key, from)) => {
                    let (head, value) = body.split_at(from);
                    let (name, separator) = head.split_at(head.len() - 1);
                    spans.push(Span::styled(name.to_owned(), theme.fg(Tone::Accent)));
                    spans.push(Span::styled(separator.to_owned(), theme.fg(Tone::Muted)));
                    let value_text = value.trim();
                    let flow = value_text.starts_with(['{', '['])
                        && value_text.split(['{', '[', '}', ']', ',', ' ']).filter_map(|p| p.split_once([':', '='])).any(|(k, _)| secret_name(k.trim_matches(['"', '\''])));
                    let block_start = value_text.starts_with(['|', '>']);
                    let hide = !show && !value_text.is_empty() && !reference(value_text) && (flow || is_secret(key, value_text));
                    if hide && block_start {
                        block = Some(indent);
                        spans.push(Span::raw(value.to_owned()));
                    } else if hide {
                        let space = &value[..value.len() - value.trim_start().len()];
                        spans.push(Span::styled(format!("{space}{}", mask(theme)), theme.fg(Tone::Warn)));
                    } else {
                        let quoted = value_text.starts_with(['"', '\'']);
                        spans.push(Span::styled(value.to_owned(), if quoted { theme.fg(Tone::Ok) } else { Style::new() }));
                    }
                }
                None => {
                    let hide = !show && url_password(body);
                    spans.push(if hide { Span::styled(mask(theme), theme.fg(Tone::Warn)) } else { Span::raw(body.to_owned()) });
                }
            }
            // A comment may repeat the value it sits beside.
            let comment = if !show && !comment.is_empty() && comment.split([' ', '#']).filter_map(|w| w.split_once([':', '='])).any(|(k, v)| !v.is_empty() && is_secret(k, v)) {
                format!("# {}", mask(theme))
            } else {
                comment.to_owned()
            };
            spans.push(Span::raw(gap.to_owned()));
            spans.push(Span::styled(comment, theme.fg(Tone::Faint)));
        }
        let line = Line::from(spans);
        out.push(if at { line.style(theme.bold(Tone::Err)) } else { line });
    }
    out
}

/// `.env` text to names and values, as the window reads it.
fn parse_env(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let body = l.strip_prefix("export ").map_or(l, str::trim_start);
        let Some((name, value)) = body.split_once('=') else { continue };
        let (name, value) = (name.trim(), value.trim());
        let unquoted = ['"', '\''].iter().find_map(|&q| value.strip_prefix(q).and_then(|v| v.strip_suffix(q))).unwrap_or(value);
        if !name.is_empty() {
            out.insert(name.to_owned(), unquoted.to_owned());
        }
    }
    out
}

/// A line cut into rows: between words when it has one style, else where it
/// reaches the edge.
fn folded(line: &Line<'_>, width: u16) -> Vec<Line<'static>> {
    let segments: Vec<(String, Style)> = line.spans.iter().map(|s| (s.content.to_string(), line.style.patch(s.style))).collect();
    let cut = |segments: &[(String, Style)]| widgets::wrap(segments, width).into_iter().map(|row| Line::from(row.into_iter().map(|(t, s)| Span::styled(t, s)).collect::<Vec<_>>())).collect::<Vec<_>>();
    let [(text, style)] = segments.as_slice() else { return cut(&segments) };
    let mut rows = Vec::new();
    let mut row = String::new();
    for word in text.split(' ') {
        if !row.is_empty() && widgets::width(&row) + 1 + widgets::width(word) > width {
            rows.extend(cut(&[(std::mem::take(&mut row), *style)]));
        } else if !row.is_empty() {
            row.push(' ');
        }
        row.push_str(word);
    }
    rows.extend(cut(&[(row, *style)]));
    rows
}

/// Draws lines at the top of `area`, at most `max` rows; returns those used.
pub(super) fn draw_notes(area: Rect, buf: &mut Buffer, lines: &[Line<'_>], max: u16) -> u16 {
    let rows: Vec<_> = lines.iter().flat_map(|l| folded(l, area.width)).take(max as usize).collect();
    for (y, row) in (area.y..).zip(&rows) {
        widgets::put_line(buf, area.x, y, area.width, row);
    }
    rows.len() as u16
}

fn step_word(state: &str) -> String {
    match state {
        "pulling" => "pulling",
        "pulled" => "pulled",
        "building" | "built" => "building",
        "recreating" => "recreating",
        "creating" => "creating",
        "created" | "starting" => "starting",
        "started" => "started",
        "removing" => "removing",
        "removed" => "removed",
        other => return clean(other),
    }
    .to_owned()
}

fn changed_word(word: &str) -> &str {
    match word {
        "depends_on" => "depends on",
        "outside" => "the file changed outside Piri",
        "vars" => "a variable it uses changed",
        "pulled" => "a newer image",
        other => other,
    }
}

impl Compose {
    fn get(&self, name: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.name == name)
    }

    /// The project keys are about: the open one while in it, else the one
    /// under the cursor.
    fn target(&self) -> Option<String> {
        match &self.open {
            Some(o) if self.inside => Some(o.name.clone()),
            _ => self.table.current_id().map(str::to_owned),
        }
    }

    /// The service the cursor is on in the services tab; `ALL` elsewhere.
    fn service_target(&self) -> String {
        match &self.open {
            Some(o) if self.inside && o.tab == SERVICES => o.services.current_id().unwrap_or(ALL).to_owned(),
            _ => ALL.to_owned(),
        }
    }

    fn state_of(&self, p: &Project, theme: &Theme) -> (&'static str, String, Tone) {
        let (running, total) = (p.running(), p.members.len());
        let (mark, mut text, mut tone) = if total == 0 {
            (theme.glyph("○", "-"), "not created".to_owned(), Tone::Faint)
        } else if running == total {
            (theme.glyph("●", "*"), format!("{running}/{total} running"), Tone::Ok)
        } else if running > 0 {
            (theme.glyph("◐", "="), format!("{running}/{total} running"), Tone::Warn)
        } else {
            (theme.glyph("○", "-"), format!("0/{total} running"), Tone::Muted)
        };
        if let Some(what) = self.busy.get(&p.name) {
            (text, tone) = ((*what).to_owned(), Tone::Warn);
        }
        if self.applies.get(&p.name).is_some_and(|a| a.running) {
            (text, tone) = ("applying".to_owned(), Tone::Warn);
        }
        if !p.error.is_empty() {
            return (theme.glyph("✗", "x"), text, Tone::Err);
        }
        (mark, text, tone)
    }

    fn redraw(&mut self, theme: &Theme) {
        let rows = self
            .projects
            .iter()
            .map(|p| {
                let (mark, state, tone) = self.state_of(p, theme);
                let services = p.service_names().len();
                Row {
                    id: p.name.clone(),
                    group: String::new(),
                    search: String::new(),
                    cells: vec![Cell::new(mark).tone(tone), Cell::clean(&p.name), Cell::new(state).tone(tone), Cell::new(services.to_string()).number(services as f64), Cell::clean(&p.dir).tone(Tone::Muted)],
                }
            })
            .collect();
        self.table.set_rows(rows);
        self.redraw_services(theme);
    }

    fn redraw_services(&mut self, theme: &Theme) {
        let Some(name) = self.open.as_ref().map(|o| o.name.clone()) else { return };
        let Some(p) = self.projects.iter().find(|p| p.name == name) else { return };
        let apply = self.applies.get(&name).filter(|a| a.running);
        let row = |id: &str, label: Cell, s: Option<&Service>| {
            let (running, total) = (p.members_of(id).filter(|m| m.running()).count(), p.members_of(id).count());
            let (mut state, mut tone, mark) = if total == 0 {
                ("not created".to_owned(), Tone::Faint, theme.glyph("○", "-"))
            } else if running == total {
                (format!("{running}/{total} running"), Tone::Ok, theme.glyph("●", "*"))
            } else {
                (format!("{running}/{total} running"), if running > 0 { Tone::Warn } else { Tone::Muted }, theme.glyph(if running > 0 { "◐" } else { "○" }, if running > 0 { "=" } else { "-" }))
            };
            if let Some(step) = apply.and_then(|a| a.states.get(id)) {
                (state, tone) = (step_word(step), Tone::Warn);
            }
            if let Some(pull) = s.and_then(|s| self.pulls.get(&s.image)) {
                (state, tone) = (pull.map_or_else(|| "pulling".to_owned(), |pct| format!("pulling {pct}%")), Tone::Warn);
            }
            let image = s.map(|s| if s.builds && s.image.is_empty() { "(built here)".to_owned() } else { clean(&s.image) }).unwrap_or_default();
            Row {
                id: id.to_owned(),
                group: String::new(),
                search: String::new(),
                cells: vec![
                    Cell::new(mark).tone(tone),
                    label,
                    Cell::new(state).tone(tone),
                    Cell::new(image).tone(Tone::Muted),
                    Cell::new(s.map(|s| s.ports.clone()).unwrap_or_default()),
                    Cell::new(s.map(|s| s.depends.clone()).unwrap_or_default()).tone(Tone::Muted),
                ],
            }
        };
        let mut rows = vec![row(ALL, Cell::new("all services").tone(Tone::Light), None)];
        rows.extend(p.service_names().iter().map(|n| row(n, Cell::clean(n), p.services.iter().find(|s| &s.name == n))));
        if let Some(o) = &mut self.open {
            o.services.set_rows(rows);
        }
    }

    fn ask_list(&mut self, ctx: &mut Ctx) {
        self.asking = 1;
        self.stale = false;
        ctx.send("composeprojects", Value::Null);
    }

    fn open_project(&mut self, name: String, ctx: &mut Ctx) {
        if self.open.as_ref().is_some_and(|o| o.name == name) {
            return;
        }
        ctx.send("composefile", json!({"name": name}));
        ctx.send("composevars", json!({"name": name}));
        self.close();
        let mut open = Open::new(name);
        open.draft = self.drafts.remove(&open.name);
        self.open = Some(open);
        self.redraw_services(&ctx.theme);
    }

    /// Leaves the open project; an edit not applied is kept for it.
    fn close(&mut self) {
        if let Some(o) = self.open.take()
            && let Some(draft) = o.draft
        {
            self.drafts.insert(o.name, draft);
        }
        self.inside = false;
    }

    fn select_tab(&mut self, tab: usize, ctx: &mut Ctx) {
        let cli = self.cli;
        let Some(o) = &mut self.open else { return };
        if o.tab != tab {
            o.tab = tab;
            o.text.top();
            o.text.wrap = tab != FILE;
        }
        let broken = self.projects.iter().any(|p| p.name == o.name && !p.error.is_empty());
        match tab {
            FILE if broken && o.plan.is_none() && !o.planning => self.ask_plan(ctx),
            LOGS if cli && !o.logs_loaded && o.logs_wait == 0 => Self::ask_logs(o, ctx),
            PLAN if o.plan.is_none() && !o.planning => self.ask_plan(ctx),
            _ => {}
        }
    }

    fn ask_logs(o: &mut Open, ctx: &mut Ctx) {
        o.logs_wait = 1;
        o.logs_since = 0;
        ctx.send("composelogs", json!({"name": o.name}));
    }

    /// Asks what Apply would do with the draft, or with the file as it is.
    fn ask_plan(&mut self, ctx: &mut Ctx) {
        let cli = self.cli;
        let Some(o) = &mut self.open else { return };
        o.plan = None;
        o.planning = false;
        o.plan_wanted = false;
        if !cli {
            return;
        }
        let Some(text) = o.text_now().map(str::to_owned) else {
            o.plan_wanted = true;
            return;
        };
        self.seq += 1;
        o.seq = self.seq;
        o.planning = true;
        ctx.send("composeplan", json!({"name": o.name, "value": {"text": text, "seq": o.seq}}));
    }

    /// Asks yes or no and remembers what for: a yes to another dialog does
    /// nothing here.
    fn confirm(&mut self, what: Pending, title: String, body: Vec<String>, ctx: &mut Ctx) {
        self.asked += 1;
        let tag = format!("compose-{}", self.asked);
        ctx.confirm(tag.clone(), title, body);
        self.pending = Some((tag, what));
    }

    fn need_cli(&self, ctx: &mut Ctx) -> bool {
        if !self.cli {
            ctx.toast(ToastKind::Error, NO_CLI);
        }
        !self.cli
    }

    fn containers(&self, project: &Project, service: &str, action: &str, ctx: &mut Ctx) {
        let ids: Vec<&str> = project
            .members_of(service)
            .filter(|m| match action {
                "start" => !m.running() && m.state != "paused",
                "stop" => m.running() || m.state == "paused",
                _ => true,
            })
            .map(|m| m.id.as_str())
            .collect();
        if ids.is_empty() {
            ctx.toast(ToastKind::Info, format!("Nothing to {action}"));
        }
        for id in ids {
            ctx.send("container", json!({"action": action, "id": id}));
        }
    }

    /// Start, stop, restart: the project's through Compose, a service's on its
    /// containers.
    fn power(&mut self, action: &'static str, ctx: &mut Ctx) {
        let Some(p) = self.target().and_then(|n| self.get(&n).cloned()) else { return };
        let service = self.service_target();
        if service != ALL || !self.cli {
            return self.containers(&p, &service, action, ctx);
        }
        if p.members.is_empty() {
            return ctx.toast(ToastKind::Info, format!("{} has no containers yet: u creates them", clean(&p.name)));
        }
        let doing = match action {
            "start" => "starting",
            "stop" => "stopping",
            _ => "restarting",
        };
        self.busy.insert(p.name.clone(), doing);
        self.failures.remove(&p.name);
        ctx.send("composeaction", json!({"name": p.name, "value": {"action": action}}));
        self.redraw(&ctx.theme);
    }

    /// `docker compose` for one service, through `piri` so it reaches this
    /// engine. None, said why, when it would not run the project as Piri does.
    fn compose_argv(&self, p: &Project, service: &str, ctx: &mut Ctx) -> Option<Vec<String>> {
        let no = |ctx: &mut Ctx, why: &str| {
            ctx.toast(ToastKind::Error, why);
            None
        };
        if p.name.starts_with('-') || service.starts_with('-') {
            return no(ctx, "A name starting with - cannot be given to docker compose");
        }
        if p.files.is_empty() || p.dir.is_empty() {
            return no(ctx, "Made without a compose file: there is nothing to bring up");
        }
        let Some(vars) = self.open.as_ref().filter(|o| o.name == p.name).and_then(|o| o.vars.as_ref()) else {
            return no(ctx, "Still reading the project's variables: try again");
        };
        if !vars.values.is_empty() {
            return no(ctx, "This project has Piri variables, which one service's up would not see: use u on all services");
        }
        let exe = std::env::current_exe().map_or_else(|_| "piri".to_owned(), |p| p.to_string_lossy().into_owned());
        let mut argv = vec![exe, "compose".to_owned(), "-p".to_owned(), p.name.clone(), "--project-directory".to_owned(), p.dir.clone()];
        for f in &p.files {
            argv.extend(["-f".to_owned(), f.clone()]);
        }
        for f in self.env_files.get(&p.name).into_iter().flatten() {
            argv.extend(["--env-file".to_owned(), f.clone()]);
        }
        argv.extend(["up".to_owned(), "-d".to_owned(), service.to_owned()]);
        Some(argv)
    }

    fn up(&mut self, ctx: &mut Ctx) {
        let Some(p) = self.target().and_then(|n| self.get(&n).cloned()) else { return };
        let service = self.service_target();
        if self.need_cli(ctx) {
            return;
        }
        if service != ALL {
            if let Some(argv) = self.compose_argv(&p, &service, ctx) {
                let body = vec![
                    format!("Runs docker compose up -d {} from {}.", clean(&service), clean(&p.dir)),
                    "If its settings changed, its container is recreated and data written inside it is lost.".to_owned(),
                ];
                self.confirm(Pending::Run(argv), format!("Bring up {}?", clean(&service)), body, ctx);
            }
            return;
        }
        // The whole project goes through the plan: what will change is seen
        // before it is done.
        self.open_project(p.name, ctx);
        self.inside = true;
        let asked = self.open.as_ref().is_some_and(|o| o.plan.is_some() || o.planning);
        if let Some(o) = &mut self.open {
            o.tab = PLAN;
            o.text.top();
            o.text.wrap = true;
        }
        if !asked {
            self.ask_plan(ctx);
        }
    }

    fn down(&mut self, ctx: &mut Ctx) {
        let Some(p) = self.target().and_then(|n| self.get(&n).cloned()) else { return };
        let service = self.service_target();
        if service != ALL {
            let ids: Vec<String> = p.members_of(&service).map(|m| m.id.clone()).collect();
            if ids.is_empty() {
                return ctx.toast(ToastKind::Info, "Nothing to remove");
            }
            let body = vec![format!("Removes {} container(s) of {}, running ones too.", ids.len(), clean(&service)), "Their logs and what was written inside them are lost. Volumes stay.".to_owned()];
            return self.confirm(Pending::Remove(ids), format!("Remove {}?", clean(&service)), body, ctx);
        }
        if self.need_cli(ctx) {
            return;
        }
        let mut body = vec![
            format!("Removes its {} container(s) and its network.", p.members.len()),
            "Their logs and what was written inside them are lost.".to_owned(),
            "Volumes and the compose file stay. The variables saved for it are deleted.".to_owned(),
        ];
        body.extend(self.edited(&p.name).then(|| EDIT_LOST.to_owned()));
        self.confirm(Pending::Down(p.name.clone()), format!("Down {}?", clean(&p.name)), body, ctx);
    }

    /// Whether it has an edit that no Apply has written.
    fn edited(&self, name: &str) -> bool {
        self.drafts.contains_key(name) || self.open.as_ref().is_some_and(|o| o.name == name && o.draft.is_some())
    }

    fn forget(&mut self, ctx: &mut Ctx) {
        let Some(p) = self.target().and_then(|n| self.get(&n)) else { return };
        if !p.members.is_empty() {
            return ctx.toast(ToastKind::Info, "It still has containers: d takes it down");
        }
        let (name, file) = (p.name.clone(), p.files.first().map(|f| clean(f)).unwrap_or_default());
        let mut body = vec!["Takes it off the list and deletes the variables saved for it.".to_owned(), format!("The file stays: {file}")];
        body.extend(self.edited(&name).then(|| EDIT_LOST.to_owned()));
        self.confirm(Pending::Forget(name.clone()), format!("Forget {}?", clean(&name)), body, ctx);
    }

    /// Pulls each service's image with the engine: Compose resolved the names,
    /// with the project's variables, and no docker CLI is needed.
    fn pull(&mut self, ctx: &mut Ctx) {
        let Some(p) = self.target().and_then(|n| self.get(&n).cloned()) else { return };
        let service = self.service_target();
        let mut images: Vec<&str> = p
            .services
            .iter()
            .filter(|s| service == ALL || s.name == service)
            .filter(|s| !s.builds && !s.image.is_empty() && !s.image.contains('$') && !s.image.starts_with('-'))
            .map(|s| s.image.as_str())
            .collect();
        images.sort_unstable();
        images.dedup();
        if images.is_empty() {
            return ctx.toast(ToastKind::Info, "No image to pull: built here, or its name is not known");
        }
        for image in &images {
            self.pulls.insert((*image).to_owned(), None);
            ctx.send("pull", json!({"name": image}));
        }
        ctx.toast(ToastKind::Info, format!("Pulling {}", clean(&images.join(", "))));
        self.redraw_services(&ctx.theme);
    }

    fn ask_path(&mut self, ctx: &mut Ctx) {
        ctx.prompt("compose-open", "Open a compose file", vec![Field::new("Path to the file on this server", self.last_path.clone())]);
    }

    fn edit(&mut self, ctx: &mut Ctx) {
        let Some(o) = &mut self.open else { return };
        if self.applies.get(&o.name).is_some_and(|a| a.running) {
            return ctx.toast(ToastKind::Info, "Wait for the Apply to finish, or c cancels it");
        }
        match (&o.file, o.text_now()) {
            (Some(_), Some(text)) => ctx.edit(format!("file:{}", o.name), text.to_owned(), ".yaml"),
            (Some(f), None) => ctx.toast(ToastKind::Error, f.error.clone()),
            _ => o.edit_wanted = true,
        }
    }

    fn edit_vars(&mut self, ctx: &mut Ctx) {
        let Some(o) = &self.open else { return };
        let Some(v) = &o.vars else { return ctx.toast(ToastKind::Info, "Still reading the variables") };
        let mut text = o.typed_vars.clone().or_else(|| v.text.clone()).unwrap_or_else(|| v.values.iter().map(|(k, v)| format!("{k}={v}\n")).collect());
        if text.trim().is_empty() {
            text = "# One NAME=value per line. Lines starting with # are comments.\n".to_owned();
            text.extend(v.used.iter().map(|(n, ..)| format!("# {}=\n", clean(n))));
        }
        ctx.edit(format!("vars:{}", o.name), text, ".env");
    }

    /// Why Apply cannot run now, else the question before it.
    fn apply(&mut self, ctx: &mut Ctx) {
        if self.need_cli(ctx) {
            return;
        }
        let Some(o) = &self.open else { return };
        let no = if self.applies.get(&o.name).is_some_and(|a| a.running) {
            "Already applying"
        } else if o.conflict() {
            "The file changed outside this screen: K keeps your edit, X discards it"
        } else if o.text_now().is_none() {
            "The file is not read yet"
        } else if o.planning || o.plan.is_none() {
            "Wait for the plan"
        } else if o.plan.as_ref().is_some_and(|p| p.by_name) || self.get(&o.name).is_some_and(|p| p.by_name) {
            "Piri cannot check this file's variables: apply it from a terminal"
        } else if o.plan.as_ref().is_some_and(|p| p.error.is_some()) {
            "Fix the error first (e edits)"
        } else {
            ""
        };
        if !no.is_empty() {
            return ctx.toast(ToastKind::Info, no);
        }
        let (Some(file), Some(plan)) = (&o.file, &o.plan) else { return };
        let writes = o.draft.is_some();
        let mut body = vec![
            if writes { format!("Writes {}", clean(&file.path)) } else { "The file is not changed.".to_owned() },
            "Runs docker compose up -d --remove-orphans.".to_owned(),
        ];
        let named = |act: &str| plan.steps.iter().filter(|s| s.act == act).map(|s| clean(&s.service)).collect::<Vec<_>>().join(", ");
        for (act, word) in [("add", "Add"), ("chg", "Recreate"), ("start", "Start"), ("rm", "Remove")] {
            let names = named(act);
            if !names.is_empty() {
                body.push(format!("{word}: {names}"));
            }
        }
        if plan.steps.iter().any(|s| s.act == "chg" || s.act == "rm") {
            body.push("Data written inside recreated or removed containers is lost.".to_owned());
        }
        if plan.steps.iter().all(|s| s.act == "same") {
            body.push("No change is expected.".to_owned());
        }
        let name = o.name.clone();
        self.confirm(Pending::Apply(name.clone()), format!("Apply {}?", clean(&name)), body, ctx);
    }

    fn start_apply(&mut self, name: &str, ctx: &mut Ctx) {
        let Some(o) = self.open.as_ref().filter(|o| o.name == name) else { return };
        if o.plan.is_none() {
            return ctx.toast(ToastKind::Info, "The file changed meanwhile: look at the plan again");
        }
        let (Some(file), Some(text)) = (&o.file, o.text_now()) else { return };
        let base = o.draft.as_ref().map_or(file.hash.as_str(), |d| d.base.as_str());
        ctx.send("composeapply", json!({"name": name, "value": {"text": text, "base": base, "mtime": file.mtime}}));
        self.applies.insert(name.to_owned(), Apply { running: true, ..Apply::default() });
        self.redraw(&ctx.theme);
    }

    fn rebuild_logs(o: &mut Open, names: &[String], theme: &Theme) {
        o.logs.clear();
        for i in 0..o.lines.len() {
            Self::push_log(o, i, names, theme);
        }
    }

    fn push_log(o: &mut Open, i: usize, names: &[String], theme: &Theme) {
        let (svc, t, text) = &o.lines[i];
        if o.only.as_ref().is_some_and(|only| only != svc) {
            return;
        }
        const COLOURS: [u8; 5] = [36, 33, 32, 35, 34];
        let colour = COLOURS[names.iter().position(|n| n == svc).unwrap_or(0) % COLOURS.len()];
        let width = names.iter().map(|n| n.chars().count()).max().unwrap_or(0).min(16);
        let time: String = t.chars().skip(11).take(8).collect();
        let line = format!("\x1b[0m\x1b[{colour}m{:<width$}\x1b[0m {} {}\n", clean(svc), clean(&time), text.replace('\n', " "));
        o.logs.push(false, &line, theme);
    }

    /// One answer of the last lines: those not seen yet are added, so a search
    /// and the place scrolled to stay.
    fn take_logs(o: &mut Open, event: &Value, names: &[String], theme: &Theme) {
        o.logs_wait = 0;
        o.logs_error = event["error"].as_str().map(|e| clean_lines(e).join(" ")).unwrap_or_default();
        let last = o.lines.last().map(|l| l.1.clone()).unwrap_or_default();
        let seen: HashSet<(String, String, String)> = o.lines.iter().cloned().collect();
        let new: Vec<(String, String, String)> = event["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|l| (text_of(&l["svc"]), text_of(&l["t"]), text_of(&l["text"])))
            .filter(|l| !o.logs_loaded || (l.1 >= last && !seen.contains(l)))
            .collect();
        if event["lines"].is_array() {
            o.logs_loaded = true;
        }
        for line in new {
            o.lines.push(line);
            Self::push_log(o, o.lines.len() - 1, names, theme);
        }
        let extra = o.lines.len().saturating_sub(KEPT_LOGS);
        o.lines.drain(..extra);
    }

    fn next_service_filter(&mut self, theme: &Theme) {
        let Some(name) = self.open.as_ref().map(|o| o.name.clone()) else { return };
        let names = self.get(&name).map(Project::service_names).unwrap_or_default();
        let Some(o) = &mut self.open else { return };
        let next = match &o.only {
            None => names.first(),
            Some(now) => names.iter().position(|n| n == now).and_then(|i| names.get(i + 1)),
        };
        o.only = next.cloned();
        Self::rebuild_logs(o, &names, theme);
    }

    /// The keys of one tab; true when used.
    fn tab_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let theme = ctx.theme;
        let Some(o) = &mut self.open else { return false };
        match o.tab {
            SERVICES => {
                if key.code == KeyCode::Char('l') {
                    let service = self.service_target();
                    let names = self.target().and_then(|n| self.get(&n)).map(Project::service_names).unwrap_or_default();
                    self.select_tab(LOGS, ctx);
                    if let Some(o) = &mut self.open {
                        o.only = (service != ALL).then_some(service);
                        Self::rebuild_logs(o, &names, &theme);
                    }
                    return true;
                }
                // Marking has no use here: space and a are left alone.
                !matches!(key.code, KeyCode::Char(' ' | 'a')) && o.services.key(key)
            }
            LOGS => {
                if o.logs.typing() {
                    return o.logs.key(key);
                }
                match key.code {
                    KeyCode::Char('v') => self.next_service_filter(&theme),
                    KeyCode::Char('R') if self.cli => Self::ask_logs(o, ctx),
                    KeyCode::Char('y') => ctx.copy(o.logs.text()),
                    _ => return o.logs.key(key),
                }
                true
            }
            FILE => {
                match key.code {
                    KeyCode::Char('y') => {
                        if let Some(text) = o.text_now() {
                            // As shown: hidden values are not copied.
                            let lines = yaml_lines(text, self.secrets, None, &theme);
                            let shown: Vec<String> = lines.iter().map(|l| l.spans.iter().skip(1).map(|s| s.content.as_ref()).collect()).collect();
                            ctx.copy(if self.secrets { text.to_owned() } else { shown.join("\n") });
                        }
                    }
                    _ => return o.text.key(key),
                }
                true
            }
            PLAN => {
                if key.code == KeyCode::Char('a') {
                    self.apply(ctx);
                    return true;
                }
                o.text.key(key)
            }
            VARS => {
                if key.code == KeyCode::Char('e') {
                    self.edit_vars(ctx);
                    return true;
                }
                o.text.key(key)
            }
            _ => false,
        }
    }

    fn detail_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if self.tab_key(key, ctx) {
            return true;
        }
        let Some(o) = &mut self.open else {
            self.inside = false;
            return false;
        };
        let (tab, name) = (o.tab, o.name.clone());
        match key.code {
            KeyCode::Esc => self.inside = false,
            KeyCode::Tab => self.select_tab((tab + 1) % TABS.len(), ctx),
            KeyCode::BackTab => self.select_tab((tab + TABS.len() - 1) % TABS.len(), ctx),
            KeyCode::Char(c @ '1'..='5') => self.select_tab(c as usize - '1' as usize, ctx),
            KeyCode::Char('x') => self.secrets = !self.secrets,
            KeyCode::Char('e') => {
                self.select_tab(FILE, ctx);
                self.edit(ctx);
            }
            KeyCode::Char('c') => {
                if self.applies.get(&name).is_some_and(|a| a.running) {
                    let body = vec!["What it has changed so far stays changed, the rest is not done.".to_owned()];
                    self.confirm(Pending::Cancel(name.clone()), format!("Stop the Apply of {}?", clean(&name)), body, ctx);
                } else if self.pulls.is_empty() {
                    ctx.toast(ToastKind::Info, "Nothing to cancel");
                } else {
                    let mut images: Vec<String> = self.pulls.keys().cloned().collect();
                    images.sort_unstable();
                    let body = images.iter().map(|i| clean(i)).collect();
                    self.confirm(Pending::CancelPulls(images), "Stop these pulls?".to_owned(), body, ctx);
                }
            }
            KeyCode::Char('X') if o.draft.is_some() => {
                let body = vec!["The text you edited is lost. The file is not touched.".to_owned()];
                self.confirm(Pending::Discard(name), "Discard your edit?".to_owned(), body, ctx);
            }
            // Keep the edit although the file changed under it.
            KeyCode::Char('K') if o.conflict() => {
                if let (Some(d), Some(f)) = (&mut o.draft, &o.file) {
                    d.base = f.hash.clone();
                }
                self.ask_plan(ctx);
            }
            KeyCode::Char('z') => match o.file.as_ref().filter(|f| f.restore) {
                Some(f) => {
                    let mut body = vec![format!("Writes {}", clean(&f.path)), "It gets the text it had before Piri's last save.".to_owned()];
                    if o.draft.is_some() {
                        body.push(EDIT_LOST.to_owned());
                    }
                    self.confirm(Pending::Restore(name), "Put the previous file back?".to_owned(), body, ctx);
                }
                None => ctx.toast(ToastKind::Info, "Nothing to put back"),
            },
            _ => return false,
        }
        true
    }

    /// The actions on a project or a service, the same from the list and the
    /// detail.
    fn action_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        match key.code {
            KeyCode::Char('u') => self.up(ctx),
            KeyCode::Char('s') => self.power("start", ctx),
            KeyCode::Char('S') => self.power("stop", ctx),
            KeyCode::Char('r') => self.power("restart", ctx),
            KeyCode::Char('d') => self.down(ctx),
            KeyCode::Char('p') => self.pull(ctx),
            KeyCode::Char('n') => self.ask_path(ctx),
            KeyCode::Char('F') => self.forget(ctx),
            _ => return false,
        }
        true
    }

    fn composefile(&mut self, event: &Value, ctx: &mut Ctx) {
        let name = event["name"].as_str().unwrap_or("");
        let applying = self.applies.get(name).is_some_and(|a| a.running);
        let visible = self.visible;
        let Some(o) = self.open.as_mut().filter(|o| o.name == name) else { return };
        if applying {
            return;
        }
        let old = o.file.take();
        let file = File {
            path: text_of(&event["path"]),
            text: text_of(&event["text"]),
            hash: text_of(&event["hash"]),
            mtime: event["mtime"].clone(),
            restore: event["restore"] == true,
            error: event["error"].as_str().map(|e| clean_lines(e).join(" ")).unwrap_or_default(),
        };
        let changed = old.as_ref().is_none_or(|f| f.hash != file.hash);
        o.file = Some(file);
        if changed {
            o.plan = None;
            o.planning = false;
        }
        let wanted = o.plan_wanted || (changed && o.tab == PLAN);
        let edit = std::mem::take(&mut o.edit_wanted) && visible;
        if wanted && o.text_now().is_some() {
            self.ask_plan(ctx);
        }
        if edit {
            self.edit(ctx);
        }
    }

    fn composeplan(&mut self, event: &Value) {
        let Some(o) = &mut self.open else { return };
        if event["name"].as_str() != Some(o.name.as_str()) || event["seq"].as_u64() != Some(o.seq) || !o.planning {
            return;
        }
        o.planning = false;
        let steps = event["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| Step { service: text_of(&s["n"]), act: text_of(&s["act"]), what: list_of(&s["what"]), from: text_of(&s["from"]), to: text_of(&s["to"]) })
            .collect();
        let error = event.get("error").filter(|e| !e.is_null()).map(|e| (e["line"].as_u64().map(|l| l as usize), clean_lines(e["text"].as_str().unwrap_or("")).join(" ")));
        o.jump = error.as_ref().and_then(|e| e.0);
        o.plan = Some(Plan {
            steps,
            warnings: [&event["warn"]["text"], &event["namewarn"]["text"]].iter().filter_map(|n| n.as_str()).map(clean).collect(),
            error,
            by_name: event["byname"] == true,
        });
    }

    fn composeapply(&mut self, event: &Value, ctx: &mut Ctx) {
        let name = event["name"].as_str().unwrap_or("").to_owned();
        let Some(apply) = self.applies.get_mut(&name).filter(|a| a.running) else { return };
        if event["done"] != true {
            if let Some(state) = event["state"].as_str() {
                for svc in list_of(&event["svc"]) {
                    apply.states.insert(svc, state.to_owned());
                }
            } else if let Some(line) = event["line"].as_str() {
                apply.lines.push(clean(line));
                let extra = apply.lines.len().saturating_sub(KEPT_PROGRESS);
                apply.lines.drain(..extra);
            }
            self.redraw(&ctx.theme);
            return;
        }
        apply.running = false;
        let shown = clean(&name);
        let error = event["error"].as_str().map(|e| clean_lines(e).join(" ")).unwrap_or_default();
        let (ok, saved) = (event["ok"] == true, event["saved"] == true);
        let failed: Vec<String> = event["failed"].as_array().into_iter().flatten().map(|f| format!("{}: {}", clean(f["svc"].as_str().unwrap_or("")), clean(f["status"].as_str().unwrap_or("")))).collect();
        let result = if ok && !failed.is_empty() {
            let mut lines = vec![(Tone::Err, format!("Applied {shown}, but some services stopped right after:"))];
            lines.extend(failed.iter().map(|f| (Tone::Err, format!("  {f}"))));
            ctx.toast(ToastKind::Error, format!("Applied {shown}, but {} stopped", failed.join("; ")));
            lines
        } else if ok {
            ctx.toast(ToastKind::Ok, format!("Applied {shown}"));
            vec![(Tone::Ok, "Applied.".to_owned())]
        } else if event["cancelled"] == true {
            let changed: Vec<String> = list_of(&event["changed"]).iter().map(|c| clean(c)).collect();
            let text = if changed.is_empty() { "Apply cancelled. No service was changed.".to_owned() } else { format!("Apply cancelled. Already changed: {}", changed.join(", ")) };
            ctx.toast(ToastKind::Info, text.clone());
            vec![(Tone::Warn, text)]
        } else {
            let head = if event["conflict"] == true {
                "Nothing written: the file changed outside this screen."
            } else if saved {
                "The file is saved, but not applied (a apply again, z put it back):"
            } else {
                "Not applied, nothing written:"
            };
            ctx.toast(ToastKind::Error, format!("Couldn't apply {shown}: {error}"));
            vec![(Tone::Err, head.to_owned()), (Tone::Err, error)]
        };
        apply.result = result;
        if let Some(o) = self.open.as_mut().filter(|o| o.name == name) {
            // Saved, whatever `up` did next: the file is the draft now.
            if (ok || saved)
                && let (Some(d), Some(f)) = (o.draft.take(), o.file.as_mut())
            {
                f.text = d.text;
                f.hash = text_of(&event["hash"]);
            }
            o.plan = None;
            o.planning = false;
            ctx.send("composefile", json!({"name": name}));
        }
        if self.visible {
            self.ask_list(ctx);
        }
        self.redraw(&ctx.theme);
    }

    fn composevars(&mut self, event: &Value, ctx: &mut Ctx) {
        let Some(o) = self.open.as_mut().filter(|o| event["name"].as_str() == Some(o.name.as_str())) else { return };
        let saving = std::mem::take(&mut o.saving_vars);
        o.vars_error = event["error"].as_str().map(|e| clean_lines(e).join(" ")).unwrap_or_default();
        if !o.vars_error.is_empty() {
            if saving {
                ctx.toast(ToastKind::Error, o.vars_error.clone());
            }
            return;
        }
        o.vars = Some(Variables {
            values: event["vars"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), text_of(v))).collect(),
            used: event["names"].as_array().into_iter().flatten().map(|n| (text_of(&n["name"]), n["required"] == true, n["default"] == true)).collect(),
            text: event["text"].as_str().map(str::to_owned),
        });
        if saving {
            o.typed_vars = None;
            ctx.toast(ToastKind::Ok, "Variables saved");
            // They change what up would do.
            o.plan = None;
            o.planning = false;
            if o.tab == PLAN {
                self.ask_plan(ctx);
            }
        }
    }

    fn lists(&mut self, event: &Value) {
        let mut states: HashMap<&str, &str> = HashMap::new();
        let mut signature: Vec<String> = Vec::new();
        let mut env_files = HashMap::new();
        for c in event["containers"].as_array().into_iter().flatten() {
            let Some(project) = c["Labels"][PROJECT_LABEL].as_str() else { continue };
            let (id, state) = (c["Id"].as_str().unwrap_or(""), c["State"].as_str().unwrap_or(""));
            states.insert(id, state);
            signature.push(format!("{project}/{id}/{state}"));
            if let Some(files) = c["Labels"][ENV_LABEL].as_str().filter(|f| !f.is_empty()) {
                env_files.insert(project.to_owned(), files.split(',').map(str::to_owned).collect());
            }
        }
        for p in &mut self.projects {
            for m in &mut p.members {
                if let Some(state) = states.get(m.id.as_str()) {
                    (*state).clone_into(&mut m.state);
                }
            }
        }
        signature.sort();
        let signature = signature.join(" ");
        if signature != self.signature {
            self.signature = signature;
            self.stale = self.loaded;
        }
        self.env_files = env_files;
    }

    fn service_lines(&self, o: &Open, theme: &Theme) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        if let Some(p) = self.get(&o.name) {
            if !p.error.is_empty() {
                lines.push(Line::styled(p.error.clone(), theme.fg(Tone::Err)));
            }
            lines.extend(p.notes.iter().map(|n| Line::styled(n.clone(), theme.fg(Tone::Warn))));
        }
        if let Some(f) = self.failures.get(&o.name) {
            lines.push(Line::styled(f.clone(), theme.fg(Tone::Err)));
        }
        lines
    }

    fn plan_lines(&self, o: &Open, theme: &Theme) -> Vec<Line<'static>> {
        let muted = |t: &str| Line::styled(t.to_owned(), theme.fg(Tone::Muted));
        let mut lines = Vec::new();
        if o.conflict() {
            lines.push(Line::styled("The file changed outside this screen. K keeps your edit, X discards it.", theme.bold(Tone::Warn)));
        }
        if let Some(apply) = self.applies.get(&o.name) {
            if apply.running {
                let what = if apply.cancelling { "Cancelling…" } else { "Applying… (c cancels)" };
                lines.push(Line::styled(what, theme.bold(Tone::Warn)));
                lines.extend(apply.states.iter().map(|(s, state)| Line::from(vec![Span::raw(format!("  {:<20} ", clean(s))), Span::styled(step_word(state), theme.fg(if state == "started" { Tone::Ok } else { Tone::Warn }))])));
            }
            lines.extend(apply.result.iter().map(|(tone, text)| Line::styled(text.clone(), theme.fg(*tone))));
            let tail = apply.lines.len().saturating_sub(if apply.running { 12 } else { 6 });
            lines.extend(apply.lines[tail..].iter().map(|l| muted(l)));
            if apply.running {
                return lines;
            }
            lines.push(Line::default());
        }
        if !self.cli {
            lines.push(Line::styled(NO_CLI, theme.fg(Tone::Warn)));
            return lines;
        }
        if let Some(f) = o.file.as_ref().filter(|f| !f.error.is_empty()) {
            lines.push(Line::styled(f.error.clone(), theme.fg(Tone::Err)));
            return lines;
        }
        let Some(plan) = &o.plan else {
            lines.push(muted(if o.planning { "Working out what Apply would do…" } else if o.file.is_none() { "Reading the file…" } else { "No plan yet (open this tab again)" }));
            return lines;
        };
        lines.extend(plan.warnings.iter().map(|w| Line::styled(w.clone(), theme.fg(Tone::Warn))));
        if let Some((line, text)) = &plan.error {
            let at = line.map_or_else(String::new, |l| format!("Line {l}: "));
            lines.push(Line::styled(format!("{at}{text}"), theme.bold(Tone::Err)));
            if let (Some(l), Some(all)) = (line, o.text_now()) {
                let shown = yaml_lines(all, self.secrets, Some(*l), theme);
                let from = l.saturating_sub(3);
                lines.extend(shown.into_iter().skip(from).take(5));
            }
            return lines;
        }
        if plan.by_name {
            return lines;
        }
        for s in &plan.steps {
            let (sign, word, tone) = match s.act.as_str() {
                "add" => ("+", "new", Tone::Ok),
                "chg" => ("~", "changes", Tone::Warn),
                "start" => (">", "starts", Tone::Ok),
                "rm" => ("-", "removed", Tone::Err),
                _ => ("=", "unchanged", Tone::Faint),
            };
            let mut what: Vec<String> = s.what.iter().map(|w| changed_word(w).to_owned()).collect();
            if !s.from.is_empty() && !s.to.is_empty() && s.from != s.to {
                what.push(format!("{} to {}", clean(&s.from), clean(&s.to)));
            } else if s.act == "add" && !s.to.is_empty() {
                what.push(clean(&s.to));
            }
            let detail = if what.is_empty() { String::new() } else { format!(": {}", clean(&what.join(", "))) };
            lines.push(Line::styled(format!("{sign} {} {word}{detail}", clean(&s.service)), theme.fg(tone)));
        }
        let writes = o.draft.is_some();
        lines.push(Line::default());
        lines.push(muted(match (writes, plan.steps.iter().all(|s| s.act == "same")) {
            (true, _) => "a saves the file and applies it (asks first). Nothing is written yet.",
            (false, true) => "The file runs as it says. a runs up -d anyway (asks first).",
            (false, false) => "a runs up -d with the file as it is (asks first).",
        }));
        lines
    }

    fn var_lines(&self, o: &Open, theme: &Theme) -> Vec<Line<'static>> {
        let muted = |t: &str| Line::styled(t.to_owned(), theme.fg(Tone::Muted));
        let mut lines = Vec::new();
        if !o.vars_error.is_empty() {
            lines.push(Line::styled(o.vars_error.clone(), theme.fg(Tone::Err)));
        }
        let Some(v) = &o.vars else {
            lines.push(muted("Reading the variables…"));
            return lines;
        };
        lines.push(muted(&format!("{} set. e edits them, x shows or hides secrets. Kept in plain text.", v.values.len())));
        let mut names: Vec<&str> = v.used.iter().map(|u| u.0.as_str()).collect();
        names.extend(v.values.keys().map(String::as_str).filter(|k| !v.used.iter().any(|u| u.0 == *k)));
        if names.is_empty() {
            lines.push(muted("The compose file uses no ${NAME} variables."));
        }
        let wide = names.iter().map(|n| n.chars().count()).max().unwrap_or(0).clamp(8, 28);
        for name in names {
            let used = v.used.iter().find(|u| u.0 == name);
            let (value, tone) = match v.values.get(name) {
                Some(value) if !self.secrets && !value.is_empty() && is_secret(name, value) => (mask(theme).to_owned(), Tone::Warn),
                Some(value) => (clean(value), Tone::Normal),
                None => match used {
                    Some((_, _, true)) => ("has a default".to_owned(), Tone::Faint),
                    Some((_, true, _)) => ("not set (required)".to_owned(), Tone::Err),
                    _ => ("not set".to_owned(), Tone::Faint),
                },
            };
            lines.push(Line::from(vec![Span::styled(format!("{:<wide$}  ", clean(name)), theme.fg(Tone::Accent)), Span::styled(value, theme.fg(tone))]));
        }
        lines
    }

    fn render_detail(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let Some(mut o) = self.open.take() else { return };
        let project = self.get(&o.name);
        let state = project.map(|p| self.state_of(p, theme).1).unwrap_or_default();
        let draft = if o.draft.is_some() { ", edit not applied" } else { "" };
        let inside = panel(area, buf, theme, &format!("{}  {state}{draft}", clean(&o.name)), focused);
        if inside.width > 4 && inside.height > 3 {
            let pad = Rect::new(inside.x + 1, inside.y, inside.width - 2, inside.height);
            self.tab_spots = tabs(Rect::new(pad.x, pad.y, pad.width, 1), buf, theme, &TABS, o.tab, focused);
            let body = Rect::new(pad.x, pad.y + 2, pad.width, pad.height - 2);
            match o.tab {
                SERVICES => {
                    // Errors above the list, at most half of the room.
                    let used = draw_notes(body, buf, &self.service_lines(&o, theme), body.height / 2);
                    let table = Rect::new(body.x, body.y + used, body.width, body.height - used);
                    o.services.render(table, buf, theme, focused, "No services");
                }
                LOGS => {
                    let head = if !self.cli {
                        NO_CLI.to_owned()
                    } else if !o.logs_error.is_empty() {
                        o.logs_error.clone()
                    } else {
                        let only = o.only.as_ref().map_or_else(|| "all services".to_owned(), |s| clean(s));
                        let wait = if o.logs_loaded { "" } else { " · reading…" };
                        format!("{only}{wait}  (v service, / search, R reload)")
                    };
                    let tone = if !self.cli || !o.logs_error.is_empty() { Tone::Err } else { Tone::Faint };
                    put(buf, body.x, body.y, body.width, &head, theme.fg(tone), theme);
                    o.logs.render(Rect::new(body.x, body.y + 1, body.width, body.height.saturating_sub(1)), buf, theme);
                }
                FILE => {
                    let Some(file) = &o.file else {
                        put(buf, body.x, body.y, body.width, "Reading the file…", theme.fg(Tone::Muted), theme);
                        self.open = Some(o);
                        return;
                    };
                    let error = o.plan.as_ref().and_then(|p| p.error.as_ref());
                    let (head, tone) = if !file.error.is_empty() {
                        (file.error.clone(), Tone::Err)
                    } else if let Some((line, text)) = error {
                        (format!("{}{text}", line.map_or_else(String::new, |l| format!("Line {l}: "))), Tone::Err)
                    } else if o.conflict() {
                        ("The file changed outside this screen: K keeps your edit, X discards it".to_owned(), Tone::Warn)
                    } else if o.draft.is_some() {
                        (format!("Edit not applied: {}", clean(&file.path)), Tone::Warn)
                    } else {
                        (clean(&file.path), Tone::Light)
                    };
                    put(buf, body.x, body.y, body.width, &head, theme.bold(tone), theme);
                    let text_area = Rect::new(body.x, body.y + 1, body.width, body.height.saturating_sub(2));
                    if let Some(text) = o.text_now() {
                        let lines = yaml_lines(text, self.secrets, error.and_then(|e| e.0), theme);
                        o.text.render(text_area, buf, &lines);
                        if let Some(line) = o.jump.take() {
                            o.text.top();
                            for _ in 0..line.saturating_sub(3) {
                                o.text.key(KeyEvent::from(KeyCode::Down));
                            }
                            widgets::clear(text_area, buf);
                            o.text.render(text_area, buf, &lines);
                        }
                    }
                    let restore = if file.restore { " · z put the previous file back" } else { "" };
                    let hint = format!("e edit · x {} secrets{restore}", if self.secrets { "hide" } else { "show" });
                    let hint = if theme.ascii { hint.replace('·', "|") } else { hint };
                    put(buf, body.x, body.bottom() - 1, body.width, &hint, theme.fg(Tone::Faint), theme);
                }
                PLAN => {
                    let lines = self.plan_lines(&o, theme);
                    o.text.render(body, buf, &lines);
                }
                _ => {
                    let lines = self.var_lines(&o, theme);
                    o.text.render(body, buf, &lines);
                }
            }
        }
        self.open = Some(o);
    }
}

impl Screen for Compose {
    fn id(&self) -> &'static str {
        "compose"
    }
    fn title(&self) -> &'static str {
        "Compose"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        self.cli = (self.has_cli)();
        self.ask_list(ctx);
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        self.visible = false;
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        if self.asking > 0 {
            self.asking = if self.asking >= PATIENCE { 0 } else { self.asking + 1 };
        }
        if self.stale && self.asking == 0 {
            self.ask_list(ctx);
        }
        let cli = self.cli;
        let inside_or_wide = self.inside || self.wide;
        if let Some(o) = &mut self.open
            && o.tab == LOGS
            && cli
            && inside_or_wide
        {
            if o.logs_wait > 0 {
                o.logs_wait = if o.logs_wait >= PATIENCE { 0 } else { o.logs_wait + 1 };
            } else {
                o.logs_since += 1;
                if o.logs_since >= LOG_EVERY {
                    Self::ask_logs(o, ctx);
                }
            }
        }
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        let theme = ctx.theme;
        let name = event["name"].as_str().unwrap_or("");
        let error = event["error"].as_str().map(|e| clean_lines(e).join(" "));
        match kind {
            "composeprojects" => {
                self.asking = 0;
                self.loaded = true;
                self.error = error.unwrap_or_default();
                // A failed reading is not an empty list.
                if self.error.is_empty() {
                    self.projects = event["projects"].as_array().into_iter().flatten().map(project).collect();
                }
                self.redraw(&theme);
                if let Some(next) = self.open_next.clone()
                    && self.get(&next).is_some()
                {
                    self.open_next = None;
                    self.table.set_filter("");
                    self.open_project(next, ctx);
                    self.inside = true;
                }
                if let Some(open) = self.open.as_ref().map(|o| o.name.clone()) {
                    let applying = self.applies.get(&open).is_some_and(|a| a.running);
                    if self.get(&open).is_none() && self.error.is_empty() && !applying {
                        self.close();
                    } else if self.visible && !applying {
                        // Changes from outside are noticed.
                        ctx.send("composefile", json!({"name": open}));
                    }
                }
                self.redraw(&theme);
            }
            "composefile" => self.composefile(event, ctx),
            "composeplan" => self.composeplan(event),
            "composeapply" => self.composeapply(event, ctx),
            "composevars" => self.composevars(event, ctx),
            "composelogs" => {
                let names = self.get(name).map(Project::service_names).unwrap_or_default();
                if let Some(o) = self.open.as_mut().filter(|o| o.name == name) {
                    Self::take_logs(o, event, &names, &theme);
                }
            }
            "composeaction" => {
                self.busy.remove(name);
                if let Some(error) = error {
                    ctx.toast(ToastKind::Error, format!("Couldn't change {}: {error}", clean(name)));
                    self.failures.insert(name.to_owned(), error);
                } else if event["removed"] == true {
                    ctx.toast(ToastKind::Ok, format!("Removed {}", clean(name)));
                    if self.open.as_ref().is_some_and(|o| o.name == name) {
                        self.close();
                    }
                    self.drafts.remove(name);
                }
                self.redraw(&theme);
            }
            "composeopened" => match error {
                Some(error) => ctx.toast(ToastKind::Error, format!("Compose file: {error}")),
                None => {
                    self.last_path.clear();
                    ctx.toast(ToastKind::Ok, format!("Opened {}", clean(name)));
                    self.open_next = Some(name.to_owned());
                    self.ask_list(ctx);
                }
            },
            "composerestored" => {
                match error {
                    Some(error) => ctx.toast(ToastKind::Error, error),
                    None => {
                        ctx.toast(ToastKind::Ok, "The previous file is back");
                        if let Some(o) = self.open.as_mut().filter(|o| o.name == name) {
                            o.draft = None;
                            o.plan = None;
                            o.planning = false;
                        }
                        self.applies.remove(name);
                    }
                }
            }
            "pull" => {
                if let Some(progress) = self.pulls.get_mut(name) {
                    match event["state"].as_str() {
                        Some("done") => {
                            self.pulls.remove(name);
                            if let Some(error) = error {
                                ctx.toast(ToastKind::Error, format!("Couldn't pull {}: {error}", clean(name)));
                            }
                        }
                        Some("progress") => {
                            let (got, total) = (event["got"].as_f64().unwrap_or(0.0), event["total"].as_f64().unwrap_or(0.0));
                            *progress = (total > 0.0).then(|| (got / total * 100.0).clamp(0.0, 100.0) as u8);
                        }
                        _ => {}
                    }
                    self.redraw_services(&theme);
                }
            }
            "lists" => {
                self.lists(event);
                self.redraw(&theme);
            }
            "state" => match event["state"].as_str() {
                Some("stopped") => self.stopped = Some(error.unwrap_or_default()),
                Some(state) => {
                    let was = self.stopped.take().is_some();
                    if was && state == "running" {
                        self.stale = true;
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
            KeyCode::Enter | KeyCode::Char('l' | 'e') => {
                let Some(name) = current else { return true };
                self.open_project(name, ctx);
                self.inside = true;
                match key.code {
                    KeyCode::Char('l') => self.select_tab(LOGS, ctx),
                    KeyCode::Char('e') => {
                        self.select_tab(FILE, ctx);
                        self.edit(ctx);
                    }
                    _ => {}
                }
            }
            KeyCode::Char('y') => {
                if let Some(p) = current.and_then(|n| self.get(&n)) {
                    let path = p.files.first().unwrap_or(&p.dir).clone();
                    ctx.copy(path);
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
                SERVICES => {
                    o.services.mouse(m);
                }
                LOGS => o.logs.mouse(m),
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
            Pending::Down(name) => {
                self.busy.insert(name.clone(), "removing");
                ctx.send("composeaction", json!({"name": name, "value": {"action": "remove"}}));
                self.redraw(&ctx.theme);
            }
            Pending::Forget(name) => {
                ctx.send("composeforget", json!({"name": name}));
                if self.open.as_ref().is_some_and(|o| o.name == name) {
                    self.close();
                }
                self.drafts.remove(&name);
            }
            Pending::Apply(name) => self.start_apply(&name, ctx),
            Pending::Restore(name) => ctx.send("composerestore", json!({"name": name})),
            Pending::Discard(name) => {
                if let Some(o) = self.open.as_mut().filter(|o| o.name == name) {
                    o.draft = None;
                    o.plan = None;
                    o.planning = false;
                    if o.tab == PLAN {
                        self.ask_plan(ctx);
                    }
                }
            }
            Pending::Cancel(name) => {
                if let Some(a) = self.applies.get_mut(&name).filter(|a| a.running) {
                    a.cancelling = true;
                    ctx.send("composecancel", json!({"name": name}));
                }
            }
            Pending::CancelPulls(images) => {
                for image in images.into_iter().filter(|i| self.pulls.contains_key(i)) {
                    ctx.send("cancelpull", json!({"name": image}));
                }
            }
            Pending::Variables { name, vars, text } => {
                if let Some(o) = self.open.as_mut().filter(|o| o.name == name) {
                    o.saving_vars = true;
                }
                ctx.send("composevars", json!({"name": name, "value": {"vars": vars, "text": text}}));
            }
            Pending::Remove(ids) => {
                for id in ids {
                    ctx.send("container", json!({"action": "remove", "id": id}));
                }
            }
            Pending::Run(argv) => ctx.run(argv),
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        let path = values.first().map(|v| v.trim()).unwrap_or_default();
        if tag == "compose-open" && !path.is_empty() {
            path.clone_into(&mut self.last_path);
            ctx.send("composeopen", json!({"path": path}));
        }
    }

    fn on_edited(&mut self, tag: &str, text: String, ctx: &mut Ctx) {
        let Some(o) = &mut self.open else { return };
        match tag.split_once(':') {
            Some(("file", name)) if name == o.name => {
                let Some(file) = &o.file else { return };
                if text == file.text {
                    o.draft = None;
                    ctx.toast(ToastKind::Info, "No changes");
                    self.ask_plan(ctx);
                    return;
                }
                let base = o.draft.as_ref().map_or_else(|| file.hash.clone(), |d| d.base.clone());
                o.draft = Some(Draft { text, base });
                o.tab = PLAN;
                o.text.top();
                o.text.wrap = true;
                self.applies.remove(&o.name);
                self.ask_plan(ctx);
            }
            Some(("vars", name)) if name == o.name => {
                let Some(old) = &o.vars else { return };
                let new = parse_env(&text);
                // A file of comments only, opened and closed, is no change.
                if new == old.values && (old.text.as_deref() == Some(text.as_str()) || old.values.is_empty()) {
                    o.typed_vars = None;
                    return ctx.toast(ToastKind::Info, "No changes");
                }
                let gone: Vec<String> = old.values.keys().filter(|k| !new.contains_key(*k)).map(|k| clean(k)).collect();
                let mut body = vec![format!("Saves {} variable(s) in Piri's state folder, in plain text.", new.len())];
                if !gone.is_empty() {
                    body.push(format!("Deleted: {}", gone.join(", ")));
                }
                o.typed_vars = Some(text.clone());
                let (name, vars) = (o.name.clone(), json!(new));
                self.confirm(Pending::Variables { name: name.clone(), vars, text }, format!("Save the variables of {}?", clean(&name)), body, ctx);
            }
            _ => {}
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
            Rect::new(area.x, area.y, area.width - area.width * 3 / 5, area.height)
        } else if split {
            // As tall as its rows, and no more than a third.
            let rows = self.projects.len() as u16 + 4;
            Rect::new(area.x, area.y, area.width, rows.clamp(6, (area.height / 3).max(6)))
        } else {
            area
        };
        self.list_area = list;
        let title = format!("Compose {} project{}", self.projects.len(), if self.projects.len() == 1 { "" } else { "s" });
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
        let empty = if self.loaded { "No Compose projects. n opens a compose file." } else { "Reading Compose projects…" };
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
                all.push(Action::new("Tab 1-5", KeyCode::Tab, "next tab").hint());
                match o.tab {
                    LOGS => all.extend([
                        Action::new("v", C('v'), "one service").hint(),
                        Action::new("/", C('/'), "search the logs").hint(),
                        Action::new("f", C('f'), "follow"),
                        Action::new("w", C('w'), "wrap"),
                        Action::new("R", C('R'), "reload the logs"),
                        Action::new("y", C('y'), "copy the logs"),
                    ]),
                    FILE => all.extend([Action::new("y", C('y'), "copy the file")]),
                    PLAN => all.extend([Action::new("a", C('a'), "apply").hint(), Action::new("c", C('c'), "cancel").hint()]),
                    SERVICES => all.push(Action::new("l", C('l'), "logs").hint()),
                    _ => {}
                }
                all.extend([
                    Action::new("e", C('e'), if o.tab == VARS { "edit variables" } else { "edit file" }).hint(),
                    Action::new("x", C('x'), "show or hide secrets"),
                    Action::new("X", C('X'), "discard the edit"),
                    Action::new("z", C('z'), "put the previous file back"),
                    Action::new("K", C('K'), "keep the edit over a changed file"),
                ]);
            }
            None => all.extend([
                Action::new("Enter", KeyCode::Enter, "open").hint(),
                Action::new("n", C('n'), "open a file").hint(),
                Action::new("l", C('l'), "logs"),
                Action::new("e", C('e'), "edit file"),
                Action::new("y", C('y'), "copy the file's path"),
                Action::new("o O", C('o'), "sort, reverse"),
            ]),
        }
        all.extend([
            Action::new("u", C('u'), "up").hint(),
            Action::new("s", C('s'), "start").hint(),
            Action::new("S", C('S'), "stop").hint(),
            Action::new("r", C('r'), "restart"),
            Action::new("d", C('d'), "down").hint(),
            Action::new("p", C('p'), "pull"),
            Action::new("F", C('F'), "forget"),
        ]);
        all
    }

    fn on_quit(&self) -> Option<String> {
        let list = |mut names: Vec<&str>| {
            names.sort_unstable();
            names.dedup();
            (!names.is_empty()).then(|| names.join(", "))
        };
        // `docker compose up` loses whoever reads its output, and an edit is
        // kept nowhere but here until an Apply writes it.
        let applying: Vec<&str> = self.applies.iter().filter(|(_, a)| a.running).map(|(name, _)| name.as_str()).collect();
        let open = self.open.iter().filter(|o| o.draft.is_some()).map(|o| o.name.as_str());
        let edited = self.drafts.keys().map(String::as_str).chain(open).filter(|n| !applying.contains(n)).collect();
        let said = [
            list(applying).map(|n| format!("The Apply of {n} is not finished: it may stop half-way.")),
            list(edited).map(|n| format!("The edit of {n} is not applied: it is lost.")),
            list(self.pulls.keys().map(String::as_str).collect()).map(|n| format!("The pull of {n} is not finished: it stops.")),
        ];
        let said: Vec<String> = said.into_iter().flatten().collect();
        (!said.is_empty()).then(|| said.join(" "))
    }

    fn count(&self) -> Option<usize> {
        self.loaded.then_some(self.projects.len())
    }
}

#[cfg(test)]
#[path = "compose_tests.rs"]
mod tests;
