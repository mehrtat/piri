//! Registries: the Docker Hub mirrors a pull tries (the fork's built-in ones
//! among them), their measured order and test; sign-ins, by token or through
//! the registry's own page; and private registries, by a trusted CA or as
//! insecure ones.
//!
//! The mirrors are measured and the certificates written by `piri registry`,
//! which this screen runs: measuring off the screen, changes in the terminal
//! (they need root).

use kiri_image::mirrors::{BUILT_IN, ORIGIN};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseEvent};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use serde_json::{Value, json};

use super::page::{self, Engine, Tabs, strings, text_of};
use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::tui::text::clean;
use crate::tui::widgets::{Cell, Column, Row, Table, TextView};

const TABS: [&str; 3] = ["Hub mirrors", "Logins", "Private registries"];
const HUB_MIRRORS: usize = 0;
const LOGINS: usize = 1;
const PRIVATE: usize = 2;

/// Docker Hub's key in the sign-ins (ui/logins.rs).
const HUB_KEY: &str = "https://index.docker.io/v1/";
const INSECURE: &str = "insecure-registries";
const MIRRORS: &str = "registry-mirrors";

/// One line of `piri registry mirror order`.
#[derive(Debug, Clone, Default, PartialEq)]
struct Measured {
    host: String,
    /// "12 ms" or "no answer".
    time: String,
    from: String,
    /// What the test said of its alpine:latest; "" without a test.
    test: String,
}

/// daemon.json's lists, as the engine reports them.
#[derive(Debug, Default)]
struct Config {
    insecure: Vec<String>,
    mirrors: Vec<String>,
    path: String,
    problems: Vec<String>,
}

/// A sign-in through the registry's own page, as far as it has got.
#[derive(Debug, Default)]
struct Web {
    reg: String,
    state: String,
    code: String,
    url: String,
    user: String,
    error: String,
    tool: String,
    profile: String,
}

