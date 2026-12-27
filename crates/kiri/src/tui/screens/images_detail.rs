//! One image: overview, layers, vulnerability scan and inspect. All of it is
//! asked of the engine's API: the window's `imagelayers`, `scanhistory` and
//! `scanopen` read the image store in their own process, which is not the
//! store of a server's system service.

use std::time::SystemTime;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde_json::{Value, json};

use super::*;

const TABS: [&str; 4] = ["Overview", "Layers", "Scan", "Inspect"];
const OVERVIEW: usize = 0;
const LAYERS: usize = 1;
pub(super) const SCAN: usize = 2;
pub(super) const INSPECT: usize = 3;

const SEVERITIES: [&str; 6] = ["Critical", "High", "Medium", "Low", "Negligible", "Unknown"];

/// What the scan tab shows.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum View {
    #[default]
    Found,
    Advisory,
    History,
}

#[derive(Debug)]
pub(super) struct Detail {
    /// The row it is of.
    pub key: String,
    id: String,
    /// The image's name as the engine takes it.
    name: String,
    pub tab: usize,
    inspect: Option<Result<Value, String>>,
    layers: Option<Result<Value, String>>,
    pub text: TextView,
    view: View,
    /// The cursor in the vulnerabilities or the scans.
    at: usize,
}

/// One image's scans.
#[derive(Debug, Default)]
pub(super) struct Scan {
    history: Option<Result<Vec<Value>, String>>,
    result: Option<Value>,
    /// The phase and percentage of a scan under way.
    pub running: Option<(String, u64)>,
    error: Option<String>,
    /// 0 for all, else the severity shown, from 1.
    severity: usize,
    fixable: bool,
}

impl Scan {
    fn found(&self) -> Vec<&Value> {
        let want = self.severity.checked_sub(1).map(|i| SEVERITIES[i]);
        self.result
            .iter()
            .flat_map(|r| r["vulns"].as_array().into_iter().flatten())
            .filter(|v| want.is_none_or(|w| v["severity"] == w))
            .filter(|v| !self.fixable || v["fixed"].as_array().is_some_and(|f| !f.is_empty()))
            .collect()
    }
}

fn tone_of(severity: &str) -> Tone {
    match severity {
        "Critical" | "High" => Tone::Err,
        "Medium" => Tone::Warn,
        "Low" => Tone::Light,
        _ => Tone::Muted,
    }
}

fn counts(of: impl Iterator<Item = (usize, u64)>, theme: &Theme) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, n) in of {
        spans.push(Span::styled(format!("{} {n}  ", SEVERITIES[i]), if n == 0 { theme.fg(Tone::Faint) } else { theme.bold(tone_of(SEVERITIES[i])) }));
    }
    Line::from(spans)
}

/// A layer's command with the values of secret variables dotted out.
fn mask_command(by: &str, show: bool, theme: &Theme) -> String {
    if show {
        return clean(by);
    }
    // `ENV NAME=value` may hold spaces: everything after a secret goes.
    let whole = by.trim_start().starts_with("ENV ") || by.contains("#(nop)  ENV ") || by.trim_start().starts_with("ARG ");
    let mut out = Vec::new();
    for word in by.split(' ') {
        match word.split_once('=') {
            Some((name, value)) if !value.is_empty() && secret(name, value) => {
                out.push(format!("{name}={}", dots(theme)));
                if whole {
                    break;
                }
            }
            _ => out.push(word.to_owned()),
        }
    }
    clean(&out.join(" "))
}

fn env_line(env: &str, show: bool, theme: &Theme) -> Line<'static> {
    let (name, value) = env.split_once('=').unwrap_or((env, ""));
    let value = if !show && !value.is_empty() && secret(name, value) { dots(theme).to_owned() } else { clean(value) };
    Line::from(vec![Span::styled(format!("  {}", clean(name)), theme.fg(Tone::Light)), Span::styled("=", theme.fg(Tone::Faint)), Span::raw(value)])
}

fn pair(theme: &Theme, label: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![Span::styled(format!("{label:<11}"), theme.fg(Tone::Muted)), Span::raw(value.into())])
}

fn command(v: &Value) -> String {
    clean(&v.as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" "))
}

fn keys_of(v: &Value) -> String {
    clean(&v.as_object().into_iter().flat_map(|o| o.keys()).cloned().collect::<Vec<_>>().join(", "))
}

