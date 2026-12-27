//! Diagnostics: what `piri doctor` finds and how to fix it, Piri's own logs,
//! crash reports, and writing or sending a report. Nothing is ever sent
//! without a yes.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseEvent};
use ratatui::layout::Rect;
use ratatui::text::Line;
use serde_json::{Value, json};

use super::page::{self, Engine, Tabs, text_of};
use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::tui::text::{clean, clean_lines};
use crate::tui::widgets::{Cell, Column, LogView, Row, Table, TextView};

const TABS: [&str; 3] = ["Doctor", "Logs", "Crashes and reports"];
const DOCTOR: usize = 0;
const LOGS: usize = 1;
const CRASHES: usize = 2;

/// The parts that keep logs: as asked for, and as shown.
const PARTS: [(&str, &str); 4] = [("", "everything"), ("daemon", "engine"), ("ui", "app"), ("cli", "command line")];
const LEVELS: [&str; 4] = ["all", "info and up", "warnings and errors", "errors"];
/// Ticks (seconds) between looks for new log lines.
const POLL: u32 = 2;

#[derive(Debug, Clone)]
struct Check {
    name: String,
    status: String,
    /// What was found, with the fix when there is one.
    detail: String,
}

#[derive(Debug)]
struct Crash {
    name: String,
    time: String,
    part: String,
    message: String,
    sent: bool,
    text: String,
}

#[derive(Debug)]
pub struct Diagnostics {
    engine: Engine,
    tabs: Tabs,
    visible: bool,
    checks: Option<Vec<Check>>,
    checking: bool,
    doctor_error: String,
    check_table: Table,
    part: usize,
    level: usize,
    log: LogView,
    /// Lines waiting for the theme, which `render` has.
    arrived: Vec<(bool, String)>,
    /// The last line taken, so that a new look adds only what is newer.
    last: Option<(String, String)>,
    loaded: bool,
    ticks: u32,
    crashes: Option<Vec<Crash>>,
    crash_table: Table,
    /// The crash whose text is open.
    open: Option<String>,
    view: TextView,
    /// What the last report or send came to.
    result: (bool, String),
    /// What `y` copies on the crashes tab.
    copy: String,
    /// The crash, or whether to include containers, a confirm is about.
    pending_crash: String,
    pending_containers: bool,
}

impl Default for Diagnostics {
    fn default() -> Diagnostics {
        Diagnostics {
            engine: Engine::default(),
            tabs: Tabs::default(),
            visible: false,
            checks: None,
            checking: false,
            doctor_error: String::new(),
            check_table: Table::new(vec![Column::new("", 4), Column::new("CHECK", 13), Column::new("FOUND", 20).grow(1)]),
            part: 0,
            level: 0,
            log: LogView::new(),
            arrived: Vec::new(),
            last: None,
            loaded: false,
            ticks: 0,
            crashes: None,
            crash_table: Table::new(vec![Column::new("TIME", 19), Column::new("PART", 7).optional(1), Column::new("WHAT", 20).grow(1), Column::new("SENT", 4)]),
            open: None,
            view: TextView::wrapped(),
            result: (false, String::new()),
            copy: String::new(),
            pending_crash: String::new(),
            pending_containers: false,
        }
    }
}

/// `piri doctor --json`: the checks, failures first.
fn parse_doctor(out: &str) -> Option<Vec<Check>> {
    let v: Value = serde_json::from_str(out.trim()).ok()?;
    let mut checks: Vec<Check> = v["checks"]
        .as_array()?
        .iter()
        .map(|c| Check { name: text_of(&c["name"]), status: text_of(&c["status"]), detail: text_of(&c["detail"]) })
        .collect();
    checks.sort_by_key(|c| match c.status.as_str() {
        "fail" => 0,
        "warn" => 1,
        _ => 2,
    });
    Some(checks)
}