#[derive(Debug, PartialEq)]
enum Pending {
    None,
    Builtin(bool),
    Untrust(String),
    Logout(String),
    /// daemon.json's lists, one of them changed.
    Save(&'static str, Vec<String>),
    Insecure(String),
}

#[derive(Debug)]
pub struct Registries {
    engine: Engine,
    tabs: Tabs,
    visible: bool,
    measured: Option<Vec<Measured>>,
    /// Unknown until measured: it is in a file the measurement reads.
    builtin: Option<bool>,
    measuring: bool,
    measure_error: String,
    config: Option<Config>,
    config_error: String,
    logins: Option<Vec<(String, String, String)>>,
    login_note: (bool, String),
    web: Option<Web>,
    profiles: Vec<String>,
    certs: Option<Vec<(String, Vec<String>)>>,
    certs_error: String,
    mirror_table: Table,
    login_table: Table,
    private_table: Table,
    pending: Pending,
}

/// A mirror's address as the host the pull asks.
fn host_of(address: &str) -> String {
    let s = address.trim();
    s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(s).trim_end_matches('/').to_ascii_lowercase()
}

/// The hosts of `piri registry mirror order [--test]` and whether the built-in
/// ones are on (crates/kiri/src/registry.rs `show` writes these lines).
fn parse_order(out: &str) -> (Vec<Measured>, bool) {
    let mut all = Vec::new();
    let mut builtin = true;
    for line in out.lines() {
        if line.starts_with("The built-in mirrors are off") {
            builtin = false;
            continue;
        }
        let Some((number, rest)) = line.trim_start().split_once(". ") else { continue };
        if number.parse::<u32>().is_err() {
            continue;
        }
        let mut words = rest.split_whitespace();
        let Some(host) = words.next() else { continue };
        let time = match words.next() {
            Some("no") => {
                words.next();
                "no answer".to_owned()
            }
            Some(n) => {
                words.next();
                format!("{n} ms")
            }
            None => continue,
        };
        let from = match words.next() {
            Some("Docker") => {
                words.next();
                "Docker Hub".to_owned()
            }
            Some(w) => w.to_owned(),
            None => String::new(),
        };
        let test = words.collect::<Vec<_>>().join(" ");
        all.push(Measured { host: clean(host), time: clean(&time), from: clean(&from), test: clean(&test) });
    }
    (all, builtin)
}

/// The hosts and files of `piri registry ls`: a host on a line of its own,
/// its files indented under it.
fn parse_certs(out: &str) -> Vec<(String, Vec<String>)> {
    let mut all: Vec<(String, Vec<String>)> = Vec::new();
    for line in out.lines() {
        if let Some(file) = line.strip_prefix("  ") {
            if let Some((_, files)) = all.last_mut() {
                files.push(clean(file.trim()));
            }
        } else if kiri_image::tls::valid_host(line.trim()) {
            all.push((line.trim().to_owned(), Vec::new()));
        }
    }
    all
}

fn server_name(key: &str) -> String {
    if key == HUB_KEY { "Docker Hub".to_owned() } else { clean(key) }
}

impl Default for Registries {
    fn default() -> Registries {
        Registries {
            engine: Engine::default(),
            tabs: Tabs::default(),
            visible: false,
            measured: None,
            builtin: None,
            measuring: false,
            measure_error: String::new(),
            config: None,
            config_error: String::new(),
            logins: None,
            login_note: (false, String::new()),
            web: None,
            profiles: Vec::new(),
            certs: None,
            certs_error: String::new(),
            mirror_table: Table::new(vec![
                Column::new("#", 2).right(),
                Column::new("MIRROR", 24).grow(2),
                Column::new("TIME", 9).right(),
                Column::new("FROM", 11),
                Column::new("ALPINE TEST", 12).grow(3).optional(1),
            ]),
            login_table: Table::new(vec![Column::new("REGISTRY", 18).grow(2), Column::new("USER", 12).grow(1), Column::new("KEPT IN", 14).grow(1).optional(1)]),
            private_table: Table::new(vec![Column::new("HOST", 24).grow(1), Column::new("FILES", 20).grow(2).optional(1)]),
            pending: Pending::None,
        }
    }
}

impl Registries {
    /// The rows of a pull: what was measured, with daemon.json's mirrors the
    /// command does not time before them; before a measurement, what is known.
    fn mirrors(&self) -> Vec<Measured> {
        let listed: Vec<String> = self.config.iter().flat_map(|c| &c.mirrors).map(|m| host_of(m)).collect();
        let row = |host: &str, from: &str| Measured { host: clean(host), time: "-".into(), from: from.into(), test: String::new() };
        match &self.measured {
            Some(measured) => {
                let mut all: Vec<Measured> = listed.iter().filter(|h| !measured.iter().any(|m| &m.host == *h)).map(|h| row(h, "daemon.json")).collect();
                all.extend(measured.iter().cloned().map(|mut m| {
                    if listed.contains(&m.host) {
                        m.from = "daemon.json".into();
                    }
                    m
                }));
                all
            }
            None => {
                let mut all: Vec<Measured> = listed.iter().map(|h| row(h, "daemon.json")).collect();
                all.extend(BUILT_IN.iter().filter(|b| !listed.iter().any(|h| h == *b)).map(|b| row(b, "built-in")));
                all.push(row(ORIGIN, "Docker Hub"));
                all
            }
        }
    }

