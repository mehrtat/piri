//! Pulling and pushing: Docker Hub search and the tag picker (the window's
//! `hubsearch` and `hubtags`), and the transfers with their layers.
//!
//! A pull is read from the engine's own stream rather than asked of the
//! backend (`pull`), whose events carry one total: not each layer, and not the
//! mirror that served it.

use std::collections::HashMap;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde_json::{Value, json};

use super::*;

/// How many finished transfers are kept to look at.
const KEPT: usize = 8;

#[derive(Debug, Clone, Default)]
pub(super) struct Hit {
    /// As Docker Hub gave it, for what is pulled.
    name: String,
    description: String,
    stars: u64,
    official: bool,
}

/// Picking a tag of one name.
#[derive(Debug, Default)]
struct Tags {
    name: String,
    filter: String,
    at: usize,
}

#[derive(Debug, Default)]
pub(super) struct Search {
    query: String,
    at: usize,
    tags: Option<Tags>,
    /// Answers by what was asked.
    hits: HashMap<String, Result<Vec<Hit>, String>>,
    lists: HashMap<String, Result<Vec<String>, String>>,
    /// The query last asked about, whose answer is waited for or shown.
    asked: String,
    /// The query at the last tick: asked once it has stopped changing.
    seen: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Outcome {
    Done,
    Cancelled,
    Failed(String),
}

#[derive(Debug, Clone, Default)]
struct Layer {
    id: String,
    status: String,
    got: f64,
    total: f64,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Transfer {
    pub tag: String,
    push: bool,
    /// Cleaned.
    name: String,
    registry: String,
    layers: Vec<Layer>,
    /// What the engine said besides the layers: mirrors, the digest.
    notes: Vec<String>,
    /// The mirror it came from, when the engine says one did.
    mirror: String,
    pub outcome: Option<Outcome>,
    cancelling: bool,
}

impl Transfer {
    fn line(&mut self, line: &Value) {
        let status = text_of(&line["status"]);
        let Some(detail) = line.get("progressDetail") else {
            if let Some(mirror) = status.strip_prefix("Pulled from the mirror ") {
                self.mirror = mirror.to_owned();
            }
            if !status.is_empty() {
                self.notes.push(status);
                let extra = self.notes.len().saturating_sub(20);
                self.notes.drain(..extra);
            }
            return;
        };
        let id = text_of(&line["id"]);
        if id.is_empty() {
            return;
        }
        let at = self.layers.iter().position(|l| l.id == id).unwrap_or_else(|| {
            self.layers.push(Layer { id, ..Layer::default() });
            self.layers.len() - 1
        });
        let layer = &mut self.layers[at];
        layer.status = status;
        if let Some(size) = line["size"].as_f64().or_else(|| detail["total"].as_f64()) {
            layer.total = size;
        }
        if let Some(got) = detail["current"].as_f64() {
            layer.got = got;
        }
        if matches!(layer.status.as_str(), "Pull complete" | "Already exists" | "Pushed" | "Layer already exists") {
            layer.got = layer.total;
        }
    }

    fn sums(&self) -> (f64, f64) {
        self.layers.iter().fold((0.0, 0.0), |(g, t), l| (g + l.got, t + l.total))
    }

    /// Where it comes from or goes to.
    fn place(&self) -> String {
        let way = if self.push { "to" } else { "from" };
        match self.mirror.as_str() {
            "" => format!("{way} {}", self.registry),
            mirror => format!("{way} the mirror {mirror} (for {})", self.registry),
        }
    }

    fn state(&self, theme: &Theme) -> (String, Tone) {
        match &self.outcome {
            Some(Outcome::Done) => ("done".to_owned(), Tone::Ok),
            Some(Outcome::Cancelled) => ("cancelled".to_owned(), Tone::Warn),
            Some(Outcome::Failed(e)) => (format!("failed: {e}"), Tone::Err),
            None if self.cancelling => ("cancelling…".to_owned(), Tone::Warn),
            None => {
                let (got, total) = self.sums();
                let layers = format!("{}/{} layers", self.layers.iter().filter(|l| l.got >= l.total && !l.status.starts_with("Pushing")).count(), self.layers.len());
                if total > 0.0 {
                    (format!("{} {:.0}% {} of {}, {layers}", gauge(got / total, 10, theme), got / total * 100.0, bytes(got), bytes(total)), Tone::Light)
                } else if self.layers.is_empty() {
                    ("starting…".to_owned(), Tone::Muted)
                } else {
                    (layers, Tone::Light)
                }
            }
        }
    }

