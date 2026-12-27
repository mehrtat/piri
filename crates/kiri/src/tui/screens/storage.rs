//! Storage: where Piri's data is, what uses it, the drive's room, reclaiming
//! and pruning, moving the data to another folder, and putting right a folder
//! that is gone.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseEvent};
use ratatui::layout::Rect;
use ratatui::text::Line;
use serde_json::{Value, json};

use super::page::{self, Engine, text_of};
use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::tui::text::{bytes, clean};
use crate::tui::widgets::{TextView, gauge};

/// What is asked about, between a key and its answer.
#[derive(Debug, Default, PartialEq)]
enum Pending {
    #[default]
    None,
    /// The check of a folder to move to is on its way.
    Checking { fresh: bool },
    /// The check of the default folder, to move back to it, is on its way.
    CheckingReset,
    /// Checked and asked about: the folder as the engine wrote it.
    Move { path: String, fresh: bool },
    Reset,
}

#[derive(Debug, Default)]
pub struct Storage {
    engine: Engine,
    visible: bool,
    /// The `storage` event.
    info: Option<Value>,
    /// The `diskusage` event, when the engine measured.
    usage: Option<Value>,
    error: String,
    /// What the last action did.
    done: String,
    /// The last check of a folder.
    checked: String,
    busy: &'static str,
    pending: Pending,
    view: TextView,
}

fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0).max(0.0)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn untagged(image: &Value) -> bool {
    !list(&image["RepoTags"]).iter().filter_map(Value::as_str).any(|t| !t.is_empty() && t != "<none>:<none>" && !t.starts_with("sha256:"))
}

/// What only this image takes: shared layers stay with the others.
fn own_size(image: &Value) -> f64 {
    (number(&image["Size"]) - number(&image["SharedSize"])).max(0.0)
}

/// The volume a buildx builder keeps its cache in.
fn builder_volume(v: &Value) -> bool {
    v["Name"].as_str().is_some_and(|n| n.starts_with("buildx_buildkit_") && n.ends_with("_state"))
}

/// What a prune removes, as `system df` measured it.
#[derive(Debug, Default)]
struct Prune {
    cache: usize,
    cache_bytes: f64,
    containers: Vec<String>,
    container_bytes: f64,
    images: usize,
    image_bytes: f64,
}

impl Prune {
    fn of(df: &Value) -> Prune {
        let mut p = Prune::default();
        for b in list(&df["BuildCache"]).iter().filter(|b| b["InUse"] != true) {
            p.cache += 1;
            p.cache_bytes += number(&b["Size"]);
        }
        for c in list(&df["Containers"]).iter().filter(|c| !matches!(c["State"].as_str(), Some("running" | "paused" | "restarting"))) {
            p.containers.push(clean(c["Names"][0].as_str().unwrap_or("").trim_start_matches('/')));
            p.container_bytes += number(&c["SizeRw"]);
        }
        for i in list(&df["Images"]).iter().filter(|i| untagged(i) && i["Containers"].as_i64().unwrap_or(0) <= 0) {
            p.images += 1;
            p.image_bytes += own_size(i);
        }
        p
    }

    fn nothing(&self) -> bool {
        self.cache == 0 && self.containers.is_empty() && self.images == 0
    }

    fn total(&self) -> f64 {
        self.cache_bytes + self.container_bytes + self.image_bytes
    }

    fn body(&self) -> Vec<String> {
        let mut body = vec![
            "Deletes, for good:".to_owned(),
            format!("  {} build cache records, {}", self.cache, bytes(self.cache_bytes)),
            format!("  {} stopped containers, {}", self.containers.len(), bytes(self.container_bytes)),
        ];
        const NAMED: usize = 6;
        if !self.containers.is_empty() {
            let more = self.containers.len().saturating_sub(NAMED);
            let mut names = self.containers.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", ");
            if more > 0 {
                names += &format!(" and {more} more");
            }
            body.push(format!("    {names}"));
        }
        body.push(format!("  {} untagged images, {}", self.images, bytes(self.image_bytes)));
        body.push("Tagged images and volumes are kept.".to_owned());
        body
    }
}