    fn redraw_tables(&mut self) {
        // Only what was timed has a place in the order.
        let mut place = 0;
        let measured = self.measured.is_some();
        let rows = self
            .mirrors()
            .into_iter()
            .map(|m| {
                let time_tone = match m.time.as_str() {
                    "no answer" => Tone::Err,
                    "-" => Tone::Faint,
                    _ => Tone::Ok,
                };
                let test_tone = if m.test.contains("DIFFERS") || m.test.starts_with("failed") { Tone::Err } else { Tone::Muted };
                let number = if measured && m.time != "-" {
                    place += 1;
                    place.to_string()
                } else {
                    "-".to_owned()
                };
                Row {
                    id: m.host.clone(),
                    cells: vec![Cell::new(number), Cell::new(m.host), Cell::new(m.time).tone(time_tone), Cell::new(m.from).tone(Tone::Muted), Cell::new(m.test).tone(test_tone)],
                    ..Row::default()
                }
            })
            .collect();
        self.mirror_table.set_rows(rows);
        let rows = self
            .logins
            .iter()
            .flatten()
            .map(|(server, user, via)| Row { id: server.clone(), cells: vec![Cell::new(server_name(server)), Cell::clean(user), Cell::clean(via).tone(Tone::Muted)], ..Row::default() })
            .collect();
        self.login_table.set_rows(rows);
        let certs = self.certs.iter().flatten().map(|(host, files)| Row {
            id: format!("cert:{host}"),
            cells: vec![Cell::clean(host), Cell::new(files.join(", ")).tone(Tone::Muted)],
            group: "Trusted certificates".into(),
            ..Row::default()
        });
        let insecure = self.config.iter().flat_map(|c| &c.insecure).map(|host| Row {
            id: format!("insecure:{host}"),
            cells: vec![Cell::clean(host), Cell::new("no verified certificate").tone(Tone::Warn)],
            group: "Insecure (not verified)".into(),
            ..Row::default()
        });
        let rows = certs.chain(insecure).collect();
        self.private_table.set_rows(rows);
    }

    /// Asks for what is local and cheap; mirrors are timed only on a key.
    fn refresh(&self, ctx: &mut Ctx) {
        ctx.send("logins", Value::Null);
        ctx.send("registryconfig", Value::Null);
        ctx.capture(page::piri(&["registry", "ls"]), "registries-ls");
    }

    fn measure(&mut self, test: bool, ctx: &mut Ctx) {
        if self.measuring {
            ctx.toast(ToastKind::Info, "Still measuring");
            return;
        }
        self.measuring = true;
        self.measure_error.clear();
        let mut args = vec!["registry", "mirror", "order"];
        if test {
            args.push("--test");
        }
        ctx.capture(page::piri(&args), "registries-order");
    }

    /// daemon.json's list `key`, when it was read: nothing is saved over a
    /// list that is not known.
    fn list(&self, key: &str, ctx: &mut Ctx) -> Option<Vec<String>> {
        let Some(config) = &self.config else {
            ctx.toast(ToastKind::Info, "daemon.json has not been read from the engine");
            return None;
        };
        Some(if key == INSECURE { config.insecure.clone() } else { config.mirrors.clone() })
    }

    fn save(key: &str, entries: &[String], ctx: &mut Ctx) {
        ctx.send("setregistryconfig", json!({"value": {key: entries}}));
    }

    fn mirrors_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let current = self.mirror_table.current_id().map(str::to_owned);
        match key.code {
            KeyCode::Char('t') => self.measure(false, ctx),
            KeyCode::Char('T') => self.measure(true, ctx),
            KeyCode::Char('b') => match self.builtin {
                Some(on) => {
                    self.pending = Pending::Builtin(!on);
                    let what = if on { "Pulls from Docker Hub will no longer try the built-in mirrors." } else { "Pulls from Docker Hub will try the built-in mirrors again." };
                    ctx.confirm("builtin", if on { "Built-in mirrors off" } else { "Built-in mirrors on" }, vec![what.to_owned(), "Runs in this terminal as root.".to_owned()]);
                }
                None => ctx.toast(ToastKind::Info, "Measure first (t): that reads the current setting"),
            },
            KeyCode::Char('a') => ctx.prompt("mirror", "Add a Docker Hub mirror (daemon.json)", vec![Field::new("https://host", "")]),
            KeyCode::Char('d') => {
                let Some(host) = current else { return true };
                let Some(mut list) = self.list(MIRRORS, ctx) else { return true };
                if !list.iter().any(|m| host_of(m) == host) {
                    ctx.toast(ToastKind::Info, "Only daemon.json's mirrors can be removed here");
                    return true;
                }
                list.retain(|m| host_of(m) != host);
                self.pending = Pending::Save(MIRRORS, list);
                ctx.confirm("save", "Remove mirror", vec![format!("Remove {host} from daemon.json's registry-mirrors?")]);
            }
            KeyCode::Char('y') => {
                if let Some(host) = current {
                    ctx.copy(host);
                }
            }
            _ => return page::table_move(&mut self.mirror_table, key),
        }
        true
    }

