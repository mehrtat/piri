//! Images: the list grouped by repository; pull and Docker Hub search
//! (images_pull.rs), one image's overview, layers, vulnerability scan and
//! inspect (images_detail.rs), run as a container (images_run.rs), tag, push,
//! remove and prune.
//!
//! The helpers at the top are shared with the volumes and networks screens.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use serde_json::{Value, json};

use super::{Action, Ctx, Field, Menu, Screen, Theme, ToastKind, Tone};
use crate::tui::text::{bytes, clean, clean_lines};
use crate::tui::widgets::{Cell, Column, Row, Table, TextView, gauge, panel, put, tabs};

#[path = "images_detail.rs"]
mod detail;
#[path = "images_pull.rs"]
mod pull;
#[path = "images_run.rs"]
mod run;

use detail::{Detail, INSPECT, SCAN, Scan};
use pull::{Search, Transfer};
use run::RunForm;
pub(super) use run::words;

/// From this width the detail is beside the list; below it, from this height,
/// under it; else it opens over the list.
pub(super) const WIDE: u16 = 120;
pub(super) const TALL: u16 = 28;

/// A value for a query string or a path of the engine's API.
pub(super) fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~:/@".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The engine's string, cleaned for the screen.
pub(super) fn text_of(v: &Value) -> String {
    clean(v.as_str().unwrap_or(""))
}

pub(super) fn short_id(id: &str) -> String {
    clean(&id.strip_prefix("sha256:").unwrap_or(id).chars().take(12).collect::<String>())
}

/// Seconds since the epoch as "3 days", and the same as a number to sort by.
pub(super) fn age(since: f64, now: SystemTime) -> (String, f64) {
    let now = now.duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    if since <= 0.0 {
        return (String::new(), 0.0);
    }
    let old = (now - since).max(0.0);
    let (n, unit) = match old {
        o if o < 3600.0 => ((o / 60.0).floor(), "min"),
        o if o < 86_400.0 => ((o / 3600.0).floor(), "h"),
        o if o < 60.0 * 86_400.0 => ((o / 86_400.0).floor(), "d"),
        o if o < 730.0 * 86_400.0 => ((o / (30.0 * 86_400.0)).floor(), "mo"),
        o => ((o / (365.0 * 86_400.0)).floor(), "y"),
    };
    (format!("{n:.0} {unit}"), old)
}

/// `2026-12-27 10:11` (UTC).
pub(super) fn date(secs: u64) -> String {
    let t = crate::daemon::time::rfc3339(UNIX_EPOCH + Duration::from_secs(secs));
    t.chars().take(16).map(|c| if c == 'T' { ' ' } else { c }).collect()
}

/// Whether a value is kept off the screen until asked for.
pub(super) fn secret(name: &str, value: &str) -> bool {
    let name = name.to_ascii_uppercase();
    ["PASS", "SECRET", "TOKEN", "KEY", "PWD", "CREDENTIAL", "AUTH", "PRIVATE", "DSN", "COOKIE", "SALT", "SIGNATURE", "WEBHOOK"].iter().any(|w| name.contains(w))
        // A password inside an address: scheme://user:password@host.
        || value.split_once("://").is_some_and(|(_, rest)| rest.split('/').next().is_some_and(|authority| authority.contains(':') && authority.contains('@')))
}

pub(super) fn dots(theme: &Theme) -> &'static str {
    theme.glyph("••••••••", "********")
}

/// What a container holds on to: its image, volumes and networks.
#[derive(Debug, Default, Clone)]
pub(super) struct Holder {
    pub id: String,
    /// Cleaned, for showing.
    pub name: String,
    /// Running or paused: removing what it holds would take it down.
    pub live: bool,
    pub image: String,
    /// Volume name as the engine gave it, where it is mounted, writable.
    pub volumes: Vec<(String, String, bool)>,
    /// Network name as the engine gave it, and the container's address on it.
    pub networks: Vec<(String, String)>,
}