/// The body of a successful answer, or why there is none.
fn body_of(event: &Value) -> Result<Value, String> {
    if event["ok"] == true { Ok(event["body"].clone()) } else { Err(clean(event["error"].as_str().unwrap_or("the engine refused"))) }
}

impl Images {
    /// Shows the image of the row `key` in the detail pane, on `tab`.
    pub(super) fn open(&mut self, key: &str, tab: usize, ctx: &mut Ctx) {
        let Some(e) = self.entry(key) else { return };
        if self.detail.as_ref().is_none_or(|d| d.key != key) {
            let (id, name) = (e.id.clone(), e.reference.clone());
            ctx.api("GET", format!("/images/{}/json", encode(&name)), None, format!("images:inspect:{name}"));
            self.detail = Some(Detail { key: key.to_owned(), id, name, tab: OVERVIEW, inspect: None, layers: None, text: TextView::wrapped(), view: View::Found, at: 0 });
        }
        self.select_tab(tab, ctx);
    }

    pub(super) fn select_tab(&mut self, tab: usize, ctx: &mut Ctx) {
        let Some(d) = &mut self.detail else { return };
        if d.tab != tab {
            d.tab = tab;
            d.text.top();
            d.text.wrap = tab != INSPECT;
            d.view = View::Found;
            d.at = 0;
        }
        if tab == LAYERS && d.layers.is_none() {
            ctx.api("GET", format!("/kiri/images/layers?name={}", encode(&d.name)), None, format!("images:layers:{}", d.name));
        }
        // Nothing is scanned by looking: only what was scanned before is asked.
        if tab == SCAN && self.scans.get(&d.name).is_none_or(|s| s.history.is_none()) {
            ctx.api("GET", format!("/kiri/images/scans?name={}", encode(&d.name)), None, format!("images:scans:{}", d.name));
        }
    }

    pub(super) fn detail_answer(&mut self, kind: &str, name: &str, event: &Value, ctx: &mut Ctx) {
        let answer = body_of(event);
        match kind {
            "inspect" | "layers" => {
                if let Some(d) = self.detail.as_mut().filter(|d| d.name == name) {
                    *(if kind == "inspect" { &mut d.inspect } else { &mut d.layers }) = Some(answer);
                }
            }
            "scans" => {
                let scan = self.scans.entry(name.to_owned()).or_default();
                let history = answer.map(|b| b["scans"].as_array().cloned().unwrap_or_default());
                let latest = history.as_ref().ok().and_then(|h| h.first()).and_then(|s| s["scanned"].as_u64());
                scan.history = Some(history);
                if let Some(at) = latest.filter(|_| scan.result.is_none()) {
                    ctx.api("GET", format!("/kiri/images/scan?name={}&at={at}", encode(name)), None, format!("images:scan:{name}"));
                }
            }
            "scan" => {
                let scan = self.scans.entry(name.to_owned()).or_default();
                match answer {
                    Ok(body) if body["vulns"].is_array() => scan.result = Some(body),
                    Ok(_) => scan.error = Some("That scan is not there any more.".to_owned()),
                    Err(e) => scan.error = Some(e),
                }
            }
            _ => {}
        }
    }

    pub(super) fn scan_result(&mut self, event: &Value, ctx: &mut Ctx) {
        let name = event["name"].as_str().unwrap_or("").to_owned();
        let scan = self.scans.entry(name.clone()).or_default();
        scan.running = None;
        scan.error = event["error"].as_str().map(clean);
        if event["result"].is_object() {
            scan.result = Some(event["result"].clone());
            ctx.api("GET", format!("/kiri/images/scans?name={}", encode(&name)), None, format!("images:scans:{name}"));
        }
        match &scan.error {
            Some(e) => ctx.toast(ToastKind::Error, format!("Scan of {} failed: {e}", clean(&name))),
            None => ctx.toast(ToastKind::Ok, format!("Scan of {} done", clean(&name))),
        }
    }

