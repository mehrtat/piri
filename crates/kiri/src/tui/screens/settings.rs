//! Settings: the proxy and container addresses, domains and the router's
//! ports, the Docker context and socket, the builders, and what this is.
//! The window's look (theme, language, menu bar) has no place here.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseEvent};
use ratatui::layout::Rect;
use ratatui::text::Line;
use serde_json::{Value, json};

use super::page::{self, Engine, Tabs, strings, text_of};
use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::tui::text::{bytes, clean};
use crate::tui::widgets::TextView;

const TABS: [&str; 5] = ["Network", "Domains", "Docker", "Builds", "About"];
const NETWORK: usize = 0;
const DOMAINS: usize = 1;
const DOCKER: usize = 2;
const BUILDS: usize = 3;
const ABOUT: usize = 4;

const PROJECT: &str = "https://github.com/mehrtat/piri";
/// What stands for a password in a proxy's address.
const HIDDEN: &str = "****";

#[derive(Debug, Default)]
pub struct Settings {
    engine: Engine,
    visible: bool,
    tabs: Tabs,
    view: TextView,
    /// The answers of the backend, as they came.
    proxy: Option<Value>,
    ports: Option<Value>,
    domains: Option<Value>,
    docker: Option<Value>,
    socket: Option<Value>,
    build_with: Option<Value>,
    builder: Option<Value>,
    about: Option<Value>,
    /// What the last change failed on.
    error: String,
    show_secrets: bool,
    /// The context a confirm is about.
    context: String,
}

/// An address with the password of `user:password@` hidden.
fn masked(address: &str) -> String {
    let (scheme, rest) = address.split_once("://").map_or(("", address), |(s, r)| (s, r));
    let end = rest.find('/').unwrap_or(rest.len());
    let Some(at) = rest[..end].rfind('@') else { return address.to_owned() };
    let Some((user, _)) = rest[..at].split_once(':') else { return address.to_owned() };
    let scheme = if scheme.is_empty() { String::new() } else { format!("{scheme}://") };
    format!("{scheme}{user}:{HIDDEN}{}", &rest[at..])
}