    fn web_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let Some(web) = &mut self.web else { return false };
        match (key.code, web.state.as_str()) {
            (KeyCode::Esc, _) => {
                if !matches!(web.state.as_str(), "done" | "failed" | "notool") {
                    ctx.send("weblogincancel", Value::Null);
                }
                self.web = None;
            }
            (KeyCode::Char('u'), _) if !web.url.is_empty() => ctx.copy(web.url.clone()),
            (KeyCode::Char('c'), _) if !web.code.is_empty() => ctx.copy(web.code.clone()),
            // The CLI waits for Enter before it goes on (and would open a
            // browser, which a server does not have).
            (KeyCode::Enter, "code") => {
                ctx.send("webloginopen", Value::Null);
                web.state = "waiting".into();
            }
            (KeyCode::Enter, "sso") => {
                web.state = "waiting".into();
                ctx.send("webloginsso", json!({"name": "ecr", "value": {"profile": web.profile}}));
            }
            (KeyCode::Enter, "mfa") => ctx.prompt("mfa", "The code from your MFA device", vec![Field::new("6 digits", "")]),
            (KeyCode::Enter, "done" | "failed" | "notool") => self.web = None,
            _ => return false,
        }
        true
    }

    fn logins_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if self.web_key(key, ctx) {
            return true;
        }
        let current = self.login_table.current_id().map(str::to_owned);
        match key.code {
            KeyCode::Char('n') => ctx.prompt(
                "login",
                "Sign in to a registry",
                vec![Field::new("Registry (empty: Docker Hub)", ""), Field::new("Username", ""), Field::secret("Password or access token")],
            ),
            KeyCode::Char('w') => ctx.prompt("web", "Sign in through the registry's own page", vec![Field::new("docker, ghcr or ecr", "docker")]),
            KeyCode::Char('d') => {
                if let Some(server) = current {
                    let body = vec![format!("Remove the saved sign-in for {}?", server_name(&server))];
                    self.pending = Pending::Logout(server);
                    ctx.confirm("logout", "Sign out", body);
                }
            }
            KeyCode::Char('y') => {
                if let Some(server) = current {
                    ctx.copy(server);
                }
            }
            _ => return page::table_move(&mut self.login_table, key),
        }
        true
    }

    fn private_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let current = self.private_table.current_id().and_then(|id| id.split_once(':')).map(|(kind, host)| (kind.to_owned(), host.to_owned()));
        match key.code {
            KeyCode::Char('t') => ctx.prompt(
                "trust",
                "Trust a private registry's certificate",
                vec![
                    Field::new("Host (registry.lan:5000)", ""),
                    Field::new("CA file (empty: ask it)", ""),
                    Field::new("Client certificate (optional)", ""),
                    Field::new("Client key (optional)", ""),
                ],
            ),
            KeyCode::Char('i') => ctx.prompt("insecure", "Add an insecure registry", vec![Field::new("Host or network", "")]),
            KeyCode::Char('d') => match current {
                Some((kind, host)) if kind == "cert" => {
                    let body = vec![
                        format!("Remove the certificates of {} from /etc/docker/certs.d.", clean(&host)),
                        "Pulls, pushes and sign-ins there stop working if its CA is private.".to_owned(),
                        "Runs in this terminal as root.".to_owned(),
                    ];
                    self.pending = Pending::Untrust(host);
                    ctx.confirm("untrust", "Remove trust", body);
                }
                Some((_, host)) => {
                    let Some(mut list) = self.list(INSECURE, ctx) else { return true };
                    list.retain(|h| h != &host);
                    self.pending = Pending::Save(INSECURE, list);
                    ctx.confirm("save", "Remove", vec![format!("Require a verified certificate from {} again?", clean(&host))]);
                }
                None => {}
            },
            KeyCode::Char('y') => {
                if let Some((_, host)) = current {
                    ctx.copy(host);
                }
            }
            _ => return page::table_move(&mut self.private_table, key),
        }
        true
    }

    fn web_lines(web: &Web, theme: &Theme, width: u16) -> Vec<Line<'static>> {
        let name = match web.reg.as_str() {
            "docker" => "Docker Hub",
            "ghcr" => "GitHub (ghcr.io)",
            "ecr" => "Amazon ECR",
            other => other,
        };
        let mut lines = vec![page::heading(theme, format!("Sign in to {}", clean(name)))];
        let big = |label: &str, value: &str| Line::from(vec![Span::styled(format!("{label:<7}"), theme.fg(Tone::Muted)), Span::styled(value.to_owned(), theme.bold(Tone::Light))]);
        if !web.url.is_empty() {
            lines.push(big("Open", &web.url));
        }
        if !web.code.is_empty() {
            lines.push(big("Code", &web.code));
        }
        let keys: &[(&str, &str)] = match web.state.as_str() {
            "code" => {
                lines.push(page::note(theme, "Open the address on any computer, press Enter here, then type the code there."));
                &[("Enter", "go on"), ("u", "copy address"), ("c", "copy code"), ("Esc", "cancel")]
            }
            "waiting" => {
                lines.push(page::note(theme, "Waiting for the sign-in to finish…"));
                &[("u", "copy address"), ("c", "copy code"), ("Esc", "cancel")]
            }
            "sso" => {
                lines.push(page::note(theme, format!("The SSO session of profile {} has expired.", web.profile)));
                &[("Enter", "sign in with AWS SSO"), ("Esc", "cancel")]
            }
            "mfa" => {
                lines.push(page::note(theme, "AWS asks for the code of your MFA device."));
                &[("Enter", "type the code"), ("Esc", "cancel")]
            }
            "done" => {
                lines.push(Line::styled(format!("Signed in{}{}", if web.user.is_empty() { "" } else { " as " }, web.user), theme.fg(Tone::Ok)));
                &[("Esc", "close")]
            }
            "notool" => {
                lines.extend(page::error(theme, &format!("The `{}` command is needed for this and was not found on this machine. Sign in with a token instead (n).", web.tool)));
                &[("Esc", "close")]
            }
            "failed" => {
                lines.extend(page::error(theme, &web.error));
                &[("Esc", "close")]
            }
            _ => {
                lines.push(page::note(theme, "Starting…"));
                &[("Esc", "cancel")]
            }
        };
        lines.push(Line::default());
        lines.extend(page::keys(theme, width, keys));
        lines
    }

    /// The lines above each tab's table, and those below it.
    fn around(&self, theme: &Theme, width: u16) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
        let mut top = self.engine.lines(theme);
        let mut under = Vec::new();
        match self.tabs.at {
            HUB_MIRRORS => {
                let builtin = match self.builtin {
                    Some(true) => "built-in mirrors on",
                    Some(false) => "built-in mirrors off",
                    None => "built-in mirrors: not read yet",
                };
                let state = if self.measuring {
                    "Measuring every mirror…"
                } else if self.measured.is_some() {
                    "A pull tries them in this order, fastest first from here."
                } else {
                    "Not measured yet: t times them, T also tests what they serve."
                };
                top.push(Line::raw(state));
                top.push(page::note(theme, format!("Docker Hub last resort · {builtin}")));
                under.extend(page::error(theme, &self.measure_error).into_iter().take(if self.measure_error.is_empty() { 0 } else { 3 }));
                under.extend(page::keys(theme, width, &[("t", "measure"), ("T", "test"), ("b", "built-in"), ("a", "add"), ("d", "remove"), ("y", "copy")]));
            }
            LOGINS => {
                let (ok, note) = &self.login_note;
                if !note.is_empty() {
                    if *ok {
                        top.push(Line::styled(note.clone(), theme.fg(Tone::Ok)));
                    } else {
                        top.extend(page::error(theme, note));
                    }
                }
                under.extend(page::keys(theme, width, &[("n", "sign in"), ("w", "web sign-in"), ("d", "sign out"), ("y", "copy")]));
            }
            _ => {
                if !self.certs_error.is_empty() {
                    top.extend(page::error(theme, &self.certs_error));
                }
                if !self.config_error.is_empty() {
                    top.extend(page::error(theme, &format!("daemon.json: {}", self.config_error)));
                }
                if let Some(c) = &self.config {
                    for p in &c.problems {
                        top.push(Line::styled(format!("Skipped: {p}"), theme.fg(Tone::Warn)));
                    }
                    under.push(page::note(theme, format!("daemon.json: {}", c.path)));
                }
                under.extend(page::keys(theme, width, &[("t", "trust a CA"), ("i", "add insecure"), ("d", "remove"), ("y", "copy")]));
            }
        }
        (top, under)
    }
}