/// The containers of a "lists" event, without the engine's own probes.
pub(super) fn holders(lists: &Value) -> Vec<Holder> {
    lists["containers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| !c["Labels"]["io.kiri.probe"].is_string())
        .map(|c| {
            let id = c["Id"].as_str().unwrap_or("").to_owned();
            let name = c["Names"][0].as_str().unwrap_or("").trim_start_matches('/');
            Holder {
                name: if name.is_empty() { short_id(&id) } else { clean(name) },
                live: matches!(c["State"].as_str(), Some("running" | "paused" | "restarting")),
                image: c["ImageID"].as_str().unwrap_or("").to_owned(),
                volumes: c["Mounts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|m| m["Type"] == "volume")
                    .filter_map(|m| Some((m["Name"].as_str()?.to_owned(), text_of(&m["Destination"]), m["RW"] != false)))
                    .collect(),
                networks: c["NetworkSettings"]["Networks"].as_object().into_iter().flatten().map(|(n, e)| (n.clone(), text_of(&e["IPAddress"]))).collect(),
                id,
            }
        })
        .collect()
}

/// `repo:tag` or `repo@digest` in two.
pub(super) fn split_reference(reference: &str) -> (&str, &str) {
    if let Some((repo, digest)) = reference.split_once('@') {
        return (repo, digest);
    }
    match reference.rsplit_once(':') {
        Some((repo, tag)) if !tag.contains('/') => (repo, tag),
        _ => (reference, ""),
    }
}

/// One name of one image: a row of the list.
#[derive(Debug, Clone, Default)]
struct Entry {
    /// The row's id in the table.
    key: String,
    id: String,
    /// What the engine knows it by: the tag, the digest reference, or the ID.
    reference: String,
    repo: String,
    tag: String,
    size: f64,
    created: f64,
    /// No name at all: what "prune dangling" removes.
    untagged: bool,
}

fn entries(lists: &Value) -> Vec<Entry> {
    let mut all: Vec<Entry> = Vec::new();
    for i in lists["images"].as_array().into_iter().flatten() {
        let id = i["Id"].as_str().unwrap_or("").to_owned();
        let named = |key: &str| -> Vec<String> { i[key].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|r| !r.starts_with("<none>")).map(str::to_owned).collect() };
        let mut refs = named("RepoTags");
        if refs.is_empty() {
            refs = named("RepoDigests");
        }
        let untagged = refs.is_empty();
        if untagged {
            refs.push(id.clone());
        }
        for reference in refs {
            let (repo, tag) = if untagged { ("", "") } else { split_reference(&reference) };
            all.push(Entry {
                key: format!("{id}\u{1}{reference}"),
                id: id.clone(),
                repo: if untagged { "<untagged>".to_owned() } else { clean(repo) },
                tag: if tag.starts_with("sha256:") { format!("@{}", short_id(tag)) } else { clean(tag) },
                size: i["Size"].as_f64().unwrap_or(0.0),
                created: i["Created"].as_f64().unwrap_or(0.0),
                untagged,
                reference,
            });
        }
    }
    all.sort_by(|a, b| (a.untagged, &a.repo, &a.tag).cmp(&(b.untagged, &b.repo, &b.tag)));
    all
}

/// What removing these names takes with it.
#[derive(Debug, Default, Clone, PartialEq)]
struct Removal {
    /// Each name, with the stopped containers that go before it.
    names: Vec<(String, Vec<String>)>,
    /// Running containers, killed and removed first: (ID, name).
    running: Vec<(String, String)>,
    /// Names of the stopped containers, for the question.
    stopped: Vec<String>,
    /// Names whose image stays, having another name.
    untag_only: Vec<String>,
}

/// An image goes when every name of it does; then its containers go too.
fn removal(entries: &[Entry], holders: &[Holder], keys: &[String]) -> Removal {
    let chosen: Vec<&Entry> = keys.iter().filter_map(|k| entries.iter().find(|e| &e.key == k)).collect();
    let goes = |id: &str| entries.iter().filter(|e| e.id == id).all(|e| chosen.iter().any(|c| c.key == e.key));
    let mut out = Removal::default();
    let mut seen = HashSet::new();
    for e in &chosen {
        let mut stopped = Vec::new();
        if goes(&e.id) {
            for h in holders.iter().filter(|h| h.image == e.id) {
                if !h.live {
                    stopped.push(h.id.clone());
                }
                if seen.insert(h.id.clone()) {
                    if h.live {
                        out.running.push((h.id.clone(), h.name.clone()));
                    } else {
                        out.stopped.push(h.name.clone());
                    }
                }
            }
        } else {
            out.untag_only.push(e.reference.clone());
        }
        out.names.push((e.reference.clone(), stopped));
    }
    out
}

/// What a dialog that is open is about.
#[derive(Debug, Default)]
enum Pending {
    #[default]
    Nothing,
    Remove(Removal),
    Force(Vec<String>),
    /// Repository and tag.
    Push(String, String),
    /// The stream of a pull or push.
    Cancel(String),
    Tag(String),
    /// The image and the scan whose SBOM is to be saved.
    Sbom(String, u64),
}

/// The names waiting for the running containers to be gone.
#[derive(Debug, Default)]
struct Forcing {
    waiting: HashSet<String>,
    names: Vec<(String, Vec<String>)>,
}

#[derive(Debug)]
pub struct Images {
    table: Table,
    entries: Vec<Entry>,
    holders: Vec<Holder>,
    loaded: bool,
    /// The engine says it is stopped: what is listed may be old.
    stopped: bool,
    visible: bool,
    wide: bool,
    /// Keys go to the detail, not the list.
    inside: bool,
    detail: Option<Detail>,
    /// Scan state by image name: kept while the detail is closed.
    scans: HashMap<String, Scan>,
    search: Option<Search>,
    transfers: Vec<Transfer>,
    /// The transfers view is open, on this one.
    watching: Option<usize>,
    started: usize,
    layer_scroll: TextView,
    run: Option<RunForm>,
    pending: Pending,
    forcing: Forcing,
    secrets: bool,
    tab_spots: Vec<(Rect, usize)>,
    list_area: Rect,
}

impl Default for Images {
    fn default() -> Images {
        Images {
            table: Table::new(vec![
                Column::new("TAG", 10).grow(3),
                Column::new("ID", 12).optional(3),
                Column::new("SIZE", 7).right().optional(1),
                Column::new("CREATED", 7).optional(4),
                Column::new("USED BY", 9).grow(2).optional(2),
            ]),
            entries: Vec::new(),
            holders: Vec::new(),
            loaded: false,
            stopped: false,
            visible: false,
            wide: false,
            inside: false,
            detail: None,
            scans: HashMap::new(),
            search: None,
            transfers: Vec::new(),
            watching: None,
            started: 0,
            layer_scroll: TextView::default(),
            run: None,
            pending: Pending::Nothing,
            forcing: Forcing::default(),
            secrets: false,
            tab_spots: Vec::new(),
            list_area: Rect::default(),
        }
    }
}

impl Images {
    fn entry(&self, key: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.key == key)
    }

    /// The one image a single-image action is about.
    fn current(&self) -> Option<&Entry> {
        match &self.detail {
            Some(d) if self.inside => self.entry(&d.key),
            _ => self.table.current_id().and_then(|k| self.entry(k)),
        }
    }

    fn targets(&self) -> Vec<String> {
        match &self.detail {
            Some(d) if self.inside => vec![d.key.clone()],
            _ => self.table.targets(),
        }
    }

    fn used_by(&self, id: &str) -> Vec<String> {
        self.holders.iter().filter(|h| h.image == id).map(|h| h.name.clone()).collect()
    }

    fn redraw_rows(&mut self) {
        let now = SystemTime::now();
        let rows: Vec<Row> = self
            .entries
            .iter()
            .map(|e| {
                let users = self.used_by(&e.id).join(", ");
                let (created, old) = age(e.created, now);
                let tag = if e.untagged { short_id(&e.id) } else { e.tag.clone() };
                Row {
                    id: e.key.clone(),
                    group: e.repo.clone(),
                    search: format!("{} {} {users}", clean(&e.reference), e.id),
                    cells: vec![
                        Cell::new(tag).tone(if e.untagged { Tone::Muted } else { Tone::Normal }),
                        Cell::new(short_id(&e.id)).tone(Tone::Muted),
                        Cell::new(bytes(e.size)).number(e.size),
                        Cell::new(created).number(old),
                        Cell::new(users).tone(Tone::Light),
                    ],
                }
            })
            .collect();
        self.table.set_rows(rows);
    }

    fn lists(&mut self, event: &Value, ctx: &mut Ctx) {
        if event["images"].is_array() {
            self.loaded = true;
            self.entries = entries(event);
        }
        self.holders = holders(event);
        self.redraw_rows();
        self.follow(ctx);
    }

    /// Beside the list, the detail follows the cursor; one that is gone closes.
    fn follow(&mut self, ctx: &mut Ctx) {
        if self.detail.as_ref().is_some_and(|d| self.entry(&d.key).is_none()) {
            self.detail = None;
            self.inside = false;
        }
        if !self.visible || !self.wide || self.inside {
            return;
        }
        let Some(key) = self.table.current_id().map(str::to_owned) else { return };
        let tab = self.detail.as_ref().map_or(0, |d| d.tab);
        if self.detail.as_ref().is_none_or(|d| d.key != key) {
            self.open(&key, tab, ctx);
        }
    }

    fn ask_remove(&mut self, ctx: &mut Ctx) {
        let what = removal(&self.entries, &self.holders, &self.targets());
        if what.names.is_empty() {
            ctx.toast(ToastKind::Info, "No image to remove");
            return;
        }
        let n = what.names.len();
        let mut body = vec![format!("Remove {n} image name{}? A removed image has to be pulled or built again.", if n == 1 { "" } else { "s" })];
        body.extend(what.names.iter().map(|(name, _)| {
            let kept = if what.untag_only.contains(name) { " (only this name: the image has others)" } else { "" };
            format!("  {}{kept}", clean(name))
        }));
        // The containers come first in the list: a long one is cut at the end.
        let mut lost = Vec::new();
        if !what.running.is_empty() {
            lost.push("In use. These RUNNING containers are killed and removed, with their anonymous volumes:".to_owned());
            lost.extend(what.running.iter().map(|(_, name)| format!("  {name}")));
        }
        if !what.stopped.is_empty() {
            lost.push("These stopped containers made from it are removed too:".to_owned());
            lost.extend(what.stopped.iter().map(|name| format!("  {name}")));
        }
        body.splice(1..1, lost);
        let title = if what.running.is_empty() { "Remove" } else { "Force remove" };
        self.pending = Pending::Remove(what);
        ctx.confirm("remove", title, body);
    }

    /// The engine refuses to remove when it cannot check every container;
    /// this is `docker rmi --force`.
    fn ask_force(&mut self, ctx: &mut Ctx) {
        let names: Vec<String> = self.targets().iter().filter_map(|k| self.entry(k)).map(|e| e.reference.clone()).collect();
        if names.is_empty() {
            return;
        }
        let mut body = vec!["Remove without the engine's check that no container needs it:".to_owned()];
        body.extend(names.iter().map(|n| format!("  {}", clean(n))));
        self.pending = Pending::Force(names);
        ctx.confirm("force", "Force remove", body);
    }

    fn ask_prune(&mut self, all: bool, ctx: &mut Ctx) {
        let unused: Vec<&Entry> = self.entries.iter().filter(|e| (all || e.untagged) && !self.holders.iter().any(|h| h.image == e.id)).collect();
        if unused.is_empty() {
            ctx.toast(ToastKind::Info, if all { "No unused image" } else { "No dangling image" });
            return;
        }
        let ids: BTreeSet<&str> = unused.iter().map(|e| e.id.as_str()).collect();
        let total: f64 = ids.iter().filter_map(|id| unused.iter().find(|e| e.id == *id)).map(|e| e.size).sum();
        let what = if all { "no container uses" } else { "with no name" };
        let mut body = vec![format!("Remove the {} image{} {what} (up to {})? They have to be pulled or built again.", ids.len(), if ids.len() == 1 { "" } else { "s" }, bytes(total))];
        body.extend(unused.iter().map(|e| format!("  {}", if e.untagged { short_id(&e.id) } else { clean(&e.reference) })));
        ctx.confirm(if all { "prune-all" } else { "prune-dangling" }, "Prune images", body);
    }

    fn ask_tag(&mut self, ctx: &mut Ctx) {
        let Some(e) = self.current() else { return };
        let (reference, start) = (e.reference.clone(), if e.untagged { String::new() } else { e.reference.split('@').next().unwrap_or("").to_owned() });
        let title = format!("Tag {}", clean(&reference));
        self.pending = Pending::Tag(reference);
        ctx.prompt("tag", title, vec![Field::new("New name (repository:tag)", start)]);
    }

    fn ask_push(&mut self, ctx: &mut Ctx) {
        let Some(e) = self.current() else { return };
        if e.untagged || e.reference.contains('@') {
            ctx.toast(ToastKind::Info, "Tag it with a repository name first (t)");
            return;
        }
        let Ok(r) = kiri_image::Reference::parse(&e.reference) else {
            ctx.toast(ToastKind::Error, "Not a name a registry takes");
            return;
        };
        let (repo, tag) = split_reference(&e.reference);
        let body = vec![
            format!("Upload {} to {}.", clean(&e.reference), clean(&r.registry)),
            format!("{} can be sent over the network. Whoever may read that repository can then pull it.", bytes(e.size)),
            "Sign in first if the registry asks for it (piri login).".to_owned(),
        ];
        self.pending = Pending::Push(repo.to_owned(), tag.to_owned());
        ctx.confirm("push", "Push", body);
    }

    fn copy_name(&self, ctx: &mut Ctx) {
        if let Some(e) = self.current() {
            ctx.copy(e.reference.clone());
        }
    }

    /// The actions the list and the detail share.
    fn action_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        match key.code {
            KeyCode::Char('p') => self.search = Some(Search::default()),
            KeyCode::Char('R') => self.ask_run(ctx),
            KeyCode::Char('t') => self.ask_tag(ctx),
            KeyCode::Char('u') => self.ask_push(ctx),
            KeyCode::Char('d') | KeyCode::Delete => self.ask_remove(ctx),
            KeyCode::Char('X') => self.ask_force(ctx),
            KeyCode::Char('z') => self.ask_prune(false, ctx),
            KeyCode::Char('Z') => self.ask_prune(true, ctx),
            KeyCode::Char('v') => self.show_tab(SCAN, ctx),
            KeyCode::Char('i') => self.show_tab(INSPECT, ctx),
            KeyCode::Char('T') if !self.transfers.is_empty() => self.watching = Some(self.transfers.len() - 1),
            KeyCode::Char('c') => self.cancel_latest(ctx),
            _ => return false,
        }
        true
    }

    fn show_tab(&mut self, tab: usize, ctx: &mut Ctx) {
        let Some(key) = self.current().map(|e| e.key.clone()) else { return };
        self.inside = true;
        self.open(&key, tab, ctx);
    }

    fn answer(&mut self, event: &Value, ctx: &mut Ctx) {
        let Some(tag) = event["tag"].as_str().and_then(|t| t.strip_prefix("images:")) else { return };
        let ok = event["ok"] == true;
        let (kind, rest) = tag.split_once(':').unwrap_or((tag, ""));
        match kind {
            "inspect" | "layers" | "scans" | "scan" => self.detail_answer(kind, rest, event, ctx),
            "create" | "start" | "undo" => self.run_answer(kind, rest, event, ctx),
            "tag" if ok => {
                ctx.toast(ToastKind::Ok, format!("Tagged {}", clean(rest)));
                ctx.send("refresh", Value::Null);
            }
            "force" if ok => {
                ctx.toast(ToastKind::Ok, format!("Removed {}", clean(rest)));
                ctx.send("refresh", Value::Null);
            }
            "kill" => {
                if !ok {
                    // Not gone, so the image stays: the app has said why.
                    self.forcing = Forcing::default();
                } else if self.forcing.waiting.remove(rest) && self.forcing.waiting.is_empty() {
                    for (name, with) in std::mem::take(&mut self.forcing.names) {
                        ctx.send("rmi", json!({"name": name, "value": with}));
                    }
                }
            }
            "prune" if ok => {
                let n = event["body"]["ImagesDeleted"].as_array().map_or(0, |a| a.iter().filter(|v| v.get("Untagged").is_some()).count());
                ctx.toast(ToastKind::Ok, format!("Removed {n} image name{}, freed {}", if n == 1 { "" } else { "s" }, bytes(event["body"]["SpaceReclaimed"].as_f64().unwrap_or(0.0))));
                ctx.send("refresh", Value::Null);
            }
            _ => {}
        }
    }

    fn render_list(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let ids: BTreeSet<&str> = self.entries.iter().map(|e| e.id.as_str()).collect();
        let total: f64 = ids.iter().filter_map(|id| self.entries.iter().find(|e| e.id == *id)).map(|e| e.size).sum();
        let mut title = if self.loaded { format!("Images {}, {}", ids.len(), bytes(total)) } else { "Images".to_owned() };
        if self.stopped {
            title += ", engine stopped";
        }
        if self.table.marked() > 0 {
            title += &format!(", {} marked", self.table.marked());
        }
        let inside = panel(area, buf, theme, &title, focused);
        let empty = if self.stopped { "The engine is stopped." } else if self.loaded { "No images. p searches and pulls one." } else { "Waiting for the engine…" };
        self.table.render(inside, buf, theme, focused && !self.inside, empty);
    }
}