fn number(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

impl Settings {
    fn refresh(&self, ctx: &mut Ctx) {
        for cmd in ["proxy", "routerports", "dockersock", "buildwith", "nativebuild", "about"] {
            ctx.send(cmd, Value::Null);
        }
    }

    /// The proxy settings as they were read, or nothing to edit.
    fn proxy_settings(&self) -> Option<&Value> {
        self.proxy.as_ref().map(|p| &p["settings"]).filter(|s| s.is_object())
    }

    /// An address, hidden unless asked for.
    fn address(&self, v: &Value) -> String {
        let s = v.as_str().unwrap_or("");
        if s.is_empty() {
            "none".to_owned()
        } else if self.show_secrets {
            clean(s)
        } else {
            clean(&masked(s))
        }
    }

    fn edit_proxy(&self, ctx: &mut Ctx) {
        let Some(s) = self.proxy_settings() else {
            ctx.toast(ToastKind::Info, "The proxy settings have not been read");
            return;
        };
        let shown = |key: &str| masked(s[key].as_str().unwrap_or(""));
        let pool = self.proxy.as_ref().and_then(|p| p["pool"]["pool"].as_str()).unwrap_or("");
        ctx.prompt(
            "proxy",
            "Proxy and container addresses",
            vec![
                Field::new("Mode: system, custom or none", s["mode"].as_str().unwrap_or("system")),
                Field::new("HTTP proxy (custom)", shown("http")),
                Field::new("HTTPS proxy (custom)", shown("https")),
                Field::new("No proxy for", shown("no_proxy")),
                Field::new("Containers use the proxy too: yes or no", if s["containers"] == true { "yes" } else { "no" }),
                Field::new("Addresses for containers (empty: default)", pool),
            ],
        );
    }

    fn save_proxy(&self, values: &[String], ctx: &mut Ctx) {
        let Some(s) = self.proxy_settings() else { return };
        let value = |i: usize| values.get(i).map(|v| v.trim().to_owned()).unwrap_or_default();
        let mode = value(0).to_ascii_lowercase();
        if !matches!(mode.as_str(), "system" | "custom" | "none") {
            ctx.toast(ToastKind::Error, "The mode is system, custom or none");
            return;
        }
        let containers = match value(4).to_ascii_lowercase().as_str() {
            "yes" | "y" => true,
            "no" | "n" => false,
            _ => {
                ctx.toast(ToastKind::Error, "Say yes or no for containers");
                return;
            }
        };
        // A field left as it was shown keeps the password it hides.
        let address = |i: usize, key: &str| {
            let old = s[key].as_str().unwrap_or("");
            let new = value(i);
            if new == masked(old) { Some(old.to_owned()) } else if new.contains(HIDDEN) { None } else { Some(new) }
        };
        let (Some(http), Some(https), Some(no_proxy)) = (address(1, "http"), address(2, "https"), address(3, "no_proxy")) else {
            ctx.toast(ToastKind::Error, "Type the whole address, password and all, when you change it");
            return;
        };
        let mut new = json!({"mode": mode, "http": http, "https": https, "no_proxy": no_proxy, "containers": containers});
        let pool = value(5);
        if pool != self.proxy.as_ref().and_then(|p| p["pool"]["pool"].as_str()).unwrap_or("") {
            new["pool"] = json!(pool);
        }
        ctx.send("setproxy", json!({"value": new}));
    }

    fn network(&self, theme: &Theme, width: u16) -> Vec<Line<'static>> {
        let Some(p) = &self.proxy else { return vec![page::note(theme, "Loading…")] };
        let mut lines = vec![page::heading(theme, "Proxy")];
        if let Some(e) = p["error"].as_str() {
            lines.extend(page::error(theme, e));
        }
        if let Some(s) = self.proxy_settings() {
            let mode = match s["mode"].as_str() {
                Some("custom") => "custom, as below",
                Some("none") => "none: connect directly",
                _ => "the system's",
            };
            lines.push(page::pair(theme, "Mode", mode));
            lines.push(page::pair(theme, "Containers", if s["containers"] == true { "use the proxy too" } else { "do not use the proxy" }));
        }
        let effective = &p["effective"];
        lines.push(page::pair(theme, "HTTP in use", self.address(&effective["http"])));
        lines.push(page::pair(theme, "HTTPS in use", self.address(&effective["https"])));
        lines.push(page::pair(theme, "No proxy for", self.address(&effective["no_proxy"])));
        if effective["pac"].as_str().is_some_and(|s| !s.is_empty()) {
            lines.push(page::pair(theme, "PAC script", self.address(&effective["pac"])));
        }
        for problem in strings(&p["problems"]) {
            lines.push(Line::styled(clean(&problem), theme.fg(Tone::Warn)));
        }
        if p["path"].is_string() {
            lines.push(page::pair(theme, "Kept in", text_of(&p["path"])));
        }
        let pool = &p["pool"];
        if pool.is_object() {
            lines.push(Line::default());
            lines.push(page::heading(theme, "Container addresses"));
            let set = pool["pool"].as_str().unwrap_or("");
            lines.push(page::pair(theme, "Pool", if set.is_empty() { format!("{} (default)", text_of(&pool["default"])) } else { clean(set) }));
            lines.push(page::pair(theme, "Default bridge", text_of(&pool["bridge"])));
            let host = strings(&pool["host"]).iter().map(|h| clean(h)).collect::<Vec<_>>();
            if !host.is_empty() {
                lines.push(page::pair(theme, "This host uses", host.join(", ")));
            }
        }
        lines.push(Line::default());
        lines.extend(page::keys(theme, width, &[("e", "edit"), ("x", "show passwords")]));
        lines
    }

    fn domain_lines(&self, theme: &Theme, width: u16) -> Vec<Line<'static>> {
        let mut lines = vec![page::heading(theme, "Container domains")];
        match &self.domains {
            Some(d) => {
                let suffix = d["suffix"].as_str().map_or_else(|| "kiri.localhost".to_owned(), clean);
                lines.push(page::pair(theme, "Domains", if d["on"] == true { "on" } else { "off" }));
                lines.push(Line::raw(format!("A container answers at <name>.{suffix},")));
                lines.push(Line::raw(format!("a Compose service at <service>.<project>.{suffix}.")));
            }
            None => lines.push(page::note(theme, "Not reported yet.")),
        }
        lines.push(page::note(theme, "*.kiri.local and HTTPS for containers are not on Linux yet."));
        lines.push(Line::default());
        lines.push(page::heading(theme, "The router's ports on this host"));
        match &self.ports {
            Some(p) if p["error"].is_string() => lines.extend(page::error(theme, p["error"].as_str().unwrap_or(""))),
            Some(p) => {
                for (label, key) in [("HTTP", "http"), ("HTTPS", "https")] {
                    let port = &p[key];
                    let state = if port["serving"] == true {
                        "serving"
                    } else if port["running"] == true {
                        "not serving"
                    } else {
                        "not running"
                    };
                    let from = if port["env"] == true { ", set by the environment" } else { "" };
                    lines.push(page::pair(theme, label, format!("{} ({state}{from}; default {})", number(&port["port"]), number(&port["default"]))));
                }
            }
            None => lines.push(page::note(theme, "Loading…")),
        }
        lines.push(Line::default());
        lines.extend(page::keys(theme, width, &[("p", "change the ports")]));
        lines
    }

    fn docker_lines(&self, theme: &Theme, width: u16) -> Vec<Line<'static>> {
        let mut lines = vec![page::heading(theme, "The docker command")];
        match &self.docker {
            Some(d) => {
                lines.push(page::pair(theme, "CLI", d["version"].as_str().map_or_else(|| "not found".to_owned(), clean)));
                let ours = text_of(&d["ours"]);
                let context = text_of(&d["context"]);
                let mine = if context == ours { "(Piri)" } else { "(not Piri)" };
                lines.push(page::pair(theme, "Context", format!("{context} {mine}")));
                if d["pinned"].as_str().is_some_and(|s| !s.is_empty()) {
                    lines.push(page::pair(theme, "Overridden", format!("DOCKER_HOST or DOCKER_CONTEXT: {}", text_of(&d["pinned"]))));
                }
            }
            None => lines.push(page::note(theme, "Loading…")),
        }
        if let Some(s) = &self.socket {
            lines.push(Line::default());
            lines.push(page::heading(theme, "The system socket"));
            lines.push(page::pair(theme, "Path", text_of(&s["path"])));
            let owner = match s["owner"].as_str() {
                Some("kiri") => "Piri",
                Some("free") => "nothing",
                _ => "another engine",
            };
            lines.push(page::pair(theme, "Answered by", owner));
            if s["target"].as_str().is_some_and(|t| !t.is_empty()) {
                lines.push(page::pair(theme, "Points to", text_of(&s["target"])));
            }
            if s["hint"].is_string() && s["owner"] != "kiri" {
                lines.push(page::note(theme, "To reach Piri without the context:"));
                lines.push(Line::raw(text_of(&s["hint"])));
            }
        }
        lines.push(Line::default());
        lines.extend(page::keys(theme, width, &[("u", "use Piri"), ("U", "use default"), ("y", "copy DOCKER_HOST")]));
        lines
    }

    /// Whether the fork's own builder is on.
    fn forge(&self) -> bool {
        self.builder.as_ref().is_some_and(|b| b["native"] == true)
    }

    fn build_lines(&self, theme: &Theme, width: u16) -> Vec<Line<'static>> {
        let mut lines = vec![page::heading(theme, "docker build")];
        match &self.build_with {
            Some(b) if b["error"].is_string() => lines.extend(page::error(theme, b["error"].as_str().unwrap_or(""))),
            Some(b) => {
                lines.push(page::pair(theme, "Built by", if b["with"] == "kiri" { "Piri's builder" } else { "Docker's own builder" }));
                lines.push(page::pair(theme, "Builder", text_of(&b["builder"])));
                lines.push(page::pair(theme, "Context", text_of(&b["context"])));
                if b["ready"] == false {
                    lines.push(page::note(theme, "Piri's builder is not ready yet."));
                }
            }
            None => lines.push(page::note(theme, "Loading…")),
        }
        lines.push(Line::default());
        lines.push(page::heading(theme, "Forge and the builder's settings"));
        match &self.builder {
            Some(b) if b["error"].is_string() => lines.extend(page::error(theme, b["error"].as_str().unwrap_or(""))),
            Some(b) => {
                lines.push(page::pair(theme, "Forge", if b["native"] == true { "on" } else { "off" }));
                if b["overridden"] == true {
                    lines.push(page::note(theme, "Set by the environment: the switch here has no effect."));
                }
                let forge = &b["forge"];
                lines.push(page::pair(theme, "Version", if forge["installed"] == true { text_of(&forge["version"]) } else { "not installed".to_owned() }));
                lines.push(page::pair(theme, "Container", text_of(&b["state"])));
                let gb = |v: &Value| v.as_f64().map_or_else(|| "default".to_owned(), |g| format!("{g} GB"));
                let own = if b["cache_gb"].is_null() { format!("default ({})", gb(&b["default_cache_gb"])) } else { gb(&b["cache_gb"]) };
                lines.push(page::pair(theme, "Cache limit", own));
                lines.push(page::pair(theme, "Stops after", format!("{} s idle", number(&b["idle_secs"]))));
            }
            None => lines.push(page::note(theme, "Loading…")),
        }
        lines.push(Line::default());
        lines.extend(page::keys(theme, width, &[("w", "who builds"), ("n", "Forge on/off"), ("c", "cache limit"), ("i", "idle time")]));
        lines.push(page::note(theme, "Builds and their cache are on the Builds screen; Forge updates on Updates."));
        lines
    }

    fn about_lines(&self, theme: &Theme, width: u16) -> Vec<Line<'static>> {
        let mut lines = vec![page::heading(theme, "Piri")];
        if let Some(a) = &self.about {
            for (label, key) in [("Version", "app"), ("Engine", "engine"), ("API", "api"), ("Kernel", "kernel"), ("System", "os")] {
                let v = text_of(&a[key]);
                if !v.is_empty() {
                    lines.push(page::pair(theme, label, v));
                }
            }
            if number(&a["cpus"]) > 0 {
                let memory = a["memory"].as_f64().filter(|m| *m > 0.0).map_or_else(String::new, |m| format!(", {}", bytes(m)));
                lines.push(page::pair(theme, "Machine", format!("{} CPUs{memory}", number(&a["cpus"]))));
            }
        } else {
            lines.push(page::note(theme, "Loading…"));
        }
        let program = std::env::current_exe().map(|p| clean(&p.to_string_lossy())).unwrap_or_default();
        lines.push(page::pair(theme, "Program", program));
        if let Some(path) = self.proxy.as_ref().and_then(|p| p["path"].as_str()) {
            lines.push(page::pair(theme, "Settings", clean(path)));
        }
        lines.push(Line::default());
        lines.push(page::heading(theme, "Links"));
        lines.push(page::pair(theme, "Project", PROJECT));
        lines.push(page::pair(theme, "Releases", format!("{PROJECT}/releases")));
        lines.push(page::pair(theme, "Problems", format!("{PROJECT}/issues")));
        lines.push(Line::default());
        lines.extend(page::keys(theme, width, &[("y", "copy the project's address")]));
        lines
    }

    fn lines(&self, theme: &Theme, width: u16) -> Vec<Line<'static>> {
        let mut lines = self.engine.lines(theme);
        if !self.error.is_empty() {
            lines.extend(page::error(theme, &self.error));
            lines.push(Line::default());
        }
        lines.extend(match self.tabs.at {
            NETWORK => self.network(theme, width),
            DOMAINS => self.domain_lines(theme, width),
            DOCKER => self.docker_lines(theme, width),
            BUILDS => self.build_lines(theme, width),
            _ => self.about_lines(theme, width),
        });
        lines
    }

    fn use_context(&mut self, name: String, ctx: &mut Ctx) {
        let body = vec![format!("Make \"{}\" the current docker context for this account.", clean(&name)), "Every docker command without its own context then goes there.".to_owned()];
        self.context = name;
        ctx.confirm("context", "Change the docker context", body);
    }

    fn tab_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        match (self.tabs.at, key.code) {
            (NETWORK, KeyCode::Char('e')) => self.edit_proxy(ctx),
            (NETWORK, KeyCode::Char('x')) => self.show_secrets = !self.show_secrets,
            (DOMAINS, KeyCode::Char('p')) => {
                let Some(p) = self.ports.as_ref().filter(|p| p["http"].is_object()) else {
                    ctx.toast(ToastKind::Info, "The ports have not been read");
                    return true;
                };
                ctx.prompt(
                    "ports",
                    "The router's ports",
                    vec![Field::new("HTTP port", number(&p["http"]["port"]).to_string()), Field::new("HTTPS port", number(&p["https"]["port"]).to_string())],
                );
            }
            (DOCKER, KeyCode::Char('u')) => {
                if let Some(ours) = self.docker.as_ref().and_then(|d| d["ours"].as_str()).map(str::to_owned) {
                    self.use_context(ours, ctx);
                }
            }
            (DOCKER, KeyCode::Char('U')) => self.use_context("default".to_owned(), ctx),
            (DOCKER, KeyCode::Char('y')) => {
                if let Some(hint) = self.socket.as_ref().and_then(|s| s["hint"].as_str()) {
                    ctx.copy(hint.to_owned());
                }
            }
            (BUILDS, KeyCode::Char('w')) => {
                let Some(with) = self.build_with.as_ref().and_then(|b| b["with"].as_str()) else { return true };
                let to = if with == "kiri" { "docker" } else { "kiri" };
                let body = vec![if to == "kiri" { "docker build will use Piri's builder." } else { "docker build will use Docker's own builder." }.to_owned()];
                self.context = to.to_owned();
                ctx.confirm("buildwith", "Change who builds", body);
            }
            (BUILDS, KeyCode::Char('n')) => {
                if self.builder.as_ref().is_none_or(|b| b["error"].is_string() || b["overridden"] == true) {
                    ctx.toast(ToastKind::Info, "Forge cannot be switched here");
                } else {
                    ctx.send("nativebuild", json!({"value": !self.forge()}));
                }
            }
            (BUILDS, KeyCode::Char(c @ ('c' | 'i'))) => {
                let Some(b) = self.builder.as_ref().filter(|b| b["error"].is_null()) else {
                    ctx.toast(ToastKind::Info, "The builder's settings have not been read");
                    return true;
                };
                if c == 'c' {
                    let now = b["cache_gb"].as_f64().map(|g| g.to_string()).unwrap_or_default();
                    ctx.prompt("cache", "Limit of the build cache", vec![Field::new("GB (empty: default)", now)]);
                } else {
                    ctx.prompt("idle", "Stop an idle builder", vec![Field::new("Seconds (0 to 604800)", number(&b["idle_secs"]).to_string())]);
                }
            }
            (ABOUT, KeyCode::Char('y')) => ctx.copy(PROJECT),
            _ => return false,
        }
        true
    }
}

