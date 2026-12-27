//! Share: the account and signing in without a browser here, the public links
//! this UI holds open and the account's others, and sharing a container or a
//! port. A share publishes something on the internet, so each asks first.

use std::collections::{BTreeMap, HashMap, VecDeque};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use serde_json::{Value, json};

use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::tui::text::{bytes, clean};
use crate::tui::widgets::{Cell, Column, Row, Table, TextView, panel, put};

/// Ports the window never offers as a web link (ui/index.html NOT_HTTP),
/// and others that only trouble comes from publishing.
const NOT_WEB: [u16; 22] = [22, 25, 53, 1433, 1521, 1883, 2181, 2375, 2376, 3306, 5432, 5672, 5984, 6379, 6443, 8086, 9042, 9092, 9200, 11211, 27017, 3389];
/// Images that hold data or an administration port.
const DATABASES: [&str; 12] = ["postgres", "mysql", "mariadb", "redis", "valkey", "mongo", "mssql", "cassandra", "elasticsearch", "clickhouse", "memcached", "rabbitmq"];
/// Seconds between two looks at `piri share` processes' traffic and at the
/// account's tunnels.
const TRAFFIC: u32 = 2;
const TUNNELS: u32 = 10;
/// Requests kept for each link.
const RECENT: usize = 50;

/// What must be read before something becomes public: `what` is the exact
/// container or port, `ports` what it listens on, `image` its image or "".
pub(super) fn public_warning(what: &str, ports: &[u16], image: &str, protected: bool) -> Vec<String> {
    let mut lines = vec![format!("{what} becomes PUBLIC on the internet: anyone with the link can reach it.")];
    if !protected {
        lines.push("NO PASSWORD: nothing stops a visitor.".to_owned());
    }
    let repository = image.rsplit('/').next().unwrap_or("").split([':', '@']).next().unwrap_or("").to_ascii_lowercase();
    if let Some(port) = ports.iter().find(|p| NOT_WEB.contains(p)) {
        lines.push(format!("WARNING: port {port} is a database or another service not meant to be public."));
    } else if DATABASES.iter().any(|d| repository.contains(d)) {
        lines.push(format!("WARNING: {} looks like a database, not a web page.", clean(image)));
    }
    lines
}

/// A password as the engine takes it: a passcode, or `user:password`.
pub(super) fn valid_passcode(s: &str) -> bool {
    !s.is_empty() && !s.contains(['\r', '\n', '\0']) && s.split_once(':').is_none_or(|(_, pass)| !pass.is_empty())
}

#[derive(Debug, Clone, Default)]
struct Container {
    id: String,
    name: String,
    raw: String,
    image: String,
    /// Published TCP ports: (in the container, on this server), lowest first.
    ports: Vec<(u16, u16)>,
}

/// A link this UI opened.
#[derive(Debug, Clone, Default)]
struct Link {
    source: String,
    target: String,
    url: String,
    state: String,
    protected: bool,
    requests: u64,
    bytes_in: u64,
    bytes_out: u64,
    reason: String,
    failed: bool,
    warning: String,
    /// The account's own domains that reach it too.
    domains: Vec<String>,
    recent: VecDeque<String>,
}

#[derive(Debug, Default)]
struct Login {
    code: String,
    uri: String,
}

/// What a form asked to publish, waiting for the yes.
#[derive(Debug, Clone, PartialEq)]
struct Pending {
    /// What the engine is given: a container's name, a port or `host:port`.
    source: String,
    name: String,
    auth: String,
    /// The port on this server, for a container.
    port: Option<u16>,
}

/// What `resolve` found for what was typed.
#[derive(Debug)]
struct Found {
    source: String,
    port: Option<u16>,
    what: String,
    ports: Vec<u16>,
    image: String,
}

#[derive(Debug)]
pub struct Share {
    table: Table,
    /// The `shareaccount` answer.
    account: Option<Value>,
    usage: Option<Value>,
    links: BTreeMap<u64, Link>,
    served: Value,
    /// The account's tunnels, as `sharetunnels` last listed them.
    tunnels: Vec<Value>,
    limit: Option<u64>,
    tunnels_error: String,
    /// What each `piri share` here has served, by URL: requests, in, out.
    traffic: HashMap<String, (u64, u64, u64)>,
    containers: Vec<Container>,
    stopped: bool,
    signing_in: bool,
    login: Option<Login>,
    error: String,
    /// Passwords sent from here, by link: the engine never says them back.
    codes: HashMap<u64, String>,
    starting: HashMap<String, String>,
    locking: HashMap<u64, Option<String>>,
    reveal: bool,
    pending: Option<Pending>,
    /// Links and tunnels a confirm is about.
    stop_links: Vec<u64>,
    stop_tunnels: Vec<String>,
    unlock: Option<u64>,
    visible: bool,
    seconds: u32,
    view: TextView,
}