/// What Docker's objects take: images, containers, volumes, build cache.
fn by_kind(df: &Value) -> [(&'static str, f64); 4] {
    let loose: f64 = list(&df["Images"]).iter().filter(|i| untagged(i)).map(own_size).sum();
    let containers = list(&df["Containers"]).iter().map(|c| number(&c["SizeRw"])).sum();
    let (builder, own): (Vec<&Value>, Vec<&Value>) = list(&df["Volumes"]).iter().partition(|v| builder_volume(v));
    let size = |all: &[&Value]| all.iter().map(|v| number(&v["UsageData"]["Size"])).sum::<f64>();
    let cache: f64 = list(&df["BuildCache"]).iter().map(|b| number(&b["Size"])).sum();
    [
        ("Images", (number(&df["LayersSize"]) - loose).max(0.0) + loose),
        ("Containers", containers),
        ("Volumes", size(&own)),
        ("Build cache", cache + size(&builder)),
    ]
}

impl Storage {
    fn state(&self) -> &str {
        self.info.as_ref().and_then(|i| i["state"].as_str()).unwrap_or("")
    }

    fn raw(&self, key: &str) -> &str {
        self.info.as_ref().and_then(|i| i[key].as_str()).unwrap_or("")
    }

    fn refresh(&self, ctx: &mut Ctx) {
        ctx.send("storage", Value::Null);
        ctx.send("diskusage", Value::Null);
    }

    fn start(&mut self, busy: &'static str) {
        self.busy = busy;
        self.error.clear();
        self.done.clear();
    }

    /// Whether the data can be moved now; says why when it cannot.
    fn movable(&self, ctx: &mut Ctx) -> bool {
        let why = if self.info.is_none() || !self.raw("error").is_empty() && self.state().is_empty() {
            "Storage has not been read from the engine"
        } else if self.info.as_ref().is_some_and(|i| i["env"] == true) {
            "The folder is set by KIRI_DATA_DIR: change it there"
        } else if self.state() == "moving" {
            "Piri's data is moving already"
        } else {
            return true;
        };
        ctx.toast(ToastKind::Info, why);
        false
    }

    fn check(&mut self, path: &str, fresh: bool, reset: bool, ctx: &mut Ctx) {
        ctx.send("storagecheck", json!({"path": path, "value": {"fresh": fresh, "reset": reset}}));
    }

    fn lines(&self, theme: &Theme, width: u16) -> Vec<Line<'static>> {
        let mut lines = self.engine.lines(theme);
        if !self.error.is_empty() {
            lines.extend(page::error(theme, &self.error));
            lines.push(Line::default());
        }
        if !self.busy.is_empty() {
            lines.push(Line::styled(format!("{}{}", self.busy, theme.glyph("…", "...")), theme.fg(Tone::Warn)));
        }
        if !self.done.is_empty() {
            lines.push(Line::styled(self.done.clone(), theme.fg(Tone::Ok)));
        }
        let Some(i) = &self.info else {
            lines.push(page::note(theme, "Loading…"));
            return lines;
        };
        if let Some(e) = i["error"].as_str() {
            lines.extend(page::error(theme, e));
        }
        if i["path"].is_null() {
            return lines;
        }
        if self.state() == "unavailable" {
            lines.push(Line::styled("The data folder is not there (drive not mounted?). t tries again, R goes back to the default.", theme.bold(Tone::Err)));
        }
        if let Some(to) = i["moving"]["to"].as_str() {
            let (done, total) = (number(&i["moving"]["done"]), number(&i["moving"]["total"]));
            lines.push(Line::styled(format!("Moving to {}: {}", clean(to), text_of(&i["moving"]["phase"])), theme.bold(Tone::Warn)));
            if total > 0.0 {
                lines.push(Line::raw(format!("{} {} of {}", gauge(done / total, 24, theme), bytes(done), bytes(total))));
            }
        }
        lines.push(page::pair(theme, "Folder", text_of(&i["path"])));
        let custom = if i["env"] == true {
            "set by KIRI_DATA_DIR".to_owned()
        } else if i["custom"] == true {
            format!("chosen (default: {})", text_of(&i["default"]))
        } else {
            "the default".to_owned()
        };
        lines.push(page::pair(theme, "", custom));
        if i["fs"].is_string() {
            lines.push(page::pair(theme, "File system", text_of(&i["fs"])));
        }
        let (capacity, in_use) = (number(&i["fs_capacity"]), number(&i["fs_in_use"]));
        if capacity > 0.0 {
            let ratio = in_use / capacity;
            lines.push(page::pair(theme, "Drive", format!("{} {:.0}% of {}", gauge(ratio, 20, theme), ratio * 100.0, bytes(capacity))));
        }
        if i["free"].is_number() {
            lines.push(page::pair(theme, "Free", bytes(number(&i["free"]))));
        }
        for (label, key) in [("Piri's data", "used"), ("Disk image", "disk_host"), ("In use inside", "disk_in_use"), ("Disk limit", "disk_limit")] {
            if i[key].is_number() {
                lines.push(page::pair(theme, label, bytes(number(&i[key]))));
            }
        }
        if number(&i["reclaimable"]) > 0.0 {
            lines.push(page::pair(theme, "Reclaimable", bytes(number(&i["reclaimable"]))));
        }
        lines.push(Line::default());
        lines.push(page::heading(theme, "Used by Docker"));
        match &self.usage {
            Some(df) => {
                let parts = by_kind(df);
                let top = parts.iter().map(|p| p.1).fold(1.0, f64::max);
                for (label, size) in parts {
                    lines.push(page::pair(theme, label, format!("{:>8}  {}", bytes(size), gauge(size / top, 16, theme))));
                }
                let prune = Prune::of(df);
                lines.push(page::pair(theme, "A prune frees", format!("about {}", bytes(prune.total()))));
            }
            None => lines.push(page::note(theme, "Not measured yet.")),
        }
        if i["old"].is_string() {
            lines.push(Line::default());
            lines.push(Line::styled(format!("The old copy is still at {} (o removes it).", text_of(&i["old"])), theme.fg(Tone::Warn)));
        }
        if !self.checked.is_empty() {
            lines.push(Line::default());
            lines.push(Line::raw(self.checked.clone()));
        }
        lines.push(Line::default());
        let mut keys = vec![("p", "prune"), ("m", "move"), ("c", "check a folder"), ("R", "reset"), ("u", "refresh")];
        if number(&i["reclaimable"]) > 0.0 {
            keys.push(("r", "reclaim"));
        }
        if i["old"].is_string() {
            keys.push(("o", "remove old copy"));
        }
        if self.state() == "unavailable" {
            keys.push(("t", "retry"));
        }
        lines.extend(page::keys(theme, width, &keys));
        lines
    }
}