impl Screen for Settings {
    fn id(&self) -> &'static str {
        "settings"
    }
    fn title(&self) -> &'static str {
        "Settings"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        self.view.wrap = true;
        self.view.top();
        self.error.clear();
        self.refresh(ctx);
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        self.visible = false;
        self.show_secrets = false;
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        if self.engine.on_event(kind, event) && self.visible {
            self.refresh(ctx);
        }
        let slot = match kind {
            "proxy" => &mut self.proxy,
            "routerports" => &mut self.ports,
            "domains" => &mut self.domains,
            "status" => &mut self.docker,
            "dockersock" => &mut self.socket,
            "buildwith" => &mut self.build_with,
            // One answers a switch, the other saved settings: the same shape.
            "nativebuild" | "buildersettings" => &mut self.builder,
            "about" => &mut self.about,
            "usedcontext" => {
                self.error = event["error"].as_str().unwrap_or("").to_owned();
                ctx.send("dockersock", Value::Null);
                return;
            }
            "notice" => {
                if self.visible && event["kind"] == "error" {
                    self.error = event["text"].as_str().unwrap_or("").to_owned();
                }
                return;
            }
            _ => return,
        };
        *slot = Some(event.clone());
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if self.tabs.key(key, TABS.len()) {
            self.view.top();
            return true;
        }
        self.tab_key(key, ctx) || self.view.key(key)
    }

    fn on_mouse(&mut self, m: MouseEvent, _ctx: &mut Ctx) {
        if !self.tabs.click(m) {
            self.view.mouse(m);
        }
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        let what = std::mem::take(&mut self.context);
        if what.is_empty() {
            return;
        }
        self.error.clear();
        match tag {
            "context" => ctx.send("usecontext", json!({"name": what})),
            "buildwith" => ctx.send("buildwith", json!({"value": what})),
            _ => {}
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        self.error.clear();
        let value = |i: usize| values.get(i).map(|v| v.trim().to_owned()).unwrap_or_default();
        match tag {
            "proxy" => self.save_proxy(&values, ctx),
            "ports" => {
                let port = |i: usize| value(i).parse::<u16>().ok().filter(|p| *p > 0);
                match (port(0), port(1)) {
                    (Some(http), Some(https)) if http != https => ctx.send("setrouterports", json!({"value": {"http": http, "https": https}})),
                    _ => ctx.toast(ToastKind::Error, "Two different ports from 1 to 65535"),
                }
            }
            "cache" | "idle" => {
                let Some(b) = &self.builder else { return };
                let mut settings = json!({"cache_gb": b["cache_gb"], "idle_secs": b["idle_secs"]});
                if tag == "cache" {
                    settings["cache_gb"] = match value(0).as_str() {
                        "" => Value::Null,
                        v => match v.parse::<u32>() {
                            Ok(gb) if gb > 0 => json!(gb),
                            _ => {
                                ctx.toast(ToastKind::Error, "Give whole gigabytes, or nothing for the default");
                                return;
                            }
                        },
                    };
                } else {
                    match value(0).parse::<u32>() {
                        Ok(secs) if secs <= 604_800 => settings["idle_secs"] = json!(secs),
                        _ => {
                            ctx.toast(ToastKind::Error, "Give seconds from 0 to 604800");
                            return;
                        }
                    }
                }
                ctx.send("setbuildersettings", json!({"value": settings}));
            }
            _ => {}
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let inside = page::body(area, buf, theme, "Settings", focused);
        let body = self.tabs.render(inside, buf, theme, &TABS, focused);
        let lines = self.lines(theme, body.width);
        self.view.wrap = true;
        self.view.render(body, buf, &lines);
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        let mut all = vec![Action::new("1-5", C('1'), "tabs").hint()];
        all.extend(match self.tabs.at {
            NETWORK => vec![Action::new("e", C('e'), "edit the proxy and addresses").hint(), Action::new("x", C('x'), "show or hide passwords")],
            DOMAINS => vec![Action::new("p", C('p'), "change the router's ports").hint()],
            DOCKER => vec![Action::new("u", C('u'), "use the Piri context").hint(), Action::new("U", C('U'), "use the default context"), Action::new("y", C('y'), "copy DOCKER_HOST")],
            BUILDS => vec![
                Action::new("w", C('w'), "change who builds").hint(),
                Action::new("n", C('n'), "Forge on / off").hint(),
                Action::new("c", C('c'), "build cache limit"),
                Action::new("i", C('i'), "builder idle time"),
            ],
            _ => vec![Action::new("y", C('y'), "copy the project's address").hint()],
        });
        all
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