/// One log line as the screen draws it: errors red, warnings yellow.
fn log_line(line: &Value) -> String {
    let level = line["level"].as_str().unwrap_or("");
    let time = clean(line["time"].as_str().unwrap_or(""));
    // RFC 3339: the month, day and time of day are enough.
    let time = time.get(5..19).map_or(time.clone(), |t| t.replace('T', " "));
    let mut text = format!("{time} {level:<5} {} {}", text_of(&line["part"]), text_of(&line["msg"]));
    if let Some(fields) = line["fields"].as_object() {
        for (k, v) in fields {
            let v = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
            text.push_str(&format!(" {}={}", clean(k), clean(&v)));
        }
    }
    match level {
        "error" => format!("\x1b[31m{text}\x1b[0m\n"),
        "warn" => format!("\x1b[33m{text}\x1b[0m\n"),
        "debug" => format!("\x1b[2m{text}\x1b[0m\n"),
        _ => format!("{text}\n"),
    }
}

impl Diagnostics {
    fn run_doctor(&mut self, ctx: &mut Ctx) {
        if !self.checking {
            self.checking = true;
            self.doctor_error.clear();
            ctx.capture(page::piri(&["doctor", "--json"]), "diagnostics-doctor");
        }
    }

    fn ask_logs(&self, ctx: &mut Ctx) {
        // The backend narrows to warnings and errors; the rest is done here.
        ctx.send("diaglogs", json!({"name": PARTS[self.part].0, "id": "", "value": {"errors": self.level >= 2, "n": 500}}));
    }

    /// Starts over: another part or level.
    fn reload_logs(&mut self, ctx: &mut Ctx) {
        self.log.clear();
        self.arrived.clear();
        self.last = None;
        self.loaded = false;
        self.ask_logs(ctx);
    }

    fn wanted(&self, level: &str) -> bool {
        match self.level {
            1 => level != "debug",
            3 => level == "error",
            _ => true,
        }
    }

    /// Adds what is newer than the last line taken.
    fn take_logs(&mut self, lines: &[Value]) {
        let id = |l: &Value| (l["time"].as_str().unwrap_or("").to_owned(), l["msg"].as_str().unwrap_or("").to_owned());
        let from = match &self.last {
            None => 0,
            Some(last) => match lines.iter().rposition(|l| &id(l) == last) {
                Some(at) => at + 1,
                None => lines.iter().position(|l| l["time"].as_str().unwrap_or("") > last.0.as_str()).unwrap_or(lines.len()),
            },
        };
        for line in &lines[from..] {
            if self.wanted(line["level"].as_str().unwrap_or("")) {
                self.arrived.push((false, log_line(line)));
            }
        }
        if let Some(line) = lines.last() {
            self.last = Some(id(line));
        }
        self.loaded = true;
    }

    fn redraw_crashes(&mut self) {
        let rows = self
            .crashes
            .iter()
            .flatten()
            .map(|c| Row {
                id: c.name.clone(),
                cells: vec![
                    Cell::new(c.time.clone()),
                    Cell::new(c.part.clone()).tone(Tone::Muted),
                    Cell::new(c.message.clone()),
                    if c.sent { Cell::new("yes").tone(Tone::Ok) } else { Cell::new("no").tone(Tone::Muted) },
                ],
                ..Row::default()
            })
            .collect();
        self.crash_table.set_rows(rows);
    }

    fn crash(&self, name: &str) -> Option<&Crash> {
        self.crashes.iter().flatten().find(|c| c.name == name)
    }