impl Screen for Registries {
    fn id(&self) -> &'static str {
        "registries"
    }
    fn title(&self) -> &'static str {
        "Registries"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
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
            "registryconfig" => {
                if let Some(e) = event["error"].as_str() {
                    self.config_error = e.to_owned();
                    self.config = None;
                } else {
                    self.config_error.clear();
                    self.config = Some(Config {
                        insecure: strings(&event[INSECURE]),
                        mirrors: strings(&event[MIRRORS]),
                        path: text_of(&event["path"]),
                        problems: strings(&event["problems"]).iter().map(|p| clean(p)).collect(),
                    });
                }
                self.redraw_tables();
            }
            "logins" => {
                let field = |i: &Value, k: &str| i[k].as_str().unwrap_or("").to_owned();
                self.logins = Some(event["items"].as_array().into_iter().flatten().map(|i| (field(i, "server"), field(i, "username"), field(i, "via"))).collect());
                self.redraw_tables();
            }
            "login" => {
                let server = server_name(event["server"].as_str().unwrap_or(""));
                self.login_note = match event["error"].as_str() {
                    Some(e) => (false, format!("{server}: {e}")),
                    None => (true, format!("Signed in to {server}")),
                };
            }
            "weblogin" => {
                let Some(web) = &mut self.web else { return };
                if event["reg"].as_str() != Some(web.reg.as_str()) {
                    return;
                }
                web.state = text_of(&event["state"]);
                for (to, key) in [(&mut web.code, "code"), (&mut web.url, "url"), (&mut web.user, "user"), (&mut web.tool, "tool")] {
                    if event[key].is_string() {
                        *to = text_of(&event[key]);
                    }
                }
                web.error = event["error"].as_str().unwrap_or("").to_owned();
            }
            "awsprofiles" => {
                if !self.web.as_ref().is_some_and(|w| w.reg == "ecr" && w.state == "profiles") {
                    return;
                }
                if event["tool"] != true {
                    if let Some(web) = &mut self.web {
                        web.state = "notool".into();
                        web.tool = "aws".into();
                    }
                    return;
                }
                self.profiles = strings(&event["items"]).iter().map(|p| clean(p)).collect();
                let label = format!("AWS profile ({})", self.profiles.join(", "));
                let first = self.profiles.first().cloned().unwrap_or_default();
                ctx.prompt("profile", "Sign in to Amazon ECR", vec![Field::new(label, first)]);
            }
            "tui-cmd" => {
                let out = event["out"].as_str().unwrap_or("");
                let failed = || {
                    let err = event["err"].as_str().unwrap_or("").trim();
                    if err.is_empty() { "the command failed".to_owned() } else { err.to_owned() }
                };
                match event["tag"].as_str() {
                    Some("registries-order") => {
                        self.measuring = false;
                        if event["ok"] == true {
                            let (measured, builtin) = parse_order(out);
                            self.measured = Some(measured);
                            self.builtin = Some(builtin);
                        } else {
                            self.measure_error = failed();
                        }
                        self.redraw_tables();
                    }
                    Some("registries-ls") => {
                        if event["ok"] == true {
                            self.certs_error.clear();
                            self.certs = Some(parse_certs(out));
                        } else {
                            self.certs_error = failed();
                        }
                        self.redraw_tables();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if self.tabs.key(key, TABS.len()) {
            return true;
        }
        match self.tabs.at {
            HUB_MIRRORS => self.mirrors_key(key, ctx),
            LOGINS => self.logins_key(key, ctx),
            _ => self.private_key(key, ctx),
        }
    }

    fn on_mouse(&mut self, m: MouseEvent, _ctx: &mut Ctx) {
        if self.tabs.click(m) {
            return;
        }
        match self.tabs.at {
            HUB_MIRRORS => self.mirror_table.mouse(m),
            LOGINS => self.login_table.mouse(m),
            _ => self.private_table.mouse(m),
        };
    }

    fn on_filter(&mut self, filter: &str) {
        self.mirror_table.set_filter(filter);
        self.login_table.set_filter(filter);
        self.private_table.set_filter(filter);
    }

    fn on_confirm(&mut self, _tag: &str, ctx: &mut Ctx) {
        match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::Builtin(on) => {
                // Read again after: whether it was saved is not known here.
                self.measured = None;
                self.builtin = None;
                self.redraw_tables();
                ctx.run(page::as_root(page::piri(&["registry", "mirror", "builtin", if on { "on" } else { "off" }])));
            }
            Pending::Untrust(host) => {
                self.certs = None;
                ctx.run(page::as_root(page::piri(&["registry", "rm", &host])));
                ctx.capture(page::piri(&["registry", "ls"]), "registries-ls");
            }
            Pending::Logout(server) => ctx.send("logout", json!({"name": server})),
            Pending::Save(key, list) => Self::save(key, &list, ctx),
            Pending::Insecure(host) => {
                if let Some(mut list) = self.list(INSECURE, ctx) {
                    list.push(host);
                    Self::save(INSECURE, &list, ctx);
                }
            }
            Pending::None => {}
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        let value = |i: usize| values.get(i).map(|v| v.trim().to_owned()).unwrap_or_default();
        match tag {
            "mirror" if !value(0).is_empty() => {
                if let Some(mut list) = self.list(MIRRORS, ctx) {
                    list.push(value(0));
                    Self::save(MIRRORS, &list, ctx);
                }
            }
            "insecure" if !value(0).is_empty() => {
                let body = vec![
                    format!("{} will be reached without a verified certificate (over plain HTTP if need be).", clean(&value(0))),
                    "Whoever is on the network path can read and change what is pulled and pushed.".to_owned(),
                ];
                self.pending = Pending::Insecure(value(0));
                ctx.confirm("insecure", "Trust without verifying", body);
            }
            "trust" => {
                let host = value(0);
                if !kiri_image::tls::valid_host(&host) {
                    ctx.toast(ToastKind::Error, "Give the host as images name it: registry.example.com or 10.0.0.5:5000");
                    return;
                }
                let (ca, cert, client_key) = (value(1), value(2), value(3));
                if cert.is_empty() != client_key.is_empty() {
                    ctx.toast(ToastKind::Error, "A client certificate needs its key, and a key its certificate");
                    return;
                }
                let mut args = vec!["registry", "trust", host.as_str()];
                for (flag, file) in [("--ca", &ca), ("--client-cert", &cert), ("--client-key", &client_key)] {
                    if !file.is_empty() {
                        args.extend([flag, file.as_str()]);
                    }
                }
                // Without a CA file, the command shows the fingerprint and asks.
                ctx.run(page::as_root(page::piri(&args)));
                ctx.capture(page::piri(&["registry", "ls"]), "registries-ls");
            }
            "login" => {
                let (server, username) = (value(0), value(1));
                // A password may begin or end with a space.
                let secret = values.get(2).cloned().unwrap_or_default();
                if username.is_empty() || secret.is_empty() {
                    ctx.toast(ToastKind::Error, "A username and a password or token are needed");
                    return;
                }
                let server = if server.is_empty() { HUB_KEY.to_owned() } else { server };
                self.login_note = (true, format!("Signing in to {}…", server_name(&server)));
                ctx.send("login", json!({"name": server, "value": {"username": username, "secret": secret}}));
            }
            "web" => {
                let reg = value(0).to_ascii_lowercase();
                if !matches!(reg.as_str(), "docker" | "ghcr" | "ecr") {
                    ctx.toast(ToastKind::Error, "Web sign-in knows docker, ghcr and ecr; use n for any other registry");
                    return;
                }
                if reg == "ecr" {
                    self.web = Some(Web { reg, state: "profiles".into(), ..Web::default() });
                    ctx.send("awsprofiles", Value::Null);
                } else {
                    ctx.send("weblogin", json!({"name": reg}));
                    self.web = Some(Web { reg, ..Web::default() });
                }
            }
            "profile" if !value(0).is_empty() => {
                if let Some(web) = &mut self.web {
                    web.profile = value(0);
                    web.state = String::new();
                    ctx.send("weblogin", json!({"name": "ecr", "value": {"profile": web.profile}}));
                }
            }
            "mfa" => {
                let code = value(0);
                if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) {
                    if let Some(web) = &mut self.web {
                        web.state = "waiting".into();
                    }
                    ctx.send("webloginmfa", json!({"name": "ecr", "value": {"code": code}}));
                } else {
                    ctx.toast(ToastKind::Error, "An MFA code is six digits");
                }
            }
            _ => {}
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let inside = page::body(area, buf, theme, "Registries", focused);
        let body = self.tabs.render(inside, buf, theme, &TABS, focused);
        if self.tabs.at == LOGINS
            && let Some(web) = &self.web
        {
            let lines = Self::web_lines(web, theme, body.width);
            TextView::wrapped().render(body, buf, &lines);
            return;
        }
        let (top, under) = self.around(theme, body.width);
        let (top_area, rest) = page::split(body, page::rows(&top, body.width).min(body.height / 2));
        TextView::wrapped().render(top_area, buf, &top);
        let (table_area, under_area) = page::split(rest, rest.height.saturating_sub(page::rows(&under, body.width)));
        match self.tabs.at {
            HUB_MIRRORS => self.mirror_table.render(table_area, buf, theme, focused, "Nothing"),
            LOGINS => {
                let empty = if self.logins.is_some() { "Not signed in anywhere. n signs in." } else { "Loading…" };
                self.login_table.render(table_area, buf, theme, focused, empty);
            }
            _ => {
                let empty = if self.certs.is_some() { "No private registry is set up. t trusts a CA." } else { "Loading…" };
                self.private_table.render(table_area, buf, theme, focused, empty);
            }
        }
        TextView::wrapped().render(under_area, buf, &under);
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        let mut all = vec![Action::new("1-3", C('1'), "tabs").hint()];
        match self.tabs.at {
            HUB_MIRRORS => all.extend([
                Action::new("t", C('t'), "measure the mirrors").hint(),
                Action::new("T", C('T'), "measure and test them").hint(),
                Action::new("b", C('b'), "built-in mirrors on / off"),
                Action::new("a", C('a'), "add a mirror (daemon.json)"),
                Action::new("d", C('d'), "remove a daemon.json mirror"),
                Action::new("y", C('y'), "copy the host"),
            ]),
            LOGINS => all.extend([
                Action::new("n", C('n'), "sign in").hint(),
                Action::new("w", C('w'), "web sign-in").hint(),
                Action::new("d", C('d'), "sign out").hint(),
                Action::new("y", C('y'), "copy the server"),
            ]),
            _ => all.extend([
                Action::new("t", C('t'), "trust a CA").hint(),
                Action::new("i", C('i'), "add an insecure registry").hint(),
                Action::new("d", C('d'), "remove").hint(),
                Action::new("y", C('y'), "copy the host"),
            ]),
        }
        all
    }
}

#[cfg(test)]
#[path = "registries_tests.rs"]
mod tests;