    fn head(&self) -> String {
        format!("{} {} {}", if self.push { "push" } else { "pull" }, self.name, self.place())
    }
}

/// The reference typed, as the engine takes it: (short name, repository, tag
/// or digest, registry).
fn parse(typed: &str) -> Option<(String, String, String, String)> {
    let r = kiri_image::Reference::parse(typed.trim()).ok()?;
    let short = r.short();
    let (from, tag) = split_reference(&short);
    let tag = if tag.is_empty() { "latest" } else { tag };
    Some((short.clone(), from.to_owned(), tag.to_owned(), r.registry.clone()))
}

impl Search {
    /// The rows of the name stage: what is typed, then what the Hub has.
    fn names(&self) -> Vec<Option<&Hit>> {
        let mut rows: Vec<Option<&Hit>> = Vec::new();
        if !self.query.is_empty() {
            rows.push(None);
        }
        if let Some(Ok(hits)) = self.hits.get(&self.asked) {
            rows.extend(hits.iter().map(Some));
        }
        rows
    }

    /// The tags shown for the name being picked, filtered.
    fn shown_tags(&self) -> Vec<&String> {
        let Some(t) = &self.tags else { return Vec::new() };
        let filter = t.filter.to_lowercase();
        match self.lists.get(&t.name) {
            Some(Ok(all)) => all.iter().filter(|tag| tag.to_lowercase().contains(&filter)).collect(),
            _ => Vec::new(),
        }
    }

    fn ask(&mut self, ctx: &mut Ctx) {
        let query = self.query.trim();
        if query.chars().count() < 2 || query == self.asked {
            return;
        }
        self.asked = query.to_owned();
        self.at = 0;
        if !self.hits.contains_key(query) {
            ctx.send("hubsearch", json!({"name": query}));
        }
    }

    fn pick_tags(&mut self, name: String, ctx: &mut Ctx) {
        if self.lists.get(&name).is_none_or(Result::is_err) {
            self.lists.remove(&name);
            ctx.send("hubtags", json!({"name": name}));
        }
        self.tags = Some(Tags { name, ..Tags::default() });
    }
}

/// What a key in the search pane leads to.
enum Picked {
    Nothing,
    Pull(String),
    Close,
}

impl Images {
    pub(super) fn search_tick(&mut self, ctx: &mut Ctx) {
        let Some(s) = &mut self.search else { return };
        if s.tags.is_none() && s.seen == s.query {
            s.ask(ctx);
        }
        s.seen = s.query.clone();
    }

    pub(super) fn search_paste(&mut self, text: &str, ctx: &mut Ctx) {
        let Some(s) = &mut self.search else { return };
        let added: String = text.chars().filter(|c| !c.is_whitespace() && !crate::tui::text::dangerous(*c)).collect();
        match &mut s.tags {
            Some(t) => t.filter.push_str(&added),
            None => {
                s.query.push_str(&added);
                s.ask(ctx);
            }
        }
    }

    pub(super) fn hub_event(&mut self, event: &Value) {
        let Some(s) = &mut self.search else { return };
        let key = event["key"].as_str().unwrap_or("").to_owned();
        let error = event["error"].as_str().map(clean);
        // A name the Hub gave that could not be typed is not offered.
        let plain = |n: &str| !n.is_empty() && !n.chars().any(|c| c.is_whitespace() || crate::tui::text::dangerous(c));
        let items = event["items"].as_array().into_iter().flatten();
        match event["kind"].as_str() {
            Some("search") => {
                let hits = items
                    .filter_map(|h| {
                        let name = h["name"].as_str().filter(|n| plain(n))?.to_owned();
                        Some(Hit { name, description: text_of(&h["description"]), stars: h["stars"].as_u64().unwrap_or(0), official: h["official"] == true })
                    })
                    .collect();
                s.hits.insert(key, error.map_or(Ok(hits), Err));
            }
            Some("tags") => {
                let tags = items.filter_map(Value::as_str).filter(|t| plain(t)).map(str::to_owned).collect();
                s.lists.insert(key, error.map_or(Ok(tags), Err));
            }
            _ => {}
        }
    }

