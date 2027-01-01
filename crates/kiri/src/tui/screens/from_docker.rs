//! From Docker: what the Docker Engine beside Piri has that Piri does not,
//! and bringing it over. A move stops containers in Docker, copies them with
//! their volumes and starts them in Piri (import/moving.rs); a copy leaves
//! Docker as it is. The message the other screens show about it is here too.

use std::collections::HashMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde_json::{Map, Value, json};

use super::page::{self, strings, text_of};
use super::{Action, Ctx, Menu, Screen, Theme, ToastKind, Tone};
use crate::tui::text::clean;
use crate::tui::widgets::{Cell, Column, Row, Table, put_line, wrap_words};

const TABS: [&str; 3] = ["Containers", "Images", "Volumes"];
/// The same as the backend names them.
const KINDS: [&str; 3] = ["containers", "images", "volumes"];
const CONTAINERS: usize = 0;
/// How long "not now" holds for the `docker` command, as in the window.
const SNOOZE_MS: u64 = 7 * 24 * 3600 * 1000;

#[derive(Debug, Clone, Default)]
struct Source {
    id: String,
    label: String,
    running: bool,
    denied: bool,
    stopped: bool,
}

/// A container, an image or a volume of the source.
#[derive(Debug, Clone, Default)]
struct Item {
    /// As the engine gave it, for what is sent back.
    name: String,
    /// Piri has it already.
    have: bool,
    // an image
    size: String,
    // a volume
    anonymous: bool,
    // a container
    image: String,
    state: String,
    running: bool,
    project: String,
    volumes: Vec<String>,
    networks: Vec<String>,
    ports: Vec<String>,
    joins: String,
    /// Why it cannot be moved.
    fixed: String,
    /// What it will not have in Piri.
    note: String,
}

impl Item {
    fn read(v: &Value) -> Item {
        Item {
            name: v["name"].as_str().unwrap_or("").to_owned(),
            have: v["have"] == true,
            size: text_of(&v["size"]),
            anonymous: v["anonymous"] == true,
            image: text_of(&v["image"]),
            state: text_of(&v["state"]),
            running: v["running"] == true,
            project: text_of(&v["project"]),
            volumes: strings(&v["volumes"]),
            networks: strings(&v["networks"]),
            ports: strings(&v["ports"]),
            joins: v["joins"].as_str().unwrap_or("").to_owned(),
            fixed: text_of(&v["fixed"]),
            note: text_of(&v["note"]),
        }
    }

    /// They move together or not at all (`groups` in import/moving.rs).
    fn tied(&self, other: &Item) -> bool {
        (!self.project.is_empty() && self.project == other.project) || self.volumes.iter().any(|v| other.volumes.contains(v)) || self.joins == other.name || other.joins == self.name
    }

    fn shown(&self) -> String {
        if self.anonymous { format!("{} (anonymous)", clean(self.name.get(..12).unwrap_or(&self.name))) } else { clean(&self.name) }
    }
}

/// Where the copy or the move of one thing is.
#[derive(Debug, Clone)]
struct Step {
    /// "waiting", "running", "done" or "error".
    state: String,
    word: String,
    since: Instant,
    /// Why it failed, or what to know of it.
    about: String,
}

/// A move that was cut off (a power cut, a kill), as the backend tells it.
#[derive(Debug, Clone)]
struct Unfinished {
    text: String,
    /// Putting it right starts containers in Docker again; else it is Piri
    /// that has them.
    back: bool,
}

#[derive(Debug, Default)]
struct Run {
    moving: bool,
    /// Not a move of its own: what an earlier one left is put right.
    recovering: bool,
    total: usize,
    done: usize,
    failed: usize,
}

#[derive(Debug)]
pub struct FromDocker {
    tab: page::Tabs,
    tables: [Table; 3],
    list_area: Rect,
    /// None until the backend has looked.
    sources: Option<Vec<Source>>,
    source: String,
    /// What the source has, by tab; None until it was read.
    items: Option<[Vec<Item>; 3]>,
    /// Why it could not be read.
    error: String,
    unfinished: Option<Unfinished>,
    steps: HashMap<(usize, String), Step>,
    run: Option<Run>,
    /// The containers the question on screen is about.
    pending: Vec<String>,
    visible: bool,
    asked_sources: bool,
    /// Docker's own context, Piri's, and the variable that decides instead.
    context: String,
    ours: String,
    pinned: String,
    /// The preferences are here, and what they say of the message.
    prefs: bool,
    offered: bool,
    seen: Map<String, Value>,
    snoozed_until: u64,
}