    fn doctor_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        match key.code {
            KeyCode::Char('r') => self.run_doctor(ctx),
            KeyCode::Char('y') => {
                if let Some(checks) = &self.checks {
                    ctx.copy(checks.iter().map(|c| format!("{:<5} {:<13} {}", c.status, c.name, c.detail)).collect::<Vec<_>>().join("\n"));
                }
            }
            _ => return page::table_move(&mut self.check_table, key),
        }
        true
    }

    fn logs_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        match key.code {
            KeyCode::Char('p') => {
                self.part = (self.part + 1) % PARTS.len();
                self.reload_logs(ctx);
            }
            KeyCode::Char('l') => {
                self.level = (self.level + 1) % LEVELS.len();
                self.reload_logs(ctx);
            }
            KeyCode::Char('r') => self.ask_logs(ctx),
            KeyCode::Char('y') => ctx.copy(self.log.text()),
            KeyCode::Char('J') => {
                let body = vec!["Shows the last 500 lines of the engine's system service in this terminal.".to_owned(), "sudo journalctl -u kiri -n 500 -e".to_owned()];
                ctx.confirm("journal", "Read the system journal", body);
            }
            _ => return self.log.key(key),
        }
        true
    }

    fn crashes_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let current = self.open.clone().or_else(|| self.crash_table.current_id().map(str::to_owned));
        match key.code {
            KeyCode::Enter if self.open.is_none() => {
                self.open = current;
                self.view.top();
            }
            KeyCode::Esc if self.open.is_some() => self.open = None,
            KeyCode::Char('s') => {
                let Some(c) = current.as_deref().and_then(|n| self.crash(n)) else { return true };
                let body = vec![
                    "This crash report leaves this machine: it is uploaded to Piri Cloud.".to_owned(),
                    format!("{} {}", c.time, c.message),
                    "Read it first with Enter.".to_owned(),
                ];
                self.pending_crash = c.name.clone();
                ctx.confirm("send-crash", "Send this crash report", body);
            }
            KeyCode::Char('w') => ctx.prompt("write", "Write a report to a file", vec![Field::new("Include containers: yes or no", "no")]),
            KeyCode::Char('S') => ctx.prompt("send", "Send a report to Piri Cloud", vec![Field::new("Include containers: yes or no", "no")]),
            KeyCode::Char('y') if !self.copy.is_empty() => ctx.copy(self.copy.clone()),
            KeyCode::Char('r') => ctx.send("diagcrashes", Value::Null),
            _ if self.open.is_some() => return self.view.key(key),
            _ => return page::table_move(&mut self.crash_table, key),
        }
        true
    }

    fn render_doctor(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let mut top = self.engine.lines(theme);
        if !self.doctor_error.is_empty() {
            top.extend(page::error(theme, &self.doctor_error));
        }
        let checks = self.checks.as_deref().unwrap_or(&[]);
        let count = |s: &str| checks.iter().filter(|c| c.status == s).count();
        top.push(if self.checking {
            Line::styled("Running piri doctor…", theme.fg(Tone::Warn))
        } else if self.checks.is_some() {
            Line::raw(format!("{} failed, {} warnings, {} fine", count("fail"), count("warn"), count("ok")))
        } else {
            page::note(theme, "r runs piri doctor.")
        });
        let (top_area, rest) = page::split(area, page::rows(&top, area.width).min(area.height / 3));
        TextView::wrapped().render(top_area, buf, &top);
        let detail = self.check_table.current_id().and_then(|id| checks.iter().find(|c| c.name == id));
        let mut under = vec![Line::default()];
        if let Some(c) = detail {
            under.push(page::heading(theme, c.name.clone()));
            under.push(Line::raw(c.detail.clone()));
        }
        under.extend(page::keys(theme, area.width, &[("r", "run again"), ("y", "copy all")]));
        let height = page::rows(&under, area.width).saturating_add(1).min(rest.height / 2);
        let (table_area, under_area) = page::split(rest, rest.height - height);
        self.check_table.render(table_area, buf, theme, focused, if self.checking { "Checking…" } else { "Nothing checked" });
        TextView::wrapped().render(under_area, buf, &under);
    }

    fn render_logs(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        for (stderr, chunk) in std::mem::take(&mut self.arrived) {
            self.log.push(stderr, &chunk, theme);
        }
        let state = if self.log.follow { "following" } else { "paused (f follows)" };
        let mut top = vec![Line::raw(format!("Part: {}   Level: {}   {state}", PARTS[self.part].1, LEVELS[self.level]))];
        if !self.loaded {
            top.push(page::note(theme, "Loading…"));
        }
        let under = page::keys(theme, area.width, &[("p", "part"), ("l", "level"), ("f", "follow"), ("/", "search"), ("y", "copy"), ("J", "journal")]);
        let (top_area, rest) = page::split(area, page::rows(&top, area.width));
        TextView::wrapped().render(top_area, buf, &top);
        let height = page::rows(&under, area.width);
        let (log_area, under_area) = page::split(rest, rest.height.saturating_sub(height));
        self.log.render(log_area, buf, theme);
        TextView::default().render(under_area, buf, &under);
    }

    fn render_crashes(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let mut top = Vec::new();
        let (ok, text) = &self.result;
        if !text.is_empty() {
            if *ok {
                top.push(Line::styled(text.clone(), theme.fg(Tone::Ok)));
            } else {
                top.extend(page::error(theme, text));
            }
        }
        let (top_area, rest) = page::split(area, page::rows(&top, area.width).min(area.height / 3));
        TextView::wrapped().render(top_area, buf, &top);
        let mut keys = vec![("w", "write report"), ("S", "send report")];
        if self.open.is_some() {
            keys.extend([("s", "send this"), ("Esc", "back")]);
        } else {
            keys.extend([("Enter", "read"), ("s", "send crash")]);
        }
        if !self.copy.is_empty() {
            keys.push(("y", "copy"));
        }
        let under = page::keys(theme, area.width, &keys);
        let (main, under_area) = page::split(rest, rest.height.saturating_sub(page::rows(&under, area.width)));
        match self.open.as_deref().and_then(|n| self.crash(n)) {
            Some(c) => {
                let lines: Vec<Line> = std::iter::once(page::heading(theme, format!("{} {}", c.time, c.message))).chain(clean_lines(&c.text).into_iter().map(Line::raw)).collect();
                self.view.render(main, buf, &lines);
            }
            None => {
                let empty = if self.crashes.is_some() { "No crash reports" } else { "Loading…" };
                self.crash_table.render(main, buf, theme, focused, empty);
            }
        }
        TextView::default().render(under_area, buf, &under);
    }
}