    pub(super) fn search_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let Some(s) = &mut self.search else { return false };
        // Ctrl and the function keys stay the app's (Ctrl-C quits, F5 reloads).
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            if key.code == KeyCode::Char('u') {
                match &mut s.tags {
                    Some(t) => t.filter.clear(),
                    None => s.query.clear(),
                }
                return true;
            }
            return false;
        }
        if matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let rows = if s.tags.is_some() { s.shown_tags().len() } else { s.names().len() };
        let last = rows.saturating_sub(1);
        let step = match key.code {
            KeyCode::Down => Some(1isize),
            KeyCode::Up => Some(-1),
            KeyCode::PageDown => Some(10),
            KeyCode::PageUp => Some(-10),
            _ => None,
        };
        if let Some(step) = step {
            let at = match &mut s.tags {
                Some(t) => &mut t.at,
                None => &mut s.at,
            };
            *at = at.saturating_add_signed(step).min(last);
            return true;
        }
        let picked = if s.tags.is_some() { Self::tags_key(s, key) } else { Self::names_key(s, key, ctx) };
        match picked {
            Picked::Nothing => {}
            Picked::Close => self.search = None,
            Picked::Pull(name) => {
                if self.start_pull(&name, ctx) {
                    self.search = None;
                }
            }
        }
        true
    }

    fn names_key(s: &mut Search, key: KeyEvent, ctx: &mut Ctx) -> Picked {
        match key.code {
            KeyCode::Esc => return Picked::Close,
            KeyCode::Enter | KeyCode::Tab | KeyCode::Right => {
                let tags = key.code != KeyCode::Enter;
                match s.names().get(s.at).copied() {
                    Some(Some(hit)) => {
                        let name = hit.name.clone();
                        s.pick_tags(name, ctx);
                    }
                    Some(None) if !tags => return Picked::Pull(s.query.clone()),
                    Some(None) => {
                        let name = split_reference(s.query.trim()).0.to_owned();
                        s.pick_tags(name, ctx);
                    }
                    None => {}
                }
            }
            KeyCode::Backspace => {
                s.query.pop();
                s.at = 0;
            }
            KeyCode::Char(c) if !c.is_whitespace() => {
                s.query.push(c);
                s.at = 0;
            }
            _ => {}
        }
        Picked::Nothing
    }

    fn tags_key(s: &mut Search, key: KeyEvent) -> Picked {
        let chosen = |s: &Search| {
            let t = s.tags.as_ref()?;
            // What is typed and matches nothing is itself a tag to try.
            let tag = s.shown_tags().get(t.at).map(|tag| (*tag).clone()).or_else(|| (!t.filter.is_empty()).then(|| t.filter.clone()))?;
            Some(format!("{}:{tag}", t.name))
        };
        match key.code {
            KeyCode::Esc | KeyCode::Left => s.tags = None,
            KeyCode::Enter => return chosen(s).map_or(Picked::Nothing, Picked::Pull),
            KeyCode::Backspace => {
                if let Some(t) = &mut s.tags {
                    t.filter.pop();
                    t.at = 0;
                }
            }
            KeyCode::Char(c) if !c.is_whitespace() => {
                if let Some(t) = &mut s.tags {
                    t.filter.push(c);
                    t.at = 0;
                }
            }
            _ => {}
        }
        Picked::Nothing
    }

    fn running(&self) -> impl Iterator<Item = &Transfer> {
        self.transfers.iter().filter(|t| t.outcome.is_none())
    }

    /// Adds a transfer, shows it and asks for its stream.
    fn begin(&mut self, push: bool, name: &str, registry: &str, path: String, sign_in: String, ctx: &mut Ctx) {
        self.started += 1;
        let tag = format!("images:{}:{}", if push { "push" } else { "pull" }, self.started);
        let done = self.transfers.len().saturating_sub(self.running().count());
        if done >= KEPT
            && let Some(i) = self.transfers.iter().position(|t| t.outcome.is_some())
        {
            self.transfers.remove(i);
        }
        ctx.stream(path, Some(sign_in), tag.clone());
        self.transfers.push(Transfer { tag, push, name: clean(name), registry: clean(registry), ..Transfer::default() });
        self.watching = Some(self.transfers.len() - 1);
        self.layer_scroll.top();
        self.inside = false;
    }