impl Default for Share {
    fn default() -> Share {
        Share {
            table: Table::new(vec![
                Column::new("", 1),
                Column::new("NAME", 12).grow(2),
                Column::new("ADDRESS", 18).grow(4),
                Column::new("STATE", 10),
                Column::new("LOCK", 4).optional(2),
                Column::new("SERVED", 8).right().optional(1),
            ]),
            account: None,
            usage: None,
            links: BTreeMap::new(),
            served: Value::Null,
            tunnels: Vec::new(),
            limit: None,
            tunnels_error: String::new(),
            traffic: HashMap::new(),
            containers: Vec::new(),
            stopped: false,
            signing_in: false,
            login: None,
            error: String::new(),
            codes: HashMap::new(),
            starting: HashMap::new(),
            locking: HashMap::new(),
            reveal: false,
            pending: None,
            stop_links: Vec::new(),
            stop_tunnels: Vec::new(),
            unlock: None,
            visible: false,
            seconds: 0,
            view: TextView::wrapped(),
        }
    }
}

fn text_of(v: &Value) -> String {
    clean(v.as_str().unwrap_or(""))
}

fn containers_of(event: &Value) -> Vec<Container> {
    let mut all: Vec<Container> = event["containers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["State"] == "running")
        .filter_map(|c| {
            let mut ports: Vec<(u16, u16)> = c["Ports"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| p["Type"].as_str().is_none_or(|t| t == "tcp"))
                .filter_map(|p| Some((u16::try_from(p["PrivatePort"].as_u64()?).ok()?, u16::try_from(p["PublicPort"].as_u64()?).ok().filter(|p| *p > 0)?)))
                .collect();
            ports.sort_unstable();
            // IPv4 and IPv6 bindings of one port are one.
            ports.dedup();
            if ports.is_empty() {
                return None;
            }
            let raw = c["Names"][0].as_str()?.trim_start_matches('/').to_owned();
            Some(Container { id: c["Id"].as_str().unwrap_or("").to_owned(), name: clean(&raw), raw, image: text_of(&c["Image"]), ports })
        })
        .collect();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

/// What the typed target and host port mean, as `piri share` reads them.
fn resolve(containers: &[Container], target: &str, port: &str) -> Result<Found, String> {
    let target = target.trim();
    let port = port.trim();
    let publishing = |host: u16| containers.iter().find_map(|c| c.ports.iter().find(|p| p.1 == host).map(|p| (c, p.0)));
    let number = |s: &str| s.parse::<u16>().ok().filter(|p| *p > 0);
    if !target.is_empty() && target.len() <= 5 && target.bytes().all(|b| b.is_ascii_digit()) {
        let host = number(target).ok_or_else(|| format!("{target} is not a port"))?;
        let (what, ports, image) = match publishing(host) {
            Some((c, inner)) => (format!("Port {host} of this server ({}, its port {inner})", c.name), vec![host, inner], c.image.clone()),
            None => (format!("Port {host} of this server (localhost:{host})"), vec![host], String::new()),
        };
        return Ok(Found { source: host.to_string(), port: None, what, ports, image });
    }
    if let Some((host, number_text)) = target.rsplit_once(':') {
        let inner = number(number_text).ok_or_else(|| format!("{} has no port number", clean(target)))?;
        if host.is_empty() || target.contains(char::is_whitespace) {
            return Err(format!("{} is not host:port", clean(target)));
        }
        let local = matches!(host.trim_matches(['[', ']']), "localhost" | "127.0.0.1" | "::1" | "0.0.0.0");
        let found = local.then(|| publishing(inner)).flatten();
        let mut ports = vec![inner];
        ports.extend(found.map(|(_, p)| p));
        return Ok(Found { source: target.to_owned(), port: None, what: clean(target), ports, image: found.map(|(c, _)| c.image.clone()).unwrap_or_default() });
    }
    let c = containers.iter().find(|c| c.raw == target).ok_or_else(|| format!("No running container with a published port is called {}", clean(target)))?;
    let (inner, host) = if port.is_empty() {
        c.ports[0]
    } else {
        let wanted = number(port).ok_or_else(|| format!("{} is not a port", clean(port)))?;
        *c.ports.iter().find(|p| p.1 == wanted).ok_or_else(|| format!("{} does not publish host port {wanted}", c.name))?
    };
    Ok(Found { source: c.raw.clone(), port: Some(host), what: format!("Container {}, host port {host} (its port {inner})", c.name), ports: vec![host, inner], image: c.image.clone() })
}

fn ports_text(c: &Container, theme: &Theme) -> String {
    let arrow = theme.glyph("→", "->");
    c.ports.iter().map(|(inner, host)| format!("{host}{arrow}{inner}")).collect::<Vec<_>>().join(", ")
}

/// How long ago `started` (seconds since 1970) was.
fn since(started: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    match now.saturating_sub(started) {
        s @ 0..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m", s / 60),
        s @ 3600..86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

/// What the row under the cursor is.
enum Picked<'a> {
    Link(u64, &'a Link),
    Tunnel(&'a Value),
    Container(&'a Container),
}

impl Share {
    fn signed_in(&self) -> bool {
        self.account.as_ref().is_some_and(|a| a["signedIn"] == true)
    }

    /// Tunnels that are not this UI's own links.
    fn others(&self) -> impl Iterator<Item = &Value> {
        self.tunnels.iter().filter(|t| t["mine"] != true)
    }

    fn picked(&self) -> Option<Picked<'_>> {
        let id = self.table.current_id()?;
        let (kind, key) = id.split_at(2);
        match kind {
            "l:" => key.parse().ok().and_then(|n| self.links.get(&n).map(|l| Picked::Link(n, l))),
            "t:" => self.tunnels.iter().find(|t| t["name"] == key).map(Picked::Tunnel),
            _ => self.containers.iter().find(|c| c.id == key).map(Picked::Container),
        }
    }

    fn url(&self) -> Option<String> {
        match self.picked()? {
            Picked::Link(_, l) => Some(l.url.clone()),
            Picked::Tunnel(t) => Some(text_of(&t["url"])),
            Picked::Container(_) => None,
        }
        .filter(|u| !u.is_empty())
    }

    fn redraw(&mut self, theme: &Theme) {
        let mut rows = Vec::new();
        let bare = |url: &str| url.trim_start_matches("https://").to_owned();
        let lock = |on: bool| if on { Cell::new("yes").tone(Tone::Ok) } else { Cell::new("no").tone(Tone::Warn) };
        for (id, l) in &self.links {
            let (mark, tone) = match l.state.as_str() {
                "live" => (theme.glyph("●", "*"), Tone::Ok),
                "ended" => (theme.glyph("✗", "x"), Tone::Err),
                _ => (theme.glyph("◌", "~"), Tone::Warn),
            };
            let address = if l.failed { l.reason.clone() } else if l.url.is_empty() { l.target.clone() } else { bare(&l.url) };
            rows.push(Row {
                id: format!("l:{id}"),
                group: "Shared from this UI".to_owned(),
                search: format!("{} {} {}", l.target, l.url, l.source),
                cells: vec![
                    Cell::new(mark).tone(tone),
                    Cell::new(l.source.clone()),
                    Cell::new(address).tone(if l.failed { Tone::Err } else { Tone::Light }),
                    Cell::new(if l.failed { "failed".to_owned() } else { l.state.clone() }).tone(tone),
                    lock(l.protected),
                    Cell::new(bytes(l.bytes_out as f64)).number(l.bytes_out as f64),
                ],
            });
        }
        for (here, group) in [(true, "piri share on this server"), (false, "Other computers on the account")] {
            for t in self.others().filter(|t| (t["where"] == "here") == here) {
                let url = text_of(&t["url"]);
                let served = self.traffic.get(t["url"].as_str().unwrap_or("")).map(|x| bytes(x.2 as f64)).unwrap_or_default();
                let where_from = if here { text_of(&t["program"]) } else { text_of(&t["host"]) };
                rows.push(Row {
                    id: format!("t:{}", t["name"].as_str().unwrap_or("")),
                    group: group.to_owned(),
                    search: format!("{url} {where_from} {}", text_of(&t["target"])),
                    cells: vec![
                        Cell::new(theme.glyph("●", "*")).tone(if here { Tone::Ok } else { Tone::Ext }),
                        Cell::new(text_of(&t["label"])),
                        Cell::new(bare(&url)).tone(Tone::Light),
                        Cell::new(where_from).tone(Tone::Muted),
                        Cell::new(""),
                        Cell::new(served),
                    ],
                });
            }
        }
        for c in &self.containers {
            rows.push(Row {
                id: format!("c:{}", c.id),
                group: "Containers you can share".to_owned(),
                search: c.image.clone(),
                cells: vec![
                    Cell::new(theme.glyph("○", "-")).tone(Tone::Faint),
                    Cell::new(c.name.clone()),
                    Cell::new(ports_text(c, theme)).tone(Tone::Muted),
                    Cell::new("not shared").tone(Tone::Faint),
                    Cell::new(""),
                    Cell::new(""),
                ],
            });
        }
        self.table.set_rows(rows);
    }

    fn select(&mut self, row: &str) {
        let Some(at) = self.table.visible_ids().iter().position(|id| *id == row) else { return };
        self.table.key(KeyEvent::from(KeyCode::Home));
        for _ in 0..at {
            self.table.key(KeyEvent::from(KeyCode::Down));
        }
        self.view.top();
        self.reveal = false;
    }

    fn ask_account(&self, ctx: &mut Ctx) {
        if self.signed_in() {
            ctx.send("shareusage", Value::Null);
            ctx.send("sharetunnels", Value::Null);
        }
    }

    fn sign_in(&mut self, ctx: &mut Ctx) {
        if self.signed_in() {
            ctx.toast(ToastKind::Info, "Signed in already (o signs out)");
        } else if !self.signing_in {
            self.signing_in = true;
            self.login = None;
            self.error.clear();
            ctx.send("sharelogin", Value::Null);
        }
    }

    fn sign_out(&mut self, ctx: &mut Ctx) {
        if !self.signed_in() {
            return ctx.toast(ToastKind::Info, "Not signed in");
        }
        let mut body = vec!["Sign out of Piri Share on this server?".to_owned()];
        let live: Vec<&Link> = self.links.values().filter(|l| !l.failed).collect();
        if !live.is_empty() {
            body.push(format!("It closes {} link(s) opened here:", live.len()));
            body.extend(live.iter().map(|l| format!("  {} {}", l.source, l.url)));
        }
        ctx.confirm("signout", "Sign out", body);
    }

    fn ask_share(&mut self, target: &str, port: &str, ctx: &mut Ctx) {
        if !self.signed_in() {
            return ctx.toast(ToastKind::Info, "Sign in first (i)");
        }
        ctx.prompt(
            "share",
            "Share to the internet",
            vec![
                Field::new("Container, port or host:port", target),
                Field::new("Name in the address (optional)", ""),
                Field::secret("Password or user:password (empty: none)"),
                Field::new("Host port of the container (empty: its first)", port),
            ],
        );
    }

    fn password(&mut self, ctx: &mut Ctx) {
        match self.picked() {
            Some(Picked::Link(id, l)) if !l.failed => {
                let title = format!("Password of {}", l.source);
                self.unlock = Some(id);
                ctx.prompt("lock", title, vec![Field::secret("New password or user:password (empty removes it)")]);
            }
            _ => ctx.toast(ToastKind::Info, "A password is set on a link opened here"),
        }
    }

    fn stop(&mut self, ctx: &mut Ctx) {
        match self.picked() {
            // A link that failed only has to be cleared away.
            Some(Picked::Link(id, l)) if l.failed => {
                self.links.remove(&id);
                self.redraw(&ctx.theme);
            }
            Some(Picked::Link(id, l)) => {
                let body = vec![format!("Close {}?", if l.url.is_empty() { &l.source } else { &l.url }), "Visitors lose it at once.".to_owned()];
                self.stop_links = vec![id];
                self.stop_tunnels.clear();
                ctx.confirm("stop", "Stop share", body);
            }
            Some(Picked::Tunnel(t)) => {
                let name = t["name"].as_str().unwrap_or("").to_owned();
                let whose = if t["where"] == "here" { "a `piri share` on this server".to_owned() } else { format!("run by {}", text_of(&t["host"])) };
                let body = vec![format!("Close {}?", text_of(&t["url"])), format!("It is {whose}; visitors lose it at once.")];
                self.stop_links.clear();
                self.stop_tunnels = vec![name];
                ctx.confirm("stop", "Stop share", body);
            }
            _ => ctx.toast(ToastKind::Info, "That is not shared"),
        }
    }

    fn stop_all(&mut self, ctx: &mut Ctx) {
        self.stop_links = self.links.iter().filter(|(_, l)| !l.failed).map(|(id, _)| *id).collect();
        let here: Vec<&Value> = self.others().filter(|t| t["where"] == "here").collect();
        let mut body = vec!["Close every link from this server? Visitors lose them at once.".to_owned()];
        body.extend(self.stop_links.iter().filter_map(|id| self.links.get(id)).map(|l| format!("  {} {}", l.source, l.url)));
        body.extend(here.iter().map(|t| format!("  {} (piri share)", text_of(&t["url"]))));
        if self.others().any(|t| t["where"] != "here") {
            body.push("Links of other computers stay.".to_owned());
        }
        self.stop_tunnels = here.iter().filter_map(|t| t["name"].as_str()).map(str::to_owned).collect();
        if self.stop_links.is_empty() && self.stop_tunnels.is_empty() {
            return ctx.toast(ToastKind::Info, "Nothing is shared from this server");
        }
        ctx.confirm("stop", "Stop all", body);
    }

    fn copy_code(&mut self, ctx: &mut Ctx) {
        let code = match self.picked() {
            Some(Picked::Link(id, _)) => self.codes.get(&id).cloned(),
            _ => None,
        };
        match code {
            Some(code) => ctx.copy(code),
            None => ctx.toast(ToastKind::Info, "Only a password set here can be copied"),
        }
    }

    fn link_event(&mut self, e: &Value, ctx: &mut Ctx) {
        let Some(id) = e["id"].as_u64() else { return };
        let link = self.links.entry(id).or_insert_with(|| Link { state: "connecting".to_owned(), ..Link::default() });
        for (field, key) in [(&mut link.source, "source"), (&mut link.target, "target"), (&mut link.url, "url")] {
            if let Some(v) = e[key].as_str() {
                *field = clean(v);
            }
        }
        if let Some(p) = e["protected"].as_bool() {
            link.protected = p;
            if let Some(code) = self.locking.remove(&id) {
                match code.filter(|_| p) {
                    Some(code) => {
                        self.codes.insert(id, code);
                        ctx.toast(ToastKind::Ok, "Password set");
                    }
                    None if !p => {
                        self.codes.remove(&id);
                        ctx.toast(ToastKind::Ok, "Password removed: anyone with the link gets in");
                    }
                    None => {}
                }
            }
        }
        if e["state"] == "connecting"
            && let Some(code) = e["source"].as_str().and_then(|s| self.starting.remove(s))
        {
            self.codes.insert(id, code);
        }
        for (field, key) in [(&mut link.requests, "requests"), (&mut link.bytes_in, "in"), (&mut link.bytes_out, "out")] {
            if let Some(n) = e[key].as_u64() {
                *field = n;
            }
        }
        if e["request"].is_object() {
            let r = &e["request"];
            link.requests += 1;
            link.bytes_in += r["in"].as_u64().unwrap_or(0);
            link.bytes_out += r["out"].as_u64().unwrap_or(0);
            link.recent.push_front(format!("{} {} {} {} ms", r["status"].as_u64().unwrap_or(0), text_of(&r["method"]), text_of(&r["path"]), r["ms"].as_u64().unwrap_or(0)));
            link.recent.truncate(RECENT);
        }
        if e["warning"] == true {
            link.warning = "Close to the account's monthly traffic limit.".to_owned();
        }
        if let Some(notice) = e["notice"].as_str() {
            link.warning = clean(notice);
        }
        if e["domains"].is_array() {
            link.domains = e["domains"].as_array().into_iter().flatten().map(text_of).collect();
        }
        if let Some(state) = e["state"].as_str() {
            link.state = clean(state);
            link.reason = text_of(&e["reason"]);
            if state == "live" {
                ctx.toast(ToastKind::Ok, format!("{} is public at {}", link.source, link.url));
            }
            if state == "ended" {
                if e["error"] == true {
                    link.failed = true;
                    let why = format!("Share failed: {}", link.reason);
                    ctx.toast(ToastKind::Error, why);
                } else {
                    self.links.remove(&id);
                    self.codes.remove(&id);
                }
                if let Some(source) = e["source"].as_str() {
                    self.starting.remove(source);
                }
                if self.visible {
                    self.ask_account(ctx);
                }
            }
        }
    }

    fn account_line(&self, theme: &Theme) -> Line<'static> {
        let Some(a) = &self.account else {
            return Line::styled("Reading the account…", theme.fg(Tone::Muted));
        };
        if let Some(error) = a["error"].as_str() {
            return Line::styled(format!("The account could not be read: {}", clean(error)), theme.fg(Tone::Err));
        }
        if a["signedIn"] != true {
            return Line::from(vec![Span::styled("Not signed in. ", theme.bold(Tone::Warn)), Span::styled("i signs in with a code, no browser needed here.", theme.fg(Tone::Muted))]);
        }
        let mut about = String::new();
        if let Some(u) = &self.usage {
            about += &format!("  {} this month", bytes(u["used"].as_u64().unwrap_or(0) as f64));
            if let Some(cap) = u["cap"].as_u64() {
                about += &format!(" of {}", bytes(cap as f64));
            }
            if let Some(n) = u["tunnels"].as_u64().or(self.limit) {
                about += &format!(", up to {n} links");
            }
        }
        let tone = if self.usage.as_ref().is_some_and(|u| u["warning"] == true) { Tone::Warn } else { Tone::Muted };
        Line::from(vec![Span::styled(format!("Signed in as {}", text_of(&a["login"])), theme.bold(Tone::Ok)), Span::styled(about, theme.fg(tone))])
    }

    fn login_lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        let muted = |s: &str| Line::styled(s.to_owned(), theme.fg(Tone::Muted));
        let Some(login) = &self.login else {
            return vec![muted("Asking for a sign-in code…"), Line::default(), muted("Esc cancels.")];
        };
        vec![
            muted("Open this address in a browser, on any device:"),
            Line::styled(format!("  {}", login.uri), theme.bold(Tone::Light)),
            Line::default(),
            muted("and enter this code:"),
            Line::styled(format!("  {}", login.code), theme.bold(Tone::Accent)),
            Line::default(),
            muted("Waiting for the approval."),
            muted("c copies the code, u the address, Esc cancels."),
        ]
    }

    fn detail_lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        let pair = |label: &str, value: String| Line::from(vec![Span::styled(format!("{label:<9}"), theme.fg(Tone::Muted)), Span::raw(value)]);
        let muted = |s: String| Line::styled(s, theme.fg(Tone::Muted));
        match self.picked() {
            Some(Picked::Link(id, l)) => {
                let mut lines = vec![pair("Address", if l.url.is_empty() { "getting a link…".to_owned() } else { l.url.clone() })];
                lines.extend(l.domains.iter().map(|d| pair("Also", d.clone())));
                lines.push(pair("To", l.target.clone()));
                let password = match self.codes.get(&id) {
                    Some(code) if self.reveal => format!("{}  (x hides, Y copies)", clean(code)),
                    Some(_) => format!("{}  (x shows, Y copies)", theme.glyph("••••••••", "********")),
                    None if l.protected => "set (p changes it)".to_owned(),
                    None => "NONE: anyone with the link gets in (p sets one)".to_owned(),
                };
                lines.push(pair("Password", password));
                lines.push(pair("Traffic", format!("{} requests, {} in, {} out", l.requests, bytes(l.bytes_in as f64), bytes(l.bytes_out as f64))));
                for note in [&l.reason, &l.warning] {
                    if !note.is_empty() {
                        lines.push(Line::styled(note.clone(), theme.fg(if l.failed { Tone::Err } else { Tone::Warn })));
                    }
                }
                if !l.failed {
                    lines.push(muted("Quitting this UI closes it.".to_owned()));
                }
                lines.extend(l.recent.iter().map(|r| muted(r.clone())));
                lines
            }
            Some(Picked::Tunnel(t)) => {
                let mut lines = vec![pair("Address", text_of(&t["url"])), pair("To", text_of(&t["target"]))];
                lines.push(pair("Run by", format!("{} on {}", text_of(&t["program"]), text_of(&t["host"]))));
                lines.push(pair("Live for", since(t["started"].as_u64().unwrap_or(0))));
                if let Some((requests, bytes_in, bytes_out)) = self.traffic.get(t["url"].as_str().unwrap_or("")) {
                    lines.push(pair("Traffic", format!("{requests} requests, {} in, {} out", bytes(*bytes_in as f64), bytes(*bytes_out as f64))));
                }
                if t["where"] == "here" {
                    lines.push(Line::styled("Quitting this UI stops it too.", theme.fg(Tone::Warn)));
                }
                lines
            }
            Some(Picked::Container(c)) => vec![
                pair("Image", c.image.clone()),
                pair("Ports", ports_text(c, theme)),
                muted("Not public. Enter shares it (asks first).".to_owned()),
            ],
            None => Vec::new(),
        }
    }
}

impl Screen for Share {
    fn id(&self) -> &'static str {
        "share"
    }
    fn title(&self) -> &'static str {
        "Share"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        self.seconds = 0;
        ctx.send("shares", Value::Null);
        self.ask_account(ctx);
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        // The links stay; only the looking stops. A sign-in goes on waiting.
        self.visible = false;
        self.reveal = false;
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        self.seconds += 1;
        if self.seconds.is_multiple_of(TRAFFIC) && self.others().any(|t| t["where"] == "here") {
            ctx.send("sharetraffic", Value::Null);
        }
        if self.seconds.is_multiple_of(TUNNELS) && self.signed_in() {
            ctx.send("sharetunnels", Value::Null);
        }
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        let theme = ctx.theme;
        match kind {
            "shareaccount" => {
                let was = self.signed_in();
                self.account = Some(event.clone());
                if self.signed_in() {
                    self.signing_in = false;
                    self.login = None;
                    if !was && self.visible {
                        self.ask_account(ctx);
                    }
                } else {
                    self.codes.clear();
                    self.usage = None;
                    self.tunnels.clear();
                }
            }
            "shareusage" if event["error"].is_null() => self.usage = Some(event.clone()),
            "shareusage" => self.error = text_of(&event["error"]),
            // A code or a failure after Cancel belongs to no sign-in.
            "sharelogin" if self.signing_in => match event["error"].as_str() {
                Some(error) => {
                    self.signing_in = false;
                    self.login = None;
                    self.error = format!("Sign-in failed: {}", clean(error));
                }
                None => self.login = Some(Login { code: text_of(&event["code"]), uri: text_of(&event["uri"]) }),
            },
            "shares" => {
                for s in event["shares"].as_array().into_iter().flatten() {
                    let Some(id) = s["id"].as_u64() else { continue };
                    let link = self.links.entry(id).or_default();
                    (link.source, link.target, link.url, link.state) = (text_of(&s["source"]), text_of(&s["target"]), text_of(&s["url"]), text_of(&s["state"]));
                    link.protected = s["protected"] == true;
                    (link.requests, link.bytes_in, link.bytes_out) = (s["requests"].as_u64().unwrap_or(0), s["in"].as_u64().unwrap_or(0), s["out"].as_u64().unwrap_or(0));
                }
                self.served = event["served"].clone();
            }
            "share" => {
                self.link_event(event, ctx);
                // The cursor follows a link that was just asked for.
                if event["state"] == "connecting"
                    && event["source"].is_string()
                    && let Some(id) = event["id"].as_u64()
                {
                    self.redraw(&theme);
                    self.select(&format!("l:{id}"));
                }
            }
            "sharetunnels" => {
                if event["unsupported"] == true {
                    self.tunnels.clear();
                } else if let Some(error) = event["error"].as_str() {
                    self.tunnels_error = format!("The account's links could not be listed: {}", clean(error));
                } else {
                    self.tunnels_error.clear();
                    self.tunnels = event["items"].as_array().cloned().unwrap_or_default();
                    self.limit = event["limit"].as_u64();
                }
            }
            "sharetraffic" => {
                for t in event["items"].as_array().into_iter().flatten() {
                    let n = |k: &str| t[k].as_u64().unwrap_or(0);
                    self.traffic.insert(t["url"].as_str().unwrap_or("").to_owned(), (n("requests"), n("in"), n("out")));
                }
            }
            "lists" => (self.containers, self.stopped) = (containers_of(event), false),
            "state" => {
                self.stopped = event["state"] == "stopped";
                if self.stopped {
                    self.containers.clear();
                }
            }
            _ => return,
        }
        self.redraw(&theme);
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        if self.signing_in {
            match key.code {
                KeyCode::Esc => {
                    self.signing_in = false;
                    self.login = None;
                    ctx.send("sharecancel", Value::Null);
                    return true;
                }
                KeyCode::Char('c') => {
                    if let Some(l) = &self.login {
                        ctx.copy(l.code.clone());
                    }
                    return true;
                }
                KeyCode::Char('u') => {
                    if let Some(l) = &self.login {
                        ctx.copy(l.uri.clone());
                    }
                    return true;
                }
                // The list is behind the code: its keys wait.
                _ => return false,
            }
        }
        match key.code {
            KeyCode::Char('i') => self.sign_in(ctx),
            KeyCode::Char('o') => self.sign_out(ctx),
            KeyCode::Char('n') => {
                let (target, port) = match self.picked() {
                    Some(Picked::Container(c)) => (c.raw.clone(), c.ports[0].1.to_string()),
                    _ => (String::new(), String::new()),
                };
                self.ask_share(&target, &port, ctx);
            }
            KeyCode::Enter => match self.picked() {
                Some(Picked::Container(c)) => {
                    let (target, port) = (c.raw.clone(), c.ports[0].1.to_string());
                    self.ask_share(&target, &port, ctx);
                }
                Some(_) => self.view.top(),
                None => {}
            },
            KeyCode::Char('u' | 'y') => match self.url() {
                Some(url) => ctx.copy(url),
                None => ctx.toast(ToastKind::Info, "There is no address to copy"),
            },
            KeyCode::Char('Y') => self.copy_code(ctx),
            KeyCode::Char('x') => self.reveal = !self.reveal,
            KeyCode::Char('p') => self.password(ctx),
            KeyCode::Char('d') | KeyCode::Delete => self.stop(ctx),
            KeyCode::Char('D') => self.stop_all(ctx),
            KeyCode::Char('N') => {
                let exe = std::env::current_exe().map_or_else(|_| "piri".to_owned(), |p| p.to_string_lossy().into_owned());
                ctx.run(vec![exe, "share".to_owned(), "names".to_owned()]);
            }
            KeyCode::Char('r') => {
                self.error.clear();
                ctx.send("shares", Value::Null);
                self.ask_account(ctx);
            }
            KeyCode::PageDown | KeyCode::PageUp => return self.view.key(key),
            _ => {
                self.view.top();
                self.reveal = false;
                return self.table.key(key);
            }
        }
        true
    }

    fn on_mouse(&mut self, m: MouseEvent, _ctx: &mut Ctx) {
        if self.table.mouse(m) {
            self.view.top();
            self.reveal = false;
        }
    }

    fn on_filter(&mut self, filter: &str) {
        self.table.set_filter(filter);
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        match tag {
            "share" => {
                let Some(p) = self.pending.take() else { return };
                let mut value = json!({"name": p.name});
                if !p.auth.is_empty() {
                    value["auth"] = json!(p.auth);
                    self.starting.insert(p.source.clone(), p.auth);
                }
                if let Some(port) = p.port {
                    value["port"] = json!(port);
                }
                ctx.send("share", json!({"name": p.source, "value": value}));
            }
            "stop" => {
                for id in std::mem::take(&mut self.stop_links) {
                    ctx.send("unshare", json!({"id": id.to_string()}));
                }
                for name in std::mem::take(&mut self.stop_tunnels) {
                    ctx.send("sharestop", json!({"name": name}));
                }
            }
            "signout" => ctx.send("sharelogout", Value::Null),
            "unlock" => {
                if let Some(id) = self.unlock.take() {
                    self.locking.insert(id, None);
                    ctx.send("sharelock", json!({"id": id.to_string(), "value": null}));
                }
            }
            _ => {}
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        let value = |i: usize| values.get(i).cloned().unwrap_or_default();
        match tag {
            "share" => {
                let (target, name, auth, port) = (value(0), value(1).trim().to_ascii_lowercase(), value(2), value(3));
                if !auth.is_empty() && !valid_passcode(&auth) {
                    return ctx.toast(ToastKind::Error, "A password after \"user:\" cannot be empty");
                }
                if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                    return ctx.toast(ToastKind::Error, "A name has letters, digits and -");
                }
                // A host port is for a container; the form may still hold the one
                // of the container that was under the cursor.
                let port = if self.containers.iter().any(|c| c.raw == target.trim()) { port } else { String::new() };
                match resolve(&self.containers, &target, &port) {
                    Ok(found) => {
                        let mut body = public_warning(&found.what, &found.ports, &found.image, !auth.is_empty());
                        body.push("It stays public until you stop it or quit this UI. To keep a link open without it, use `piri share`.".to_owned());
                        self.pending = Some(Pending { source: found.source, name, auth, port: found.port });
                        ctx.confirm("share", "Make it public?", body);
                    }
                    Err(why) => ctx.toast(ToastKind::Error, why),
                }
            }
            "lock" => {
                let Some(id) = self.unlock else { return };
                let code = value(0);
                let Some(link) = self.links.get(&id) else { return };
                if code.is_empty() {
                    if link.protected {
                        let mut body = vec![format!("Remove the password of {}?", link.url), "Anyone with the link gets in.".to_owned()];
                        body.extend(public_warning(&link.target, &[], "", false).into_iter().skip(1));
                        ctx.confirm("unlock", "Remove password", body);
                    }
                } else if valid_passcode(&code) {
                    self.unlock = None;
                    self.locking.insert(id, Some(code.clone()));
                    ctx.send("sharelock", json!({"id": id.to_string(), "value": code}));
                } else {
                    ctx.toast(ToastKind::Error, "A password after \"user:\" cannot be empty");
                }
            }
            _ => {}
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let live = self.links.values().filter(|l| !l.failed).count();
        let title = if live == 0 { "Share".to_owned() } else { format!("Share {live} public from here") };
        let inside = panel(area, buf, theme, &title, focused);
        if inside.width < 8 || inside.height < 4 {
            return;
        }
        let pad = Rect::new(inside.x + 1, inside.y, inside.width - 2, inside.height);
        crate::tui::widgets::put_line(buf, pad.x, pad.y, pad.width, &self.account_line(theme));
        let mut body = Rect::new(pad.x, pad.y + 1, pad.width, pad.height - 1);
        if self.signing_in {
            let lines = self.login_lines(theme);
            let at = Rect::new(body.x, body.y + 1, body.width, body.height.saturating_sub(1));
            return TextView::wrapped().render(at, buf, &lines);
        }
        for error in [&self.error, &self.tunnels_error] {
            if !error.is_empty() && body.height > 6 {
                let lines = vec![Line::styled(error.clone(), theme.fg(Tone::Err))];
                TextView::wrapped().render(Rect::new(body.x, body.y, body.width, 2), buf, &lines);
                body = Rect::new(body.x, body.y + 2, body.width, body.height - 2);
            }
        }
        let detail = self.detail_lines(theme);
        let rows = if body.height >= 12 && !detail.is_empty() { (body.height * 2 / 5).clamp(6, 12) } else { 0 };
        let list = Rect::new(body.x, body.y, body.width, body.height - rows);
        let empty = if self.stopped {
            "The engine is not running. n shares a port of this server."
        } else {
            "Nothing shared and no running container publishes a port. n shares a port."
        };
        self.table.render(list, buf, theme, focused, empty);
        if rows > 0 {
            let rule = theme.glyph("─", "-").repeat(body.width as usize);
            put(buf, body.x, list.bottom(), body.width, &rule, theme.fg(Tone::Faint), theme);
            self.view.render(Rect::new(body.x, list.bottom() + 1, body.width, rows - 1), buf, &detail);
        }
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        if self.signing_in {
            return vec![Action::new("c", C('c'), "copy the code").hint(), Action::new("u", C('u'), "copy the address").hint(), Action::new("Esc", KeyCode::Esc, "cancel").hint()];
        }
        let account = if self.signed_in() { Action::new("o", C('o'), "sign out") } else { Action::new("i", C('i'), "sign in").hint() };
        vec![
            account,
            Action::new("n", C('n'), "share").hint(),
            Action::new("u", C('u'), "copy address").hint(),
            Action::new("p", C('p'), "password").hint(),
            Action::new("d", C('d'), "stop").hint(),
            Action::new("D", C('D'), "stop all").hint(),
            Action::new("x", C('x'), "show or hide the password"),
            Action::new("Y", C('Y'), "copy the password"),
            Action::new("N", C('N'), "reserved names (piri share names)"),
            Action::new("r", C('r'), "read again"),
            Action::new("PgDn PgUp", KeyCode::PageDown, "scroll the details"),
        ]
    }

    fn on_quit(&self) -> Option<String> {
        self.count().map(|n| if n == 1 { "The public link opened here closes.".to_owned() } else { format!("The {n} public links opened here close.") })
    }

    fn count(&self) -> Option<usize> {
        let live = self.links.values().filter(|l| !l.failed).count();
        (live > 0).then_some(live)
    }
}

#[cfg(test)]
#[path = "share_tests.rs"]
mod tests;