impl Screen for Images {
    fn id(&self) -> &'static str {
        "images"
    }
    fn title(&self) -> &'static str {
        "Images"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        self.redraw_rows();
        self.follow(ctx);
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        // Pulls, pushes and scans are work asked for: they go on.
        self.visible = false;
        self.run = None;
        if !self.wide {
            self.inside = false;
            self.detail = None;
        }
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        self.search_tick(ctx);
        self.follow(ctx);
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        match kind {
            "state" => self.stopped = event["state"] == "stopped",
            "lists" => self.lists(event, ctx),
            "tui-api" => self.answer(event, ctx),
            "tui-stream" => self.stream_event(event, ctx),
            "tui-saved" if event["tag"] == "images:sbom" => match event["error"].as_str() {
                Some(e) => ctx.toast(ToastKind::Error, format!("Could not save the SBOM: {}", clean(e))),
                None => ctx.toast(ToastKind::Ok, format!("Saved the SBOM to {}", text_of(&event["file"]))),
            },
            "hub" => self.hub_event(event),
            "needs" => self.needs_event(event, ctx),
            "scanprogress" => {
                let scan = self.scans.entry(event["name"].as_str().unwrap_or("").to_owned()).or_default();
                scan.running = Some((text_of(&event["phase"]), event["pct"].as_u64().unwrap_or(0).min(100)));
            }
            "scanresult" => self.scan_result(event, ctx),
            "removed" => {
                let name = text_of(&event["name"]);
                ctx.toast(ToastKind::Ok, if event["deleted"] == true { format!("Removed {name}") } else { format!("Untagged {name}; the image has other names") });
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if self.search.is_some() {
            return self.search_key(key, ctx);
        }
        if self.watching.is_some() {
            return self.transfers_key(key, ctx);
        }
        if self.inside {
            return self.detail_key(key, ctx);
        }
        match key.code {
            // Enter opens the menu (`menu`), whose first line is this.
            KeyCode::Right | KeyCode::Char('l') => self.show_tab(self.detail.as_ref().map_or(0, |d| d.tab), ctx),
            KeyCode::Char(c @ '1'..='4') if self.wide => self.select_tab(c as usize - '1' as usize, ctx),
            KeyCode::Char('y') => self.copy_name(ctx),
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

    fn on_paste(&mut self, text: &str, ctx: &mut Ctx) {
        self.search_paste(text, ctx);
    }

    fn on_mouse(&mut self, m: MouseEvent, ctx: &mut Ctx) {
        let inside = |r: Rect| m.column >= r.x && m.column < r.right() && m.row >= r.y && m.row < r.bottom();
        let click = m.kind == MouseEventKind::Down(MouseButton::Left);
        if self.search.is_some() || self.watching.is_some() {
            return;
        }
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
            d.text.mouse(m);
        }
    }

    fn on_filter(&mut self, filter: &str) {
        self.inside = false;
        self.table.set_filter(filter);
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        match (tag, std::mem::take(&mut self.pending)) {
            ("remove", Pending::Remove(what)) => {
                if what.running.is_empty() {
                    for (name, with) in what.names {
                        ctx.send("rmi", json!({"name": name, "value": with}));
                    }
                } else {
                    for (id, _) in &what.running {
                        ctx.api("DELETE", format!("/containers/{}?force=1&v=1", encode(id)), None, format!("images:kill:{id}"));
                    }
                    self.forcing = Forcing { waiting: what.running.into_iter().map(|(id, _)| id).collect(), names: what.names };
                }
                self.table.clear_marks();
            }
            ("force", Pending::Force(names)) => {
                for name in names {
                    ctx.api("DELETE", format!("/images/{}?force=1", encode(&name)), None, format!("images:force:{name}"));
                }
                self.table.clear_marks();
            }
            ("push", Pending::Push(repo, image_tag)) => self.start_push(&repo, &image_tag, ctx),
            ("cancel", Pending::Cancel(stream)) => self.cancel(&stream, ctx),
            ("prune-dangling" | "prune-all", _) => {
                let filters = if tag == "prune-all" { r#"{"dangling":["false"]}"# } else { r#"{"dangling":["true"]}"# };
                ctx.api("POST", format!("/images/prune?filters={}", encode(filters)), None, "images:prune");
            }
            _ => {}
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        let first = values.first().map(|v| v.trim().to_owned()).unwrap_or_default();
        match tag {
            "tag" => {
                let Pending::Tag(source) = std::mem::take(&mut self.pending) else { return };
                if first.is_empty() || first == source {
                    return;
                }
                if first.contains('@') || kiri_image::Reference::parse(&first).is_err() {
                    ctx.toast(ToastKind::Error, "Not a repository:tag name");
                    return;
                }
                let (repo, new_tag) = split_reference(&first);
                let new_tag = if new_tag.is_empty() { "latest" } else { new_tag };
                ctx.api("POST", format!("/images/{}/tag?repo={}&tag={}", encode(&source), encode(repo), encode(new_tag)), None, format!("images:tag:{first}"));
            }
            "sbom" => {
                let Pending::Sbom(name, at) = std::mem::take(&mut self.pending) else { return };
                if !first.is_empty() {
                    ctx.save(format!("/kiri/images/sbom?name={}&at={at}", encode(&name)), first, "images:sbom");
                }
            }
            "run" => self.run_form(values, ctx),
            _ => {}
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        self.tab_spots.clear();
        self.list_area = Rect::default();
        if self.search.is_some() {
            self.render_search(area, buf, theme, focused);
            return;
        }
        if self.watching.is_some() {
            self.render_transfers(area, buf, theme, focused);
            return;
        }
        let strip = self.strip_height(area.height);
        let area = Rect::new(area.x, area.y, area.width, area.height - strip);
        let beside = area.width >= WIDE;
        self.wide = beside || (area.height + strip >= TALL && area.width >= 60);
        if !self.wide && self.inside {
            self.render_detail(area, buf, theme, focused);
        } else {
            let list = if beside {
                Rect::new(area.x, area.y, area.width - (area.width * 2 / 5).max(54), area.height)
            } else if self.wide {
                Rect::new(area.x, area.y, area.width, area.height / 2)
            } else {
                area
            };
            self.list_area = list;
            self.render_list(list, buf, theme, focused && !(self.wide && self.inside));
            if self.wide {
                let detail = if beside { Rect::new(list.right(), area.y, area.width - list.width, area.height) } else { Rect::new(area.x, list.bottom(), area.width, area.height - list.height) };
                self.render_detail(detail, buf, theme, focused && self.inside);
            }
        }
        if strip > 0 {
            self.render_strip(Rect::new(area.x, area.bottom(), area.width, strip), buf, theme);
        }
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        if self.search.is_some() {
            return vec![
                Action::new("Enter", KeyCode::Enter, "pull or pick a tag").hint(),
                Action::new("Tab", KeyCode::Tab, "tags of the name").hint(),
                Action::new("Esc", KeyCode::Esc, "back").hint(),
            ];
        }
        if self.watching.is_some() {
            return vec![
                Action::new("x", C('x'), "cancel, or clear a finished one").hint(),
                Action::new("C", C('C'), "clear all finished"),
                Action::new("Esc", KeyCode::Esc, "back").hint(),
            ];
        }
        let mut all = if self.inside {
            let mut all = vec![Action::new("Esc", KeyCode::Esc, "back").hint(), Action::new("Tab 1-4", KeyCode::Tab, "next tab").hint()];
            if self.detail.as_ref().is_some_and(|d| d.tab == SCAN) {
                all.extend([
                    Action::new("s", C('s'), "scan now").hint(),
                    Action::new("Enter", KeyCode::Enter, "advisory").hint(),
                    Action::new("h", C('h'), "earlier scans"),
                    Action::new("f", C('f'), "filter by severity"),
                    Action::new("F", C('F'), "only with a fix"),
                    Action::new("S", C('S'), "save SBOM to a file"),
                ]);
            }
            all.extend([Action::new("x", C('x'), "show or hide secrets"), Action::new("y", C('y'), "copy")]);
            all
        } else {
            vec![
                Action::new("Enter", KeyCode::Enter, "menu").hint(),
                Action::new("→", KeyCode::Right, "details"),
                Action::new("p", C('p'), "pull / search").hint(),
                Action::new("space", C(' '), "mark"),
                Action::new("a", C('a'), "mark all"),
                Action::new("o O", C('o'), "sort, reverse"),
                Action::new("y", C('y'), "copy name"),
            ]
        };
        all.extend([
            Action::new("R", C('R'), "run").hint(),
            Action::new("v", C('v'), "vulnerability scan").hint(),
            Action::new("i", C('i'), "inspect"),
            Action::new("t", C('t'), "tag"),
            Action::new("u", C('u'), "push"),
            Action::new("d", C('d'), "remove").hint(),
            Action::new("X", C('X'), "force remove"),
            Action::new("z", C('z'), "prune dangling"),
            Action::new("Z", C('Z'), "prune unused"),
            Action::new("T", C('T'), "pulls and pushes"),
            Action::new("c", C('c'), "cancel the latest pull"),
        ]);
        all
    }

    fn menu(&self, click: Option<(u16, u16)>) -> Option<Menu> {
        use KeyCode::Char as C;
        if self.search.is_some() || self.watching.is_some() || self.inside {
            return None;
        }
        let at = self.table.menu_spot(self.list_area, click)?;
        let about = self.table.targets();
        let chosen: Vec<&Entry> = about.iter().filter_map(|k| self.entry(k)).collect();
        let mut items = Vec::new();
        let title = match &chosen[..] {
            [] => return None,
            [e] => {
                // All but removing is of the row under the cursor.
                if self.table.current_id() == Some(e.key.as_str()) {
                    items.extend([
                        Action::new("→", KeyCode::Right, "Details"),
                        Action::new("R", C('R'), "Run"),
                        Action::new("v", C('v'), "Vulnerability scan"),
                        Action::new("i", C('i'), "Inspect"),
                        Action::new("t", C('t'), "Tag"),
                    ]);
                    if !e.untagged && !e.reference.contains('@') {
                        items.push(Action::new("u", C('u'), "Push"));
                    }
                    items.push(Action::new("y", C('y'), "Copy name"));
                }
                clean(&e.reference)
            }
            all => format!("{} images", all.len()),
        };
        items.extend([Action::new("d", C('d'), "Remove").danger(), Action::new("X", C('X'), "Force remove").danger()]);
        Some(Menu { title, about, at, items })
    }

    fn on_quit(&self) -> Option<String> {
        self.unfinished()
    }

    fn count(&self) -> Option<usize> {
        self.loaded.then(|| self.entries.iter().map(|e| e.id.as_str()).collect::<HashSet<_>>().len())
    }
}

#[cfg(test)]
#[path = "images_tests.rs"]
pub(super) mod tests;