    /// False, with the reason said, when the name is not one to pull.
    pub(super) fn start_pull(&mut self, typed: &str, ctx: &mut Ctx) -> bool {
        let Some((short, from, tag, registry)) = parse(typed) else {
            ctx.toast(ToastKind::Error, format!("Not an image name: {}", clean(typed)));
            return false;
        };
        if let Some(i) = self.transfers.iter().position(|t| !t.push && t.outcome.is_none() && t.name == clean(&short)) {
            self.watching = Some(i);
            return true;
        }
        let path = format!("/images/create?fromImage={}&tag={}", encode(&from), encode(&tag));
        self.begin(false, &short, &registry, path, from, ctx);
        true
    }

    pub(super) fn start_push(&mut self, repo: &str, image_tag: &str, ctx: &mut Ctx) {
        let name = format!("{repo}:{image_tag}");
        let registry = kiri_image::Reference::parse(&name).map(|r| r.registry).unwrap_or_default();
        let path = format!("/images/{}/push?tag={}", encode(repo), encode(image_tag));
        self.begin(true, &name, &registry, path, repo.to_owned(), ctx);
    }

    fn ask_cancel(&mut self, i: usize, ctx: &mut Ctx) {
        if let Some(t) = self.transfers.get(i).filter(|t| t.outcome.is_none() && !t.cancelling) {
            let what = if t.push { "push" } else { "pull" };
            ctx.confirm("cancel", format!("Stop the {what}"), vec![format!("Stop the {what} of {}?", t.name), "It is not finished.".to_owned()]);
            self.pending = Pending::Cancel(t.tag.clone());
        }
    }

    pub(super) fn cancel(&mut self, stream: &str, ctx: &mut Ctx) {
        if let Some(t) = self.transfers.iter_mut().find(|t| t.tag == stream && t.outcome.is_none() && !t.cancelling) {
            t.cancelling = true;
            ctx.stream_stop(t.tag.clone());
        }
    }

    /// The pulls and pushes that end with this UI: the engine drops one whose
    /// client is gone.
    pub(super) fn unfinished(&self) -> Option<String> {
        let mut open = self.transfers.iter().filter(|t| t.outcome.is_none());
        let first = open.next()?;
        Some(match open.count() {
            0 => format!("The {} of {} is not finished: it stops.", if first.push { "push" } else { "pull" }, first.name),
            more => format!("{} pulls and pushes are not finished: they stop.", more + 1),
        })
    }

    pub(super) fn cancel_latest(&mut self, ctx: &mut Ctx) {
        match self.transfers.iter().rposition(|t| t.outcome.is_none() && !t.push) {
            Some(i) => self.ask_cancel(i, ctx),
            None => ctx.toast(ToastKind::Info, "Nothing is being pulled"),
        }
    }

    pub(super) fn stream_event(&mut self, event: &Value, ctx: &mut Ctx) {
        let Some(t) = self.transfers.iter_mut().find(|t| event["tag"] == t.tag.as_str()) else { return };
        if event["done"] != true {
            t.line(&event["line"]);
            return;
        }
        let verb = if t.push { "Push" } else { "Pull" };
        t.outcome = Some(if event["cancelled"] == true {
            Outcome::Cancelled
        } else if let Some(e) = event["error"].as_str() {
            Outcome::Failed(clean(e))
        } else {
            Outcome::Done
        });
        match &t.outcome {
            Some(Outcome::Done) => ctx.toast(ToastKind::Ok, format!("{verb} of {} done", t.name)),
            Some(Outcome::Failed(e)) => ctx.toast(ToastKind::Error, format!("{verb} of {} failed: {e}", t.name)),
            _ => ctx.toast(ToastKind::Info, format!("{verb} of {} cancelled", t.name)),
        }
        ctx.send("refresh", Value::Null);
    }