    fn scan_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let Some(d) = &mut self.detail else { return false };
        let scan = self.scans.entry(d.name.clone()).or_default();
        let rows = match d.view {
            View::Found => scan.found().len(),
            View::History => scan.history.as_ref().and_then(|h| h.as_ref().ok()).map_or(0, Vec::len),
            View::Advisory => 0,
        };
        let last = rows.saturating_sub(1);
        match key.code {
            KeyCode::Char('s') => {
                if scan.running.is_some() {
                    ctx.toast(ToastKind::Info, "Already scanning");
                } else {
                    scan.running = Some(("starting".to_owned(), 0));
                    scan.error = None;
                    d.view = View::Found;
                    d.at = 0;
                    ctx.send("scan", json!({"name": d.name}));
                }
            }
            KeyCode::Char('h') => {
                d.view = if d.view == View::History { View::Found } else { View::History };
                d.at = 0;
            }
            KeyCode::Char('f') => {
                scan.severity = (scan.severity + 1) % (SEVERITIES.len() + 1);
                d.at = 0;
            }
            KeyCode::Char('F') => {
                scan.fixable = !scan.fixable;
                d.at = 0;
            }
            KeyCode::Char('S') => match scan.result.as_ref().and_then(|r| r["scanned"].as_u64()) {
                Some(at) => {
                    let stem: String = d.name.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '-' }).collect();
                    let title = "Save the SBOM (CycloneDX)";
                    self.pending = Pending::Sbom(d.name.clone(), at);
                    ctx.prompt("sbom", title, vec![Field::new("File (on this server; never written over)", format!("~/{stem}.cdx.json"))]);
                }
                None => ctx.toast(ToastKind::Info, "Scan the image first (s)"),
            },
            KeyCode::Char('y') if d.view != View::History => {
                if let Some(v) = scan.found().get(d.at) {
                    let url = v["url"].as_str().unwrap_or("");
                    ctx.copy(if url.is_empty() { v["id"].as_str().unwrap_or("") } else { url }.to_owned());
                }
            }
            KeyCode::Enter => match d.view {
                View::Found if rows > 0 => {
                    d.view = View::Advisory;
                    d.text.top();
                }
                View::History => {
                    let chosen = scan.history.as_ref().and_then(|h| h.as_ref().ok()).and_then(|h| h.get(d.at)).and_then(|s| s["scanned"].as_u64());
                    if let Some(at) = chosen {
                        scan.result = None;
                        scan.error = None;
                        ctx.api("GET", format!("/kiri/images/scan?name={}&at={at}", encode(&d.name)), None, format!("images:scan:{}", d.name));
                        d.view = View::Found;
                        d.at = 0;
                    }
                }
                _ => {}
            },
            KeyCode::Esc if d.view != View::Found => {
                if d.view == View::History {
                    d.at = 0;
                }
                d.view = View::Found;
                d.text.top();
            }
            KeyCode::Down | KeyCode::Char('j') if d.view != View::Advisory => d.at = (d.at + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') if d.view != View::Advisory => d.at = d.at.saturating_sub(1),
            KeyCode::PageDown if d.view != View::Advisory => d.at = (d.at + 10).min(last),
            KeyCode::PageUp if d.view != View::Advisory => d.at = d.at.saturating_sub(10),
            _ => return false,
        }
        true
    }

    pub(super) fn detail_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let Some(tab) = self.detail.as_ref().map(|d| d.tab) else {
            self.inside = false;
            return false;
        };
        if tab == SCAN && self.scan_key(key, ctx) {
            return true;
        }
        match key.code {
            KeyCode::Tab | KeyCode::Right => self.select_tab((tab + 1) % TABS.len(), ctx),
            KeyCode::BackTab | KeyCode::Left => self.select_tab((tab + TABS.len() - 1) % TABS.len(), ctx),
            KeyCode::Char(c @ '1'..='4') => self.select_tab(c as usize - '1' as usize, ctx),
            KeyCode::Char('x') => self.secrets = !self.secrets,
            KeyCode::Char('y') if tab == INSPECT => {
                if let Some(Ok(info)) = self.detail.as_ref().and_then(|d| d.inspect.as_ref()) {
                    let text = inspect_lines(info, self.secrets, &ctx.theme).join("\n");
                    ctx.copy(text);
                }
            }
            KeyCode::Char('y') => self.copy_name(ctx),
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

    fn overview(&self, d: &Detail, theme: &Theme) -> Vec<Line<'static>> {
        let Some(e) = self.entry(&d.key) else { return Vec::new() };
        let users = self.used_by(&d.id);
        let mut lines = vec![
            pair(theme, "ID", short_id(&d.id)),
            pair(theme, "Size", bytes(e.size)),
            pair(theme, "Used by", if users.is_empty() { "no container".to_owned() } else { users.join(", ") }),
        ];
        let names = self.entries.iter().filter(|o| o.id == d.id && !o.untagged).map(|o| clean(&o.reference));
        lines.extend(names.enumerate().map(|(i, name)| pair(theme, if i == 0 { "Names" } else { "" }, name)));
        let info = match &d.inspect {
            None => {
                lines.push(Line::styled("Loading…", theme.fg(Tone::Muted)));
                return lines;
            }
            Some(Err(why)) => {
                lines.push(Line::styled(why.clone(), theme.fg(Tone::Err)));
                return lines;
            }
            Some(Ok(info)) => info,
        };
        lines.push(pair(theme, "Created", text_of(&info["Created"])));
        lines.push(pair(theme, "Platform", format!("{}/{}", text_of(&info["Os"]), text_of(&info["Architecture"]))));
        let c = &info["Config"];
        for (label, value) in [
            ("Entrypoint", command(&c["Entrypoint"])),
            ("Command", command(&c["Cmd"])),
            ("Workdir", text_of(&c["WorkingDir"])),
            ("User", text_of(&c["User"])),
            ("Ports", keys_of(&c["ExposedPorts"])),
            ("Volumes", keys_of(&c["Volumes"])),
        ] {
            if !value.is_empty() {
                lines.push(pair(theme, label, value));
            }
        }
        let env: Vec<&str> = c["Env"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !env.is_empty() {
            lines.push(Line::default());
            lines.push(Line::styled(format!("Environment (x {} secrets)", if self.secrets { "hides" } else { "shows" }), theme.fg(Tone::Faint)));
            lines.extend(env.iter().map(|e| env_line(e, self.secrets, theme)));
        }
        lines
    }

    fn layer_lines(&self, d: &Detail, theme: &Theme) -> Vec<Line<'static>> {
        let image = match &d.layers {
            None => return vec![Line::styled("Loading…", theme.fg(Tone::Muted))],
            Some(Err(why)) => return vec![Line::styled(why.clone(), theme.fg(Tone::Err))],
            Some(Ok(v)) => &v["images"][0],
        };
        let mut lines = vec![Line::styled(format!("{}, {} of layers; oldest first", text_of(&image["platform"]), bytes(image["size"].as_f64().unwrap_or(0.0))), theme.fg(Tone::Faint))];
        for l in image["layers"].as_array().into_iter().flatten() {
            let size = if l["empty"] == true { String::new() } else { bytes(l["size"].as_f64().unwrap_or(0.0)) };
            let base = if l["base"] == true { "base " } else { "     " };
            let by = mask_command(l["by"].as_str().unwrap_or(""), self.secrets, theme);
            let by = if by.is_empty() { "(no history)".to_owned() } else { by };
            lines.push(Line::from(vec![Span::styled(format!("{size:>9} "), theme.fg(Tone::Light)), Span::styled(base, theme.fg(Tone::Faint)), Span::raw(by)]));
        }
        lines
    }

    /// The scan tab: a header, then the vulnerabilities, one advisory or the
    /// earlier scans.
    fn render_scan(scan: &Scan, d: &mut Detail, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let mut head: Vec<(String, Tone)> = Vec::new();
        if let Some((phase, pct)) = &scan.running {
            head.push((format!("Scanning: {phase} {} {pct}%", gauge(*pct as f64 / 100.0, 16, theme)), Tone::Light));
        }
        if let Some(e) = &scan.error {
            head.push((e.clone(), Tone::Err));
        }
        if d.view == View::History {
            let history = match &scan.history {
                None => return d.text.render(area, buf, &[Line::styled("Loading…", theme.fg(Tone::Muted))]),
                Some(Err(e)) => return d.text.render(area, buf, &[Line::styled(e.clone(), theme.fg(Tone::Err))]),
                Some(Ok(h)) => h,
            };
            put(buf, area.x, area.y, area.width, "Earlier scans (Enter opens, Esc back)", theme.fg(Tone::Faint), theme);
            let room = area.height.saturating_sub(1) as usize;
            let top = d.at.saturating_sub(room.saturating_sub(1));
            for (row, (i, s)) in history.iter().enumerate().skip(top).take(room).enumerate() {
                let y = area.y + 1 + row as u16;
                let style = if i == d.at { theme.selected(focused) } else { Style::new() };
                buf.set_style(Rect::new(area.x, y, area.width, 1), style);
                let n = |k: &str| s["counts"][k].as_u64().unwrap_or(0);
                let line = format!("{}  {} found: {} critical, {} high, {} with a fix", date(s["scanned"].as_u64().unwrap_or(0)), s["vulns"].as_u64().unwrap_or(0), n("Critical"), n("High"), s["fixable"].as_u64().unwrap_or(0));
                put(buf, area.x, y, area.width, &line, style, theme);
            }
            return;
        }
        let Some(result) = &scan.result else {
            let waiting = scan.error.is_none() && scan.history.as_ref().is_none_or(|h| h.as_ref().is_ok_and(|h| !h.is_empty()));
            if scan.running.is_none() {
                let why = match &scan.history {
                    Some(Err(e)) => (e.clone(), Tone::Err),
                    _ if scan.error.is_some() => ("s scans again, h shows earlier scans.".to_owned(), Tone::Muted),
                    _ if waiting => ("Loading…".to_owned(), Tone::Muted),
                    _ => ("Not scanned yet. s scans it. The first scan downloads Grype and its database (about 230 MB); nothing of the image is uploaded.".to_owned(), Tone::Muted),
                };
                head.push(why);
            }
            let lines: Vec<Line<'_>> = head.into_iter().map(|(t, tone)| Line::styled(t, theme.fg(tone))).collect();
            return d.text.render(area, buf, &lines);
        };
        let found = scan.found();
        d.at = d.at.min(found.len().saturating_sub(1));
        if d.view == View::Advisory
            && let Some(v) = found.get(d.at)
        {
            let severity = text_of(&v["severity"]);
            let fixed = command(&v["fixed"]);
            let url = text_of(&v["url"]);
            let mut lines = vec![
                Line::from(vec![Span::styled(text_of(&v["id"]), theme.bold(Tone::Light)), Span::styled(format!("  {severity}"), theme.bold(tone_of(&severity)))]),
                pair(theme, "Package", format!("{} {}", text_of(&v["package"]), text_of(&v["version"]))),
                pair(theme, "Fixed in", if fixed.is_empty() { "no fixed version known".to_owned() } else { fixed }),
                pair(theme, "Advisory", if url.is_empty() { "none given".to_owned() } else { url }),
            ];
            let by = mask_command(v["by"].as_str().unwrap_or(""), false, theme);
            if !by.is_empty() {
                lines.push(pair(theme, if v["base"] == true { "Base layer" } else { "Layer" }, by));
            }
            lines.push(Line::default());
            lines.extend(clean_lines(v["description"].as_str().unwrap_or("")).into_iter().map(Line::raw));
            lines.push(Line::default());
            lines.push(Line::styled("y copies the address, Esc goes back", theme.fg(Tone::Faint)));
            d.text.wrap = true;
            return d.text.render(area, buf, &lines);
        }
        let all: Vec<&Value> = result["vulns"].as_array().into_iter().flatten().collect();
        let count = |s: &str| all.iter().filter(|v| v["severity"] == s).count() as u64;
        let mut top: Vec<Line<'_>> = head.into_iter().map(|(t, tone)| Line::styled(t, theme.fg(tone))).collect();
        top.push(counts((0..3).map(|i| (i, count(SEVERITIES[i]))), theme));
        top.push(counts((3..6).map(|i| (i, count(SEVERITIES[i]))), theme));
        let scanned = result["scanned"].as_u64().unwrap_or(0);
        let shown = match (scan.severity.checked_sub(1), scan.fixable) {
            (None, false) => String::new(),
            (severity, fixable) => format!("; showing {}{}{}", found.len(), severity.map_or_else(String::new, |i| format!(" {}", SEVERITIES[i])), if fixable { " with a fix" } else { "" }),
        };
        top.push(Line::styled(format!("{} packages, scanned {} ago{shown}", result["packages"].as_u64().unwrap_or(0), age(scanned as f64, SystemTime::now()).0), theme.fg(Tone::Faint)));
        let head_rows = (top.len() as u16).min(area.height);
        for (y, line) in top.iter().take(head_rows as usize).enumerate() {
            crate::tui::widgets::put_line(buf, area.x, area.y + y as u16, area.width, line);
        }
        let body = Rect::new(area.x, area.y + head_rows, area.width, area.height - head_rows);
        if found.is_empty() {
            let why = if all.is_empty() { "No known vulnerabilities." } else { "None match the filter (f, F)." };
            put(buf, body.x, body.y, body.width, why, theme.fg(Tone::Ok), theme);
            return;
        }
        let room = body.height as usize;
        let first = d.at.saturating_sub(room.saturating_sub(1));
        for (row, (i, v)) in found.iter().enumerate().skip(first).take(room).enumerate() {
            let y = body.y + row as u16;
            let style = if i == d.at { theme.selected(focused) } else { Style::new() };
            buf.set_style(Rect::new(body.x, y, body.width, 1), style);
            let severity = text_of(&v["severity"]);
            put(buf, body.x, y, 5, &severity.chars().take(4).collect::<String>().to_uppercase(), style.patch(theme.bold(tone_of(&severity))), theme);
            let id_cells = 20.min(body.width / 3);
            put(buf, body.x + 5, y, id_cells, &text_of(&v["id"]), style, theme);
            let fixed = v["fixed"][0].as_str().map_or_else(String::new, |f| format!(" {} {}", theme.glyph("→", "->"), clean(f)));
            let package = format!("{} {}{fixed}", text_of(&v["package"]), text_of(&v["version"]));
            put(buf, body.x + 6 + id_cells, y, body.width.saturating_sub(6 + id_cells), &package, style.patch(theme.fg(Tone::Muted)), theme);
        }
    }

    pub(super) fn render_detail(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let Some(mut d) = self.detail.take() else {
            panel(area, buf, theme, "Image", focused);
            return;
        };
        let title = self.entry(&d.key).map(|e| if e.untagged { short_id(&e.id) } else { clean(&e.reference) }).unwrap_or_default();
        let inside = panel(area, buf, theme, &title, focused);
        if inside.width > 4 && inside.height > 2 {
            let pad = Rect::new(inside.x + 1, inside.y, inside.width - 2, inside.height);
            self.tab_spots = tabs(Rect::new(pad.x, pad.y, pad.width, 1), buf, theme, &TABS, d.tab, focused);
            // A short pane gives the blank line under the tabs to the content.
            let gap = if pad.height > 12 { 2 } else { 1 };
            let body = Rect::new(pad.x, pad.y + gap, pad.width, pad.height - gap);
            match d.tab {
                SCAN => {
                    let empty = Scan::default();
                    Self::render_scan(self.scans.get(&d.name).unwrap_or(&empty), &mut d, body, buf, theme, focused);
                }
                LAYERS => {
                    let lines = self.layer_lines(&d, theme);
                    d.text.render(body, buf, &lines);
                }
                INSPECT => {
                    let lines: Vec<Line<'_>> = match &d.inspect {
                        None => vec![Line::styled("Loading…", theme.fg(Tone::Muted))],
                        Some(Err(why)) => vec![Line::styled(why.clone(), theme.fg(Tone::Err))],
                        Some(Ok(info)) => inspect_lines(info, self.secrets, theme).into_iter().map(Line::raw).collect(),
                    };
                    d.text.render(body, buf, &lines);
                }
                _ => {
                    let lines = self.overview(&d, theme);
                    d.text.render(body, buf, &lines);
                }
            }
        }
        self.detail = Some(d);
    }
}

/// The inspect answer as JSON lines, with secret variables masked unless shown.
fn inspect_lines(info: &Value, show: bool, theme: &Theme) -> Vec<String> {
    let mut info = info.clone();
    if !show && let Some(env) = info.pointer_mut("/Config/Env").and_then(Value::as_array_mut) {
        for e in env {
            let text = e.as_str().unwrap_or("").to_owned();
            if let Some((name, value)) = text.split_once('=')
                && !value.is_empty()
                && secret(name, value)
            {
                *e = format!("{name}={}", dots(theme)).into();
            }
        }
    }
    clean_lines(&serde_json::to_string_pretty(&info).unwrap_or_default())
}