impl Screen for Storage {
    fn id(&self) -> &'static str {
        "storage"
    }
    fn title(&self) -> &'static str {
        "Storage"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        self.view.wrap = true;
        self.view.top();
        self.refresh(ctx);
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        self.visible = false;
        self.pending = Pending::None;
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        if self.engine.on_event(kind, event) && self.visible {
            self.refresh(ctx);
        }
        match kind {
            "storage" => {
                if event["state"] != "moving" && self.busy == "Moving" {
                    self.busy = "";
                    self.done = if event["error"].is_string() { String::new() } else { format!("Piri's data is in {}", text_of(&event["path"])) };
                }
                if event["state"] != "unavailable" && self.busy == "Trying the folder again" {
                    self.busy = "";
                }
                self.info = Some(event.clone());
            }
            "diskusage" => self.usage = event["LayersSize"].is_number().then(|| event.clone()),
            "storagecheck" => {
                let pending = std::mem::take(&mut self.pending);
                if let Some(e) = event["error"].as_str() {
                    self.error = e.to_owned();
                    return;
                }
                let path = event["path"].as_str().unwrap_or("").to_owned();
                let (needed, free) = (number(&event["needed"]), number(&event["free"]));
                let replaces = event["replaces"] == true;
                self.checked = format!(
                    "{} can take the data: {} needed, {} free{}",
                    clean(&path),
                    bytes(needed),
                    bytes(free),
                    if replaces { "; it holds Piri data, which would be replaced" } else { "" },
                );
                if !self.visible {
                    return;
                }
                let mut body = vec![format!("To: {}", clean(&path)), format!("{} needed, {} free there.", bytes(needed), bytes(free))];
                if replaces {
                    body.push("The Piri data already in that folder is replaced: it is lost.".to_owned());
                }
                match pending {
                    Pending::Checking { fresh } => {
                        body.push(if fresh {
                            "Piri starts empty there. The old folder stays until you remove it.".to_owned()
                        } else {
                            "Running containers stop while the data is copied, then start again.".to_owned()
                        });
                        self.pending = Pending::Move { path, fresh };
                        ctx.confirm("move", if fresh { "Start fresh there" } else { "Move Piri's data" }, body);
                    }
                    Pending::CheckingReset => {
                        body.push("Running containers stop while the data moves back to the default folder.".to_owned());
                        self.pending = Pending::Reset;
                        ctx.confirm("reset", "Reset the storage location", body);
                    }
                    _ => {}
                }
            }
            "storagereclaimed" => {
                self.busy = "";
                match event["error"].as_str() {
                    Some(e) => self.error = e.to_owned(),
                    None => self.done = format!("Reclaimed {}", bytes(number(&event["reclaimed"]))),
                }
            }
            "storagepruned" => {
                self.busy = "";
                match event["error"].as_str() {
                    Some(e) => self.error = e.to_owned(),
                    None => {
                        self.done = format!(
                            "Freed {}: {} containers, {} images",
                            bytes(number(&event["freed"])),
                            event["containers"].as_u64().unwrap_or(0),
                            event["images"].as_u64().unwrap_or(0),
                        );
                    }
                }
                ctx.send("diskusage", Value::Null);
            }
            "notice" if self.visible && event["kind"] == "error" => {
                self.busy = "";
                self.error = event["text"].as_str().unwrap_or("").to_owned();
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        match key.code {
            KeyCode::Char('u') => self.refresh(ctx),
            KeyCode::Char('p') => match self.usage.as_ref().map(Prune::of) {
                None => ctx.toast(ToastKind::Info, "Disk usage has not been measured: u reads it again"),
                Some(p) if p.nothing() => ctx.toast(ToastKind::Info, "Nothing to prune"),
                Some(p) => ctx.confirm("prune", "Prune", p.body()),
            },
            KeyCode::Char('r') => {
                let reclaimable = self.info.as_ref().map_or(0.0, |i| number(&i["reclaimable"]));
                if reclaimable > 0.0 {
                    ctx.confirm("reclaim", "Reclaim disk space", vec![format!("Give {} of unused disk image back to the drive.", bytes(reclaimable))]);
                } else {
                    ctx.toast(ToastKind::Info, "Nothing to reclaim: on Linux, freed space goes straight back to the drive");
                }
            }
            KeyCode::Char('m') => {
                if self.movable(ctx) {
                    ctx.prompt("move", "Move Piri's data", vec![Field::new("New folder (full path)", ""), Field::new("move the data, or start fresh", "move")]);
                }
            }
            KeyCode::Char('c') => {
                if self.movable(ctx) {
                    ctx.prompt("check", "Check a folder", vec![Field::new("Folder (full path)", "")]);
                }
            }
            KeyCode::Char('o') => {
                let old = self.raw("old");
                if old.is_empty() {
                    ctx.toast(ToastKind::Info, "There is no old copy");
                } else {
                    let body = vec![format!("Everything in {} is deleted for good.", clean(old))];
                    ctx.confirm("old", "Remove the old copy", body);
                }
            }
            KeyCode::Char('t') if self.state() == "unavailable" => {
                self.start("Trying the folder again");
                ctx.send("storageretry", Value::Null);
            }
            KeyCode::Char('R') => {
                if self.state() == "unavailable" {
                    self.pending = Pending::Reset;
                    let body = vec![
                        "Piri starts over in its default folder and restarts the engine.".to_owned(),
                        "Containers, images and volumes of the missing folder will not be there. Its drive is not touched.".to_owned(),
                    ];
                    ctx.confirm("reset", "Reset the storage location", body);
                } else if self.movable(ctx) {
                    self.pending = Pending::CheckingReset;
                    self.check("", false, true, ctx);
                }
            }
            _ => return self.view.key(key),
        }
        true
    }

    fn on_mouse(&mut self, m: MouseEvent, _ctx: &mut Ctx) {
        self.view.mouse(m);
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        match tag {
            "prune" => {
                self.start("Pruning");
                ctx.send("storageprune", Value::Null);
            }
            "reclaim" => {
                self.start("Reclaiming");
                ctx.send("storagereclaim", Value::Null);
            }
            "old" => {
                self.start("");
                ctx.send("storageremoveold", Value::Null);
            }
            "move" => {
                if let Pending::Move { path, fresh } = std::mem::take(&mut self.pending) {
                    self.start("Moving");
                    ctx.send("storagemove", json!({"path": path, "value": {"fresh": fresh}}));
                }
            }
            // A second step: the word, typed.
            "reset" if self.pending == Pending::Reset => ctx.prompt("reset-word", "Type reset to go on", vec![Field::new("Word", "")]),
            _ => {}
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        let value = |i: usize| values.get(i).map(|v| v.trim().to_owned()).unwrap_or_default();
        match tag {
            "move" | "check" => {
                let path = value(0);
                if !path.starts_with('/') {
                    ctx.toast(ToastKind::Error, "Give the folder's full path, from /");
                    return;
                }
                let fresh = match value(1).as_str() {
                    "" | "move" => false,
                    "fresh" => true,
                    _ => {
                        ctx.toast(ToastKind::Error, "Say move or fresh");
                        return;
                    }
                };
                self.start("");
                self.checked.clear();
                self.pending = if tag == "move" { Pending::Checking { fresh } } else { Pending::None };
                self.check(&path, fresh, false, ctx);
            }
            "reset-word" => {
                if std::mem::take(&mut self.pending) == Pending::Reset && value(0) == "reset" {
                    self.start("Moving");
                    ctx.send("storagereset", Value::Null);
                } else {
                    ctx.toast(ToastKind::Info, "Nothing was reset");
                }
            }
            _ => {}
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let body = page::body(area, buf, theme, "Storage", focused);
        let lines = self.lines(theme, body.width);
        self.view.wrap = true;
        self.view.render(body, buf, &lines);
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        vec![
            Action::new("p", C('p'), "prune").hint(),
            Action::new("m", C('m'), "move the data").hint(),
            Action::new("c", C('c'), "check a folder"),
            Action::new("r", C('r'), "reclaim disk space"),
            Action::new("o", C('o'), "remove the old copy"),
            Action::new("t", C('t'), "retry the folder"),
            Action::new("R", C('R'), "reset the location"),
            Action::new("u", C('u'), "refresh").hint(),
        ]
    }
}

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;