    pub(super) fn transfers_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let Some(at) = self.watching else { return false };
        let last = self.transfers.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('T') => self.watching = None,
            KeyCode::Down | KeyCode::Char('j') => self.watching = Some((at + 1).min(last)),
            KeyCode::Up | KeyCode::Char('k') => self.watching = Some(at.saturating_sub(1)),
            KeyCode::Char('x' | 'c') => {
                if self.transfers.get(at).is_some_and(|t| t.outcome.is_none()) {
                    self.ask_cancel(at, ctx);
                } else if at < self.transfers.len() {
                    self.transfers.remove(at);
                    self.watching = (!self.transfers.is_empty()).then(|| at.min(self.transfers.len() - 1));
                }
            }
            KeyCode::Char('C') => {
                self.transfers.retain(|t| t.outcome.is_none());
                self.watching = (!self.transfers.is_empty()).then_some(0);
            }
            KeyCode::PageDown | KeyCode::PageUp => {
                self.layer_scroll.key(key);
            }
            _ => return false,
        }
        true
    }

    /// The lines under the list while something is being pulled or pushed.
    pub(super) fn strip_height(&self, height: u16) -> u16 {
        let n = self.running().count().min(3) as u16;
        if height > n + 8 { n } else { 0 }
    }

    pub(super) fn render_strip(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        for (row, t) in self.running().take(area.height as usize).enumerate() {
            let y = area.y + row as u16;
            let (state, tone) = t.state(theme);
            let used = put(buf, area.x + 1, y, area.width / 2, &t.head(), Style::new(), theme);
            put(buf, area.x + used + 3, y, area.width.saturating_sub(used + 4), &state, theme.fg(tone), theme);
        }
    }

    pub(super) fn render_transfers(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let inside = panel(area, buf, theme, "Pulls and pushes", focused);
        if inside.width < 10 || inside.height < 3 {
            return;
        }
        let Some(at) = self.watching.filter(|&a| a < self.transfers.len()) else {
            put(buf, inside.x + 1, inside.y, inside.width - 2, "Nothing here. Esc goes back.", theme.fg(Tone::Muted), theme);
            return;
        };
        let x = inside.x + 1;
        let cells = inside.width - 2;
        let shown = self.transfers.len().min(5);
        let first = at.saturating_sub(shown - 1);
        for (row, (i, t)) in self.transfers.iter().enumerate().skip(first).take(shown).enumerate() {
            let y = inside.y + row as u16;
            let style = if i == at { theme.selected(focused) } else { Style::new() };
            buf.set_style(Rect::new(inside.x, y, inside.width, 1), style);
            let (state, tone) = t.state(theme);
            let used = put(buf, x, y, cells * 3 / 5, &t.head(), style, theme);
            put(buf, x + used + 2, y, cells.saturating_sub(used + 2), &state, style.patch(theme.fg(tone)), theme);
        }
        let t = &self.transfers[at];
        let mut lines: Vec<Line<'_>> = Vec::new();
        // A failure in full, wrapped.
        if let Some(Outcome::Failed(e)) = &t.outcome {
            lines.push(Line::styled(e.clone(), theme.fg(Tone::Err)));
        }
        lines.push(Line::styled(t.head(), theme.bold(Tone::Light)));
        for l in &t.layers {
            let done = if l.total > 0.0 { l.got / l.total } else { f64::from(u8::from(l.status == "Pushed")) };
            let amount = if l.total > 0.0 { format!("{} of {}", bytes(l.got), bytes(l.total)) } else { String::new() };
            lines.push(Line::from(vec![
                Span::styled(format!("{:<13}", l.id), theme.fg(Tone::Muted)),
                Span::raw(format!("{:<21}", l.status)),
                Span::styled(format!("{} ", gauge(done, 16, theme)), theme.fg(if done >= 1.0 { Tone::Ok } else { Tone::Light })),
                Span::styled(amount, theme.fg(Tone::Faint)),
            ]));
        }
        lines.extend(t.notes.iter().map(|n| Line::styled(n.clone(), theme.fg(Tone::Muted))));
        let top = inside.y + shown as u16 + 1;
        if top < inside.bottom() {
            self.layer_scroll.wrap = true;
            self.layer_scroll.render(Rect::new(x, top, cells, inside.bottom() - top), buf, &lines);
        }
    }

    pub(super) fn render_search(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let Some(s) = &self.search else { return };
        let title = match &s.tags {
            Some(t) => format!("Tags of {}", clean(&t.name)),
            None => "Pull an image".to_owned(),
        };
        let inside = panel(area, buf, theme, &title, focused);
        if inside.width < 10 || inside.height < 4 {
            return;
        }
        let x = inside.x + 1;
        let cells = inside.width - 2;
        let cursor = theme.glyph("▏", "_");
        let typed = match &s.tags {
            Some(t) => format!("filter: {}{cursor}", t.filter),
            None => format!("name: {}{cursor}", s.query),
        };
        put(buf, x, inside.y, cells, &typed, theme.fg(Tone::Light), theme);
        let body = Rect::new(x, inside.y + 2, cells, inside.height - 2);
        let row = |buf: &mut Buffer, y: u16, selected: bool| {
            let style = if selected { theme.selected(focused) } else { Style::new() };
            buf.set_style(Rect::new(inside.x, y, inside.width, 1), style);
            style
        };
        let room = body.height.saturating_sub(1) as usize;
        let note = if let Some(t) = &s.tags {
            let tags = s.shown_tags();
            let top = t.at.saturating_sub(room.saturating_sub(1));
            for (n, (i, tag)) in tags.iter().enumerate().skip(top).take(room).enumerate() {
                let y = body.y + n as u16;
                let style = row(buf, y, i == t.at);
                put(buf, body.x, y, body.width, &clean(tag), style, theme);
            }
            match s.lists.get(&t.name) {
                None => Some(("Asking for the tags…".to_owned(), Tone::Muted)),
                Some(Err(e)) => Some((format!("No tags: {e}. Type one and press Enter."), Tone::Err)),
                Some(Ok(_)) if tags.is_empty() && t.filter.is_empty() => Some(("No tags. Type one and press Enter.".to_owned(), Tone::Muted)),
                Some(Ok(_)) if tags.is_empty() => Some((format!("No such tag listed: Enter pulls :{} as typed.", clean(&t.filter)), Tone::Muted)),
                Some(Ok(_)) => None,
            }
        } else {
            let rows = s.names();
            let top = s.at.saturating_sub(room.saturating_sub(1));
            let name_cells = (cells * 2 / 5).clamp(16, 44);
            for (n, (i, hit)) in rows.iter().enumerate().skip(top).take(room).enumerate() {
                let y = body.y + n as u16;
                let style = row(buf, y, i == s.at);
                match hit {
                    None => {
                        put(buf, body.x, y, body.width, &format!("Pull exactly: {}", s.query), style.patch(theme.fg(Tone::Accent)), theme);
                    }
                    Some(h) => {
                        let mark = if h.official { theme.glyph("✓ ", "* ") } else { "  " };
                        put(buf, body.x, y, 2, mark, style.patch(theme.fg(Tone::Ok)), theme);
                        put(buf, body.x + 2, y, name_cells, &clean(&h.name), style, theme);
                        let stars = format!("{}{}", theme.glyph("★", "stars "), h.stars);
                        put(buf, body.x + 3 + name_cells, y, 10, &stars, style.patch(theme.fg(Tone::Faint)), theme);
                        let from = body.x + 14 + name_cells;
                        put(buf, from, y, body.right().saturating_sub(from), &h.description, style.patch(theme.fg(Tone::Muted)), theme);
                    }
                }
            }
            match s.hits.get(&s.asked) {
                _ if s.query.is_empty() => Some(("Type a name to search Docker Hub, or a full reference such as ghcr.io/owner/app:1.".to_owned(), Tone::Muted)),
                _ if s.query.trim() != s.asked => Some(("Searching…".to_owned(), Tone::Muted)),
                None => Some(("Searching…".to_owned(), Tone::Muted)),
                Some(Err(e)) => Some((format!("Search failed: {e}"), Tone::Err)),
                Some(Ok(hits)) if hits.is_empty() => Some(("Nothing on Docker Hub by that name.".to_owned(), Tone::Muted)),
                Some(Ok(_)) => None,
            }
        };
        if let Some((note, tone)) = note {
            put(buf, x, inside.bottom() - 1, cells, &note, theme.fg(tone), theme);
        }
    }
}