impl Default for FromDocker {
    fn default() -> FromDocker {
        FromDocker {
            tab: page::Tabs::default(),
            tables: [
                Table::new(vec![Column::new("NAME", 14).grow(2), Column::new("IMAGE", 12).grow(2).optional(1), Column::new("PORTS", 7).optional(2), Column::new("STATE", 20).grow(1)]),
                Table::new(vec![Column::new("IMAGE", 20).grow(3), Column::new("SIZE", 9).right(), Column::new("STATE", 16).grow(1)]),
                Table::new(vec![Column::new("VOLUME", 20).grow(3), Column::new("USED BY", 12).grow(2).optional(1), Column::new("STATE", 16).grow(1)]),
            ],
            list_area: Rect::default(),
            sources: None,
            source: String::new(),
            items: None,
            error: String::new(),
            unfinished: None,
            steps: HashMap::new(),
            run: None,
            pending: Vec::new(),
            visible: false,
            asked_sources: false,
            context: String::new(),
            ours: String::new(),
            pinned: String::new(),
            prefs: false,
            offered: false,
            seen: Map::new(),
            snoozed_until: 0,
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// "3 containers", "1 image".
fn many(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn joined(names: &[String]) -> String {
    names.iter().map(|n| clean(n)).collect::<Vec<_>>().join(", ")
}

/// docker's "187MB" in bytes.
fn size_of(text: &str) -> f64 {
    let split = text.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let scale = match unit {
        "kB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        _ => 1.0,
    };
    number.trim().parse::<f64>().unwrap_or(0.0) * scale
}

/// Bytes as docker writes them, to compare with its own list.
fn size_text(bytes: f64) -> String {
    if bytes >= 1e9 { format!("{:.1}GB", bytes / 1e9) } else { format!("{:.0}MB", (bytes / 1e6).max(1.0)) }
}

/// `lines`, each in as many rows as `width` makes of it.
fn lay(lines: &[Line<'static>], width: u16) -> Vec<Line<'static>> {
    lines
        .iter()
        .flat_map(|line| {
            let segments: Vec<(String, Style)> = line.spans.iter().map(|s| (s.content.to_string(), line.style.patch(s.style))).collect();
            wrap_words(&segments, width).into_iter().map(|row| Line::from(row.into_iter().map(|(t, s)| Span::styled(t, s)).collect::<Vec<_>>()))
        })
        .collect()
}

impl FromDocker {
    fn current_source(&self) -> Option<&Source> {
        self.sources.as_ref()?.iter().find(|s| s.id == self.source)
    }

    fn label(&self) -> &str {
        self.current_source().map_or("Docker Engine", |s| s.label.as_str())
    }

    fn of(&self, tab: usize) -> &[Item] {
        self.items.as_ref().map_or(&[], |i| &i[tab])
    }

    /// What Piri does not have. An anonymous volume comes with its container.
    fn missing(&self, tab: usize) -> impl Iterator<Item = &Item> {
        self.of(tab).iter().filter(|i| !i.have && !i.anonymous)
    }

    fn missing_total(&self) -> usize {
        (0..KINDS.len()).map(|t| self.missing(t).count()).sum()
    }

    /// `docker` in this account's shells does not reach Piri.
    fn docker_elsewhere(&self) -> bool {
        !self.context.is_empty() && self.context != self.ours
    }

    fn look(&mut self, ctx: &mut Ctx) {
        self.asked_sources = true;
        ctx.send("importsources", Value::Null);
    }

    fn read(&self, ctx: &mut Ctx) {
        // Unseen, it only needs the names: telling a volume that is full from
        // an empty one runs a container.
        ctx.send("inventory", json!({"name": self.source, "value": {"quick": !self.visible}}));
    }

    fn take_sources(&mut self, event: &Value, ctx: &mut Ctx) {
        let sources: Vec<Source> = event["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["absent"] != true)
            .map(|s| Source { id: s["id"].as_str().unwrap_or("").to_owned(), label: text_of(&s["label"]), running: s["running"] == true, denied: s["denied"] == true, stopped: s["stopped"] == true })
            .collect();
        let pick = sources.iter().find(|s| s.id == self.source).or_else(|| sources.iter().find(|s| s.running && !s.denied)).or_else(|| sources.iter().find(|s| s.running)).or_else(|| sources.first()).cloned();
        self.sources = Some(sources);
        self.unfinished = event["unfinished"]["text"].as_str().map(|t| Unfinished { text: clean(t), back: event["unfinished"]["back"] == true });
        let pick = pick.unwrap_or_default();
        if pick.id != self.source {
            self.items = None;
            self.source = pick.id;
        }
        if pick.running && !pick.denied {
            self.read(ctx);
        } else {
            self.items = None;
            self.error.clear();
        }
        self.redraw();
    }

    fn take_inventory(&mut self, event: &Value) {
        if let Some(why) = event["error"].as_str() {
            self.error = clean(why);
        } else if event["source"].as_str().is_none_or(|s| s == self.source) {
            self.error.clear();
            self.items = Some(KINDS.map(|k| event[k].as_array().into_iter().flatten().map(Item::read).collect()));
        }
        self.redraw();
    }

    fn redraw(&mut self) {
        for tab in 0..KINDS.len() {
            let rows = self.of(tab).iter().map(|i| self.row(tab, i)).collect();
            self.tables[tab].set_rows(rows);
        }
    }

    fn row(&self, tab: usize, i: &Item) -> Row {
        let state = self.state_cell(tab, i);
        let cells = match tab {
            CONTAINERS => vec![Cell::new(i.shown()), Cell::new(i.image.clone()).tone(Tone::Muted), Cell::new(joined(&i.ports)).tone(Tone::Light), state],
            1 => vec![Cell::new(i.shown()), Cell::new(i.size.clone()).number(size_of(&i.size)), state],
            _ => {
                let users: Vec<String> = self.of(CONTAINERS).iter().filter(|c| c.volumes.contains(&i.name)).map(|c| c.name.clone()).collect();
                vec![Cell::new(i.shown()).tone(if i.anonymous { Tone::Muted } else { Tone::Normal }), Cell::new(joined(&users)).tone(Tone::Light), state]
            }
        };
        Row { id: i.name.clone(), cells, group: i.project.clone(), search: String::new() }
    }

    fn state_cell(&self, tab: usize, i: &Item) -> Cell {
        if let Some(step) = self.steps.get(&(tab, i.name.clone())) {
            match step.state.as_str() {
                "waiting" => return Cell::new("waiting").tone(Tone::Muted),
                "running" => return Cell::new(format!("{} {}s", step.word, step.since.elapsed().as_secs())).tone(Tone::Warn),
                "error" => return Cell::new("failed, see below").tone(Tone::Err),
                _ => return Cell::new("in Piri").tone(Tone::Ok),
            }
        }
        if i.have {
            return Cell::new("in Piri").tone(Tone::Ok);
        }
        match tab {
            CONTAINERS if !i.fixed.is_empty() => Cell::new(format!("{}, cannot move", i.state)).tone(Tone::Warn),
            CONTAINERS => Cell::new(if i.running { format!("{} in Docker", i.state) } else { i.state.clone() }).tone(if i.running { Tone::Light } else { Tone::Muted }),
            _ => Cell::new("only in Docker").tone(Tone::Muted),
        }
    }

    /// The containers of `names` Piri lacks, each with all that cannot be
    /// left behind: the rest of its Compose project, who shares a volume with
    /// it, whose network it joins.
    fn together(&self, names: &[String]) -> Vec<Vec<&Item>> {
        let all: Vec<&Item> = self.of(CONTAINERS).iter().filter(|i| !i.have).collect();
        let mut out: Vec<Vec<&Item>> = Vec::new();
        for name in names {
            if out.iter().flatten().any(|i| i.name == *name) {
                continue;
            }
            let mut group: Vec<&Item> = all.iter().copied().filter(|i| i.name == *name).collect();
            loop {
                let more: Vec<&Item> = all.iter().copied().filter(|i| !group.iter().any(|g| g.name == i.name) && group.iter().any(|g| g.tied(i))).collect();
                if more.is_empty() {
                    break;
                }
                group.extend(more);
            }
            if !group.is_empty() {
                out.push(group);
            }
        }
        out
    }

    fn busy(&self, ctx: &mut Ctx) -> bool {
        if self.run.is_some() {
            ctx.toast(ToastKind::Info, "Something is being brought over already. Wait for it.");
        }
        self.run.is_some()
    }

    fn ask_move(&mut self, names: &[String], ctx: &mut Ctx) {
        if self.busy(ctx) {
            return;
        }
        let (stuck, go): (Vec<Vec<&Item>>, Vec<Vec<&Item>>) = self.together(names).into_iter().partition(|g| g.iter().any(|i| !i.fixed.is_empty()));
        let held: Vec<String> = stuck
            .iter()
            .filter_map(|g| {
                let why = g.iter().find(|i| !i.fixed.is_empty())?;
                let with: Vec<String> = g.iter().filter(|i| i.name != why.name).map(|i| i.name.clone()).collect();
                let with = if with.is_empty() { String::new() } else { format!(", and with it {}", joined(&with)) };
                Some(format!("Stays in Docker: {}{with}. {}", clean(&why.name), why.fixed))
            })
            .collect();
        let going: Vec<&Item> = go.into_iter().flatten().collect();
        if going.is_empty() {
            let why = if held.is_empty() { "Piri has every one of them already".to_owned() } else { held.join(" ") };
            return ctx.toast(ToastKind::Info, why);
        }
        let running = going.iter().filter(|i| i.running).count();
        let mut body = vec![format!("{} go from {} to Piri, with their images and volumes.", many(going.len(), "container"), self.label())];
        if running > 0 {
            body.push(format!("{running} running: stopped in Docker, copied, started in Piri. Down meanwhile; the images come first, so it is the time their volumes take."));
        }
        body.push("Nothing is deleted in Docker. What does not start in Piri is started in Docker again.".to_owned());
        let images: f64 = self.missing(1).filter(|i| going.iter().any(|c| c.image == i.name || format!("{}:latest", c.image) == i.name)).map(|i| size_of(&i.size)).sum();
        if images > 0.0 {
            body.push(format!("Images to copy: {}. The copies take room beside Docker's own.", size_text(images)));
        }
        let added: Vec<String> = going.iter().filter(|i| !names.contains(&i.name)).map(|i| i.name.clone()).collect();
        if !added.is_empty() {
            body.push(format!("Not chosen, and going too, because they belong together (a Compose project, a volume or a network they share): {}.", joined(&added)));
        }
        let left: Vec<String> = self
            .of(CONTAINERS)
            .iter()
            .filter(|o| o.running && !o.have && !going.iter().any(|g| g.name == o.name) && going.iter().any(|g| g.networks.iter().any(|n| o.networks.contains(n))))
            .map(|o| o.name.clone())
            .collect();
        if !left.is_empty() {
            body.push(format!("On the same Docker network and staying there, so they will not reach each other: {}.", joined(&left)));
        }
        body.extend(held);
        body.extend(going.iter().filter(|i| !i.note.is_empty()).map(|i| format!("{}: {}.", clean(&i.name), i.note)));
        body.extend(going.iter().map(|i| format!("  {}  {}", clean(&i.name), i.state)));
        let pending = going.iter().map(|i| i.name.clone()).collect();
        self.pending = pending;
        ctx.confirm("move", "Move to Piri", body);
    }

    fn ask_recover(&mut self, ctx: &mut Ctx) {
        let Some(cut) = &self.unfinished else { return ctx.toast(ToastKind::Info, "No move was cut off") };
        if self.busy(ctx) {
            return;
        }
        let what = if cut.back {
            "What it had made in Piri is removed, and the containers run in Docker again as before, with their restart policies. One that ran in Piri since stays there."
        } else {
            "They stay in Piri with what they wrote since, and one that had not started yet is started there. In Docker they stay stopped."
        };
        ctx.confirm("recover", "Put it right?", vec![cut.text.clone(), what.to_owned()]);
    }

    fn recover(&mut self, ctx: &mut Ctx) {
        self.steps.clear();
        self.run = Some(Run { moving: true, recovering: true, ..Run::default() });
        ctx.send("import", json!({"name": self.source, "value": {"recover": true}}));
    }

    fn copy(&mut self, ctx: &mut Ctx) {
        if self.busy(ctx) {
            return;
        }
        let tab = self.tab.at;
        let names: Vec<String> = self.tables[tab].targets().into_iter().filter(|n| self.of(tab).iter().any(|i| i.name == *n && !i.have)).collect();
        if names.is_empty() {
            return ctx.toast(ToastKind::Info, "Piri has that already");
        }
        self.begin(tab, names, false, ctx);
    }

    fn begin(&mut self, tab: usize, names: Vec<String>, moving: bool, ctx: &mut Ctx) {
        self.steps = names.iter().map(|n| ((tab, n.clone()), Step { state: "waiting".to_owned(), word: String::new(), since: Instant::now(), about: String::new() })).collect();
        self.run = Some(Run { moving, total: names.len(), ..Run::default() });
        self.tables[tab].clear_marks();
        let mut what = Map::new();
        what.insert(KINDS[tab].to_owned(), json!(names));
        if moving {
            what.insert("move".to_owned(), true.into());
        }
        ctx.send("import", json!({"name": self.source, "value": what}));
        self.redraw();
    }

    fn take_step(&mut self, event: &Value) {
        let Some(tab) = KINDS.iter().position(|k| event["kind"] == *k) else { return };
        let (state, word) = (text_of(&event["state"]), text_of(&event["step"]));
        let word = if word.is_empty() { "copying".to_owned() } else { word };
        let key = (tab, event["name"].as_str().unwrap_or("").to_owned());
        let about = clean(event["error"].as_str().or_else(|| event["note"].as_str()).unwrap_or(""));
        if let Some(run) = &mut self.run {
            match state.as_str() {
                "done" => run.done += 1,
                "error" => run.failed += 1,
                _ => {}
            }
        }
        let since = self.steps.get(&key).filter(|s| s.state == state && s.word == word).map_or_else(Instant::now, |s| s.since);
        if state == "done"
            && let Some(items) = &mut self.items
            && let Some(item) = items[tab].iter_mut().find(|i| i.name == key.1)
        {
            item.have = true;
        }
        self.steps.insert(key, Step { state, word, since, about });
        self.redraw();
    }

    fn finished(&mut self, event: &Value, ctx: &mut Ctx) {
        let run = self.run.take().unwrap_or_default();
        let (done, failed) = (event["done"].as_u64().unwrap_or(0), event["failed"].as_u64().unwrap_or(0));
        // What never got a turn is not waiting any more.
        self.steps.retain(|_, s| s.state != "waiting" && s.state != "running");
        let verb = if run.moving { "moved to Piri" } else { "copied to Piri" };
        // What became of a move that was cut off before this one.
        if let Some(note) = event["note"].as_str() {
            ctx.toast(ToastKind::Info, note);
        }
        match event["error"].as_str() {
            Some(why) => ctx.toast(ToastKind::Error, why),
            None if run.recovering => {}
            None if failed > 0 => ctx.toast(ToastKind::Error, format!("{done} {verb}, {failed} not. Each says why under the list.")),
            None => ctx.toast(ToastKind::Ok, format!("{done} {verb}")),
        }
        if run.moving && done > 0 && failed == 0 {
            // What is left was looked at: no more about it until there is more.
            self.hide(false, ctx);
            if self.docker_elsewhere() && self.missing(CONTAINERS).next().is_none() {
                self.ask_switch(ctx);
            }
        }
        // A move that failed may have left something to put right.
        if run.recovering || (run.moving && (failed > 0 || event["error"].is_string())) {
            self.look(ctx);
        } else {
            self.read(ctx);
        }
        self.redraw();
    }

    fn ask_switch(&self, ctx: &mut Ctx) {
        if !self.pinned.is_empty() {
            return ctx.toast(ToastKind::Info, format!("{} decides where docker goes in this shell: unset it, and docker uses Piri's context.", self.pinned));
        }
        if !self.docker_elsewhere() {
            return ctx.toast(ToastKind::Info, "docker uses Piri already");
        }
        ctx.confirm(
            "switch",
            "Let docker use Piri?",
            vec![
                format!("The docker command of this account still goes to {}. Yes makes Piri's context the current one.", self.label()),
                format!("Back again: docker context use {}", clean(&self.context)),
            ],
        );
    }

    /// The message stays away until Docker has more than now.
    fn hide(&mut self, docker_too: bool, ctx: &mut Ctx) {
        self.seen.insert(self.source.clone(), self.missing_total().into());
        ctx.send("setpref", json!({"name": "importSeen", "value": self.seen}));
        if docker_too {
            self.snoozed_until = now_ms() + SNOOZE_MS;
            ctx.send("setpref", json!({"name": "ctxSnooze", "value": self.snoozed_until}));
        }
    }

    fn next_source(&mut self, ctx: &mut Ctx) {
        let Some(sources) = &self.sources else { return };
        if sources.len() < 2 {
            return ctx.toast(ToastKind::Info, "There is no other Docker here");
        }
        let at = sources.iter().position(|s| s.id == self.source).unwrap_or(0);
        self.source = sources[(at + 1) % sources.len()].id.clone();
        self.items = None;
        self.steps.clear();
        self.look(ctx);
    }

    /// Above all else the page says: a move that was cut off.
    fn cut_off(&self, theme: &Theme) -> Vec<Line<'static>> {
        let Some(cut) = self.unfinished.as_ref().filter(|_| self.run.is_none()) else { return Vec::new() };
        vec![Line::styled(format!("{} R puts it right.", cut.text), theme.bold(Tone::Err))]
    }

    /// What the page says in place of a list.
    fn instead(&self, theme: &Theme) -> Option<Vec<Line<'static>>> {
        let head = |t: &str, tone: Tone| Line::styled(t.to_owned(), theme.bold(tone));
        let Some(sources) = &self.sources else { return Some(vec![page::note(theme, "Looking for Docker…")]) };
        let Some(source) = self.current_source() else {
            debug_assert!(sources.is_empty());
            return Some(vec![page::note(theme, "No other Docker is installed or running here, so there is nothing to bring over.")]);
        };
        let who = &source.label;
        if source.denied {
            return Some(vec![
                head(&format!("{who} runs here, and this account may not read what it has."), Tone::Warn),
                Line::default(),
                Line::raw("Leave with q and start it with your rights:"),
                Line::styled("  sudo piri tui", theme.bold(Tone::Light)),
                Line::raw("or let this account use Docker, and log in again:"),
                Line::styled("  sudo usermod -aG docker \"$USER\"", theme.bold(Tone::Light)),
            ]);
        }
        if source.stopped || !source.running {
            return Some(vec![
                head(&format!("{who} is installed here and not running."), Tone::Warn),
                Line::default(),
                Line::raw("What it has can only be read while it runs. D starts it, and with it the containers it starts at boot:"),
                Line::styled("  sudo systemctl start docker", theme.bold(Tone::Light)),
            ]);
        }
        if !self.error.is_empty() {
            return Some(std::iter::once(head(&format!("{who} could not be read."), Tone::Err)).chain(page::error(theme, &self.error)).chain([Line::default(), page::note(theme, "r tries again")]).collect());
        }
        if self.items.is_none() {
            return Some(vec![page::note(theme, format!("Reading what {who} has…"))]);
        }
        None
    }

    /// Under the list: all there is to say of the row under the cursor.
    fn about(&self, theme: &Theme) -> Vec<Line<'static>> {
        let tab = self.tab.at;
        let mut lines = self.cut_off(theme);
        let item = self.tables[tab].current_id().and_then(|id| self.of(tab).iter().find(|i| i.name == id));
        if let Some(i) = item {
            lines.push(Line::styled(clean(&i.name), theme.bold(Tone::Light)));
            if let Some(step) = self.steps.get(&(tab, i.name.clone())).filter(|s| !s.about.is_empty()) {
                let tone = if step.state == "error" { Tone::Err } else { Tone::Warn };
                lines.push(Line::styled(step.about.clone(), theme.fg(tone)));
            }
            if !i.have {
                if !i.fixed.is_empty() {
                    lines.push(Line::styled(format!("Cannot be moved: {}", i.fixed), theme.fg(Tone::Warn)));
                }
                if !i.note.is_empty() {
                    lines.push(Line::styled(format!("To know: {}", i.note), theme.fg(Tone::Warn)));
                }
                let with: Vec<String> = self.together(std::slice::from_ref(&i.name)).into_iter().flatten().filter(|o| o.name != i.name).map(|o| o.name.clone()).collect();
                if tab == CONTAINERS && !with.is_empty() {
                    lines.push(page::pair(theme, "Goes with", joined(&with)));
                }
            }
            for (label, of) in [("Volumes", &i.volumes), ("Networks", &i.networks)] {
                if !of.is_empty() {
                    lines.push(page::pair(theme, label, joined(of)));
                }
            }
        }
        if let Some(run) = self.run.as_ref().filter(|r| r.recovering) {
            debug_assert!(run.moving);
            lines.push(Line::styled("Putting right what was cut off…", theme.bold(Tone::Warn)));
        } else if let Some(run) = &self.run {
            let verb = if run.moving { "Moving" } else { "Copying" };
            let goes_on = if run.moving { " It goes on if you quit or the connection drops." } else { "" };
            lines.push(Line::styled(format!("{verb} {} of {}.{goes_on}", (run.done + run.failed + 1).min(run.total), run.total), theme.bold(Tone::Warn)));
        } else if self.items.is_some() && self.missing(CONTAINERS).next().is_none() {
            lines.push(Line::styled(format!("Piri has every container of {}.", self.label()), theme.bold(Tone::Ok)));
            lines.push(if self.docker_elsewhere() {
                page::note(theme, "u lets the docker command use Piri as well.")
            } else {
                page::note(theme, "When you no longer need Docker: sudo systemctl disable --now docker.socket docker.service")
            });
        }
        lines
    }

    fn message(&self) -> Option<String> {
        if let Some(run) = &self.run {
            if run.recovering {
                return Some("Putting right a move from Docker that was cut off.".to_owned());
            }
            let verb = if run.moving { "Moving" } else { "Copying" };
            return Some(format!("{verb} from {}: {} of {} done{}", self.label(), run.done, run.total, if run.failed > 0 { format!(", {} failed", run.failed) } else { String::new() }));
        }
        if let Some(cut) = &self.unfinished {
            return Some(cut.text.clone());
        }
        let source = self.current_source().filter(|s| s.running)?;
        if !self.prefs {
            return None;
        }
        let who = &source.label;
        let seen = self.seen.get(&source.id).and_then(Value::as_u64);
        if source.denied {
            return seen.is_none().then(|| format!("{who} runs here too, and this account may not read what it has."));
        }
        // Not silence: nobody would look for the reason.
        if self.items.is_none() && !self.error.is_empty() {
            return seen.is_none().then(|| format!("{who} runs here too, and Piri could not read what it has."));
        }
        let [containers, images, volumes] = [0, 1, 2].map(|t| self.missing(t).count());
        if containers + images + volumes > seen.unwrap_or(0) as usize {
            let running = self.missing(CONTAINERS).filter(|c| c.running).count();
            let what = if containers > 0 {
                format!("{}{}", many(containers, "container"), if running > 0 { format!(" ({running} running)") } else { String::new() })
            } else {
                [(images, "image"), (volumes, "volume")].iter().filter(|(n, _)| *n > 0).map(|(n, w)| many(*n, w)).collect::<Vec<_>>().join(" and ")
            };
            return Some(format!("{who} has {what} not in Piri yet. They can move here."));
        }
        (self.docker_elsewhere() && self.items.is_some() && now_ms() > self.snoozed_until).then(|| format!("The docker command still goes to {who}, not to Piri."))
    }
}

impl Screen for FromDocker {
    fn id(&self) -> &'static str {
        "import"
    }
    fn title(&self) -> &'static str {
        "From Docker"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        // While something is brought over, what is on screen is newer.
        if self.run.is_none() {
            self.look(ctx);
        }
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        self.visible = false;
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        if self.run.is_some() {
            self.redraw();
        }
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        match kind {
            // Piri has to answer first, or everything would look missing.
            "state" if !self.asked_sources && ["running", "asleep"].iter().any(|s| event["state"] == *s) => self.look(ctx),
            "prefs" => {
                let prefs = &event["prefs"];
                self.prefs = true;
                self.offered |= prefs["importAsked"] == true;
                self.seen = prefs["importSeen"].as_object().cloned().unwrap_or_default();
                self.snoozed_until = prefs["ctxSnooze"].as_f64().unwrap_or(0.0) as u64;
            }
            "status" => {
                self.context = text_of(&event["context"]);
                self.ours = text_of(&event["ours"]);
                self.pinned = text_of(&event["pinned"]);
            }
            "usedcontext" => match event["error"].as_str() {
                Some(why) if self.visible => ctx.toast(ToastKind::Error, why),
                None if self.visible => ctx.toast(ToastKind::Ok, format!("docker now uses {}", text_of(&event["name"]))),
                _ => {}
            },
            "importsources" => self.take_sources(event, ctx),
            "inventory" => self.take_inventory(event),
            "importstep" => self.take_step(event),
            "importdone" => self.finished(event, ctx),
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        let tab = self.tab.at;
        match key.code {
            KeyCode::Char('m') => {
                if tab != CONTAINERS {
                    ctx.toast(ToastKind::Info, "Containers are moved, and bring these along. c copies only what is chosen.");
                } else {
                    let names = self.tables[CONTAINERS].targets();
                    self.ask_move(&names, ctx);
                }
            }
            KeyCode::Char('A') => {
                let names: Vec<String> = self.missing(CONTAINERS).map(|i| i.name.clone()).collect();
                self.ask_move(&names, ctx);
            }
            KeyCode::Char('R') => self.ask_recover(ctx),
            KeyCode::Char('c') => self.copy(ctx),
            KeyCode::Char('u') => self.ask_switch(ctx),
            KeyCode::Char('n') => {
                self.hide(true, ctx);
                ctx.toast(ToastKind::Info, "The message is gone until Docker has something new. This screen stays.");
            }
            KeyCode::Char('r') => {
                if !self.busy(ctx) {
                    self.steps.clear();
                    self.look(ctx);
                }
            }
            KeyCode::Char('s') => {
                if !self.busy(ctx) {
                    self.next_source(ctx);
                }
            }
            KeyCode::Char('D') if self.current_source().is_some_and(|s| !s.running) => {
                ctx.confirm("start", "Start Docker?", vec!["sudo systemctl start docker".to_owned(), "With it start the containers Docker starts at boot.".to_owned()]);
            }
            KeyCode::Char('y') => {
                if let Some(name) = self.tables[tab].current_id() {
                    ctx.copy(name);
                }
            }
            // Left on the first tab goes to the sidebar.
            KeyCode::Left if tab == 0 => return false,
            KeyCode::Left | KeyCode::Right | KeyCode::Char('1'..='3') => {
                self.tab.key(key, TABS.len());
            }
            _ => return self.tables[tab].key(key),
        }
        true
    }

    fn on_mouse(&mut self, m: MouseEvent, _ctx: &mut Ctx) {
        if self.tab.click(m) {
            return;
        }
        if self.list_area.contains((m.column, m.row).into()) {
            let table = &mut self.tables[self.tab.at];
            if table.mouse(m) && m.kind == MouseEventKind::Down(ratatui::crossterm::event::MouseButton::Right) {
                table.mark_follows_cursor();
            }
        }
    }

    fn on_filter(&mut self, filter: &str) {
        for t in &mut self.tables {
            t.set_filter(filter);
        }
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        match tag {
            "move" => {
                let names = std::mem::take(&mut self.pending);
                if !names.is_empty() && !self.busy(ctx) {
                    self.begin(CONTAINERS, names, true, ctx);
                }
            }
            "recover" => {
                if self.unfinished.is_some() && !self.busy(ctx) {
                    self.recover(ctx);
                }
            }
            "switch" => ctx.send("usecontext", json!({"name": self.ours})),
            "start" => {
                ctx.run(page::as_root(["systemctl", "start", "docker"].map(str::to_owned).to_vec()));
                self.look(ctx);
            }
            "offer" => ctx.open("import"),
            _ => {}
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let tab = self.tab.at;
        let mut title = format!("From {}", if self.sources.is_some() { self.label() } else { "Docker" });
        if self.items.is_some() {
            title += &format!(", {} not in Piri", self.missing(tab).count());
        }
        if self.tables[tab].marked() > 0 {
            title += &format!(", {} marked", self.tables[tab].marked());
        }
        let inside = page::body(area, buf, theme, &title, focused);
        self.list_area = Rect::default();
        let draw = |buf: &mut Buffer, area: Rect, rows: &[Line<'static>]| {
            for (y, row) in (area.top()..area.bottom()).zip(rows) {
                put_line(buf, area.x, y, area.width, row);
            }
        };
        if let Some(lines) = self.instead(theme) {
            let mut all = self.cut_off(theme);
            if !all.is_empty() {
                all.push(Line::default());
            }
            all.extend(lines);
            return draw(buf, inside, &lay(&all, inside.width));
        }
        let counts = [0, 1, 2].map(|t| format!("{} {}", TABS[t], self.of(t).len()));
        let rest = self.tab.render(inside, buf, theme, &counts.each_ref().map(String::as_str), focused);
        let about = lay(&self.about(theme), rest.width);
        let under = (about.len() as u16 + 1).min(rest.height / 2);
        let (list, below) = page::split(rest, rest.height - under);
        self.list_area = list;
        let empty = format!("{} has no {}.", self.label(), KINDS[tab]);
        self.tables[tab].render(list, buf, theme, focused, &empty);
        draw(buf, page::split(below, 1).1, &about);
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        if self.current_source().is_some_and(|s| !s.running) {
            // A move cannot be put right while Docker is stopped.
            return vec![Action::new("D", C('D'), "start Docker").hint(), Action::new("r", C('r'), "look again").hint(), Action::new("s", C('s'), "another Docker")];
        }
        let mut all = vec![Action::new("Enter", KeyCode::Enter, "menu").hint()];
        if self.unfinished.is_some() {
            all.push(Action::new("R", C('R'), "put right the move that was cut off").hint());
        }
        if self.tab.at == CONTAINERS {
            all.push(Action::new("m", C('m'), "move to Piri").hint());
        }
        all.extend([
            Action::new("A", C('A'), "move every container").hint(),
            Action::new("c", C('c'), "copy, Docker keeps its own").hint(),
            Action::new("space", C(' '), "mark"),
            Action::new("a", C('a'), "mark all"),
            Action::new("u", C('u'), "let docker use Piri"),
            Action::new("n", C('n'), "hide the message").hint(),
            Action::new("r", C('r'), "look again"),
            Action::new("s", C('s'), "another Docker"),
            Action::new("1-3", C('1'), "containers, images, volumes"),
            Action::new("y", C('y'), "copy the name"),
        ]);
        all
    }

    fn menu(&self, click: Option<(u16, u16)>) -> Option<Menu> {
        use KeyCode::Char as C;
        if self.items.is_none() {
            return None;
        }
        let tab = self.tab.at;
        let at = self.tables[tab].menu_spot(self.list_area, click)?;
        let about = self.tables[tab].targets();
        let missing = self.of(tab).iter().any(|i| !i.have && about.contains(&i.name));
        let mut items = Vec::new();
        if missing && self.run.is_none() {
            if tab == CONTAINERS {
                items.push(Action::new("m", C('m'), "Move to Piri"));
            }
            items.push(Action::new("c", C('c'), if tab == CONTAINERS { "Copy to Piri, stopped" } else { "Copy to Piri" }));
        }
        items.push(Action::new("y", C('y'), "Copy the name"));
        let title = if about.len() == 1 { self.of(tab).iter().find(|i| i.name == about[0]).map(Item::shown).unwrap_or_default() } else { many(about.len(), KINDS[tab].trim_end_matches('s')) };
        Some(Menu { title, about, at, items })
    }

    fn on_quit(&self) -> Option<String> {
        let run = self.run.as_ref()?;
        Some(if run.moving {
            "The move from Docker goes on by itself. Come back to see how it went.".to_owned()
        } else {
            "The copy from Docker stops where it is, and can be started again.".to_owned()
        })
    }

    fn count(&self) -> Option<usize> {
        self.items.as_ref()?;
        Some(self.missing(CONTAINERS).count()).filter(|n| *n > 0)
    }

    fn banner(&self) -> Option<String> {
        self.message()
    }

    fn offer(&mut self, ctx: &mut Ctx) -> Option<(String, Vec<String>)> {
        if !self.prefs || self.offered || self.run.is_some() {
            return None;
        }
        let names: Vec<String> = self.missing(CONTAINERS).map(|i| i.name.clone()).collect();
        if names.is_empty() {
            return None;
        }
        self.offered = true;
        ctx.send("setpref", json!({"name": "importAsked", "value": true}));
        let running = self.missing(CONTAINERS).filter(|c| c.running).count();
        let some = joined(&names[..names.len().min(6)]);
        Some((
            format!("{} runs here too", self.label()),
            vec![
                format!("It has {} ({running} running) that Piri does not: {some}{}.", many(names.len(), "container"), if names.len() > 6 { ", …" } else { "" }),
                "Piri can take them over with their images and volumes. See them and choose? Nothing changes until you say so there.".to_owned(),
                "Later: M, or From Docker in the sidebar.".to_owned(),
            ],
        ))
    }
}

#[cfg(test)]
#[path = "from_docker_tests.rs"]
mod tests;