fn yes_no(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "yes" | "y" => Some(true),
        "no" | "n" | "" => Some(false),
        _ => None,
    }
}

impl Screen for Diagnostics {
    fn id(&self) -> &'static str {
        "diagnostics"
    }
    fn title(&self) -> &'static str {
        "Diagnostics"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        if self.checks.is_none() {
            self.run_doctor(ctx);
        }
        self.ask_logs(ctx);
        ctx.send("diagcrashes", Value::Null);
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        self.visible = false;
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        if !self.visible || self.tabs.at != LOGS || !self.log.follow || self.log.typing() {
            return;
        }
        self.ticks += 1;
        if self.ticks.is_multiple_of(POLL) {
            self.ask_logs(ctx);
        }
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        if self.engine.on_event(kind, event) && self.visible {
            self.run_doctor(ctx);
        }
        match kind {
            "tui-cmd" if event["tag"] == "diagnostics-doctor" => {
                self.checking = false;
                let out = event["out"].as_str().unwrap_or("");
                match parse_doctor(out) {
                    Some(checks) => {
                        let rows = checks
                            .iter()
                            .map(|c| {
                                let tone = match c.status.as_str() {
                                    "fail" => Tone::Err,
                                    "warn" => Tone::Warn,
                                    _ => Tone::Ok,
                                };
                                Row { id: c.name.clone(), cells: vec![Cell::new(c.status.clone()).tone(tone), Cell::new(c.name.clone()), Cell::new(c.detail.clone())], ..Row::default() }
                            })
                            .collect();
                        self.check_table.set_rows(rows);
                        self.checks = Some(checks);
                    }
                    None => {
                        let err = event["err"].as_str().unwrap_or("").trim();
                        self.doctor_error = if err.is_empty() { "piri doctor gave no result".to_owned() } else { err.to_owned() };
                    }
                }
            }
            "diaglogs" => {
                // An answer for the part shown before is not for this view.
                if event["part"].as_str().is_some_and(|p| p != PARTS[self.part].0) {
                    return;
                }
                if let Some(lines) = event["lines"].as_array() {
                    self.take_logs(lines);
                }
            }
            "diagcrashes" => {
                self.crashes = Some(
                    event["crashes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|c| {
                            let time = text_of(&c["time"]);
                            Crash {
                                name: c["name"].as_str().unwrap_or("").to_owned(),
                                time: time.get(..19).map_or(time.clone(), |t| t.replace('T', " ")),
                                part: text_of(&c["part"]),
                                message: text_of(&c["message"]),
                                sent: c["sent"] == true,
                                text: c["text"].as_str().unwrap_or("").to_owned(),
                            }
                        })
                        .collect(),
                );
                self.redraw_crashes();
            }
            "diagreport" => {
                (self.result, self.copy) = match event["error"].as_str() {
                    Some(e) => ((false, e.to_owned()), String::new()),
                    None => {
                        let path = text_of(&event["path"]);
                        ((true, format!("Report written to {path}")), path)
                    }
                };
            }
            "diagsend" | "diagsendcrash" => {
                (self.result, self.copy) = match event["error"].as_str() {
                    Some(e) => ((false, e.to_owned()), String::new()),
                    None => {
                        let id = text_of(&event["id"]);
                        ((true, format!("Sent. Report ID: {id}")), id)
                    }
                };
                if kind == "diagsendcrash" {
                    ctx.send("diagcrashes", Value::Null);
                }
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        // A search being typed takes every key.
        if self.tabs.at == LOGS && self.log.typing() {
            return self.log.key(key);
        }
        if self.tabs.key(key, TABS.len()) {
            if self.tabs.at == LOGS {
                self.ask_logs(ctx);
            }
            return true;
        }
        match self.tabs.at {
            DOCTOR => self.doctor_key(key, ctx),
            LOGS => self.logs_key(key, ctx),
            _ => self.crashes_key(key, ctx),
        }
    }

    fn on_mouse(&mut self, m: MouseEvent, _ctx: &mut Ctx) {
        if self.tabs.click(m) {
            return;
        }
        match self.tabs.at {
            DOCTOR => {
                self.check_table.mouse(m);
            }
            LOGS => {
                self.log.mouse(m);
            }
            _ if self.open.is_some() => self.view.mouse(m),
            _ => {
                self.crash_table.mouse(m);
            }
        }
    }

    fn on_filter(&mut self, filter: &str) {
        self.check_table.set_filter(filter);
        self.crash_table.set_filter(filter);
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        match tag {
            "journal" => ctx.run(page::as_root(["journalctl", "-u", "kiri", "-n", "500", "-e"].map(str::to_owned).to_vec())),
            "send-crash" => {
                let name = std::mem::take(&mut self.pending_crash);
                if !name.is_empty() {
                    self.result = (true, "Sending…".to_owned());
                    ctx.send("diagsendcrash", json!({"name": name}));
                }
            }
            "send-report" => {
                self.result = (true, "Sending…".to_owned());
                ctx.send("diagsend", json!({"value": {"containers": self.pending_containers}}));
            }
            _ => {}
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        let Some(containers) = values.first().and_then(|v| yes_no(v)) else {
            ctx.toast(ToastKind::Error, "Say yes or no");
            return;
        };
        match tag {
            "write" => {
                self.result = (true, "Writing the report…".to_owned());
                ctx.send("diagreport", json!({"value": {"containers": containers}}));
            }
            "send" => {
                self.pending_containers = containers;
                let what = if containers { "Piri's logs and settings, this machine's details, and your containers" } else { "Piri's logs and settings and this machine's details" };
                ctx.confirm("send-report", "Send a report", vec![format!("Uploads {what} to Piri Cloud."), "It leaves this machine. w writes the same to a file you can read first.".to_owned()]);
            }
            _ => {}
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let inside = page::body(area, buf, theme, "Diagnostics", focused);
        let body = self.tabs.render(inside, buf, theme, &TABS, focused);
        match self.tabs.at {
            DOCTOR => self.render_doctor(body, buf, theme, focused),
            LOGS => self.render_logs(body, buf, theme),
            _ => self.render_crashes(body, buf, theme, focused),
        }
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        let mut all = vec![Action::new("1-3", C('1'), "tabs").hint()];
        match self.tabs.at {
            DOCTOR => all.extend([Action::new("r", C('r'), "run doctor again").hint(), Action::new("y", C('y'), "copy the results")]),
            LOGS => all.extend([
                Action::new("p", C('p'), "which part's logs").hint(),
                Action::new("l", C('l'), "level").hint(),
                Action::new("f", C('f'), "follow").hint(),
                Action::new("/", C('/'), "search").hint(),
                Action::new("y", C('y'), "copy the log"),
                Action::new("J", C('J'), "system journal (sudo)"),
            ]),
            _ => all.extend([
                Action::new("Enter", KeyCode::Enter, "read the crash").hint(),
                Action::new("w", C('w'), "write a report to a file").hint(),
                Action::new("s", C('s'), "send this crash report"),
                Action::new("S", C('S'), "send a report"),
                Action::new("y", C('y'), "copy the path or ID"),
            ]),
        }
        all
    }
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;
