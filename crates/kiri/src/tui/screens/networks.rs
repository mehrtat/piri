//! Networks: the list with driver, subnet and containers, one network's
//! containers and inspect, create, connect and disconnect, remove (`rmnet`,
//! never the engine's own three) and prune.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde_json::{Value, json};

use super::images::{Holder, TALL, WIDE, encode, holders, short_id, text_of};
use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::tui::text::{clean, clean_lines};
use crate::tui::widgets::{Cell, Column, Row, Table, TextView, panel, put, put_line, tabs};

const TABS: [&str; 2] = ["Containers", "Inspect"];
const INSPECT: usize = 1;

#[derive(Debug, Default, Clone)]
struct Network {
    id: String,
    /// As the engine gave it, for what is sent back.
    name: String,
    driver: String,
    /// (subnet, gateway), IPv4 and IPv6.
    subnets: Vec<(String, String)>,
    internal: bool,
    labels: Vec<String>,
}

impl Network {
    /// The engine's own: never removed.
    fn builtin(&self) -> bool {
        matches!(self.name.as_str(), "bridge" | "host" | "none")
    }
}

fn network(n: &Value) -> Network {
    Network {
        id: n["Id"].as_str().unwrap_or("").to_owned(),
        name: n["Name"].as_str().unwrap_or("").to_owned(),
        driver: text_of(&n["Driver"]),
        subnets: n["IPAM"]["Config"].as_array().into_iter().flatten().map(|c| (text_of(&c["Subnet"]), text_of(&c["Gateway"]))).collect(),
        internal: n["Internal"] == true,
        labels: n["Labels"].as_object().into_iter().flatten().map(|(k, v)| format!("{}={}", clean(k), text_of(v))).collect(),
    }
}

#[derive(Debug)]
struct Detail {
    id: String,
    tab: usize,
    inspect: Option<Result<Value, String>>,
    text: TextView,
    /// The cursor in the containers.
    at: usize,
}

/// What a dialog is about.
#[derive(Debug, Default)]
enum Pending {
    #[default]
    Nothing,
    /// (ID, name) of the networks to remove.
    Remove(Vec<(String, String)>),
    Connect(String),
    /// The network and the container.
    Disconnect(String, String),
}

#[derive(Debug)]
pub struct Networks {
    table: Table,
    networks: Vec<Network>,
    holders: Vec<Holder>,
    loaded: bool,
    /// The engine says it is stopped: what is listed may be old.
    stopped: bool,
    visible: bool,
    wide: bool,
    inside: bool,
    detail: Option<Detail>,
    pending: Pending,
    tab_spots: Vec<(Rect, usize)>,
    list_area: Rect,
}

impl Default for Networks {
    fn default() -> Networks {
        Networks {
            table: Table::new(vec![
                Column::new("NAME", 14).grow(3),
                Column::new("DRIVER", 6).optional(4),
                Column::new("SUBNET", 18),
                Column::new("GATEWAY", 13).optional(3),
                Column::new("", 8).optional(2),
                Column::new("CONTAINERS", 10).grow(2).optional(1),
            ]),
            networks: Vec::new(),
            holders: Vec::new(),
            loaded: false,
            stopped: false,
            visible: false,
            wide: false,
            inside: false,
            detail: None,
            pending: Pending::Nothing,
            tab_spots: Vec::new(),
            list_area: Rect::default(),
        }
    }
}

impl Networks {
    fn get(&self, id: &str) -> Option<&Network> {
        self.networks.iter().find(|n| n.id == id)
    }

    /// The containers on it, with their address there.
    fn members(&self, name: &str) -> Vec<(&Holder, String)> {
        let mut all: Vec<(&Holder, String)> = self.holders.iter().filter_map(|h| h.networks.iter().find(|n| n.0 == name).map(|n| (h, n.1.clone()))).collect();
        all.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        all
    }

    fn redraw_rows(&mut self) {
        let rows: Vec<Row> = self
            .networks
            .iter()
            .map(|n| {
                let members = self.members(&n.name).iter().map(|m| m.0.name.clone()).collect::<Vec<_>>().join(", ");
                let (subnet, gateway) = n.subnets.first().cloned().unwrap_or_default();
                let flag = if n.builtin() { "built in" } else if n.internal { "internal" } else { "" };
                Row {
                    id: n.id.clone(),
                    group: String::new(),
                    search: format!("{} {members} {flag}", n.id),
                    cells: vec![
                        Cell::new(clean(&n.name)),
                        Cell::new(n.driver.clone()).tone(Tone::Muted),
                        Cell::new(subnet),
                        Cell::new(gateway).tone(Tone::Muted),
                        Cell::new(flag).tone(Tone::Faint),
                        Cell::new(members).tone(Tone::Light),
                    ],
                }
            })
            .collect();
        self.table.set_rows(rows);
    }

    fn follow(&mut self, ctx: &mut Ctx) {
        if self.detail.as_ref().is_some_and(|d| self.get(&d.id).is_none()) {
            self.detail = None;
            self.inside = false;
        }
        if !self.visible || !self.wide || self.inside {
            return;
        }
        let Some(id) = self.table.current_id().map(str::to_owned) else { return };
        let tab = self.detail.as_ref().map_or(0, |d| d.tab);
        if self.detail.as_ref().is_none_or(|d| d.id != id) {
            self.open(id, tab, ctx);
        }
    }

    fn open(&mut self, id: String, tab: usize, ctx: &mut Ctx) {
        if self.detail.as_ref().is_none_or(|d| d.id != id) {
            self.detail = Some(Detail { id, tab: 0, inspect: None, text: TextView::wrapped(), at: 0 });
        }
        self.select_tab(tab, ctx);
    }

    fn select_tab(&mut self, tab: usize, ctx: &mut Ctx) {
        let Some(d) = &mut self.detail else { return };
        if d.tab != tab {
            d.tab = tab;
            d.text.top();
            d.text.wrap = tab != INSPECT;
        }
        if tab == INSPECT && d.inspect.is_none() {
            ctx.api("GET", format!("/networks/{}", encode(&d.id)), None, format!("networks:inspect:{}", d.id));
        }
    }

    /// The network a single-network action is about.
    fn current(&self) -> Option<&Network> {
        match &self.detail {
            Some(d) if self.inside => self.get(&d.id),
            _ => self.table.current_id().and_then(|id| self.get(id)),
        }
    }

    fn targets(&self) -> Vec<String> {
        match &self.detail {
            Some(d) if self.inside => vec![d.id.clone()],
            _ => self.table.targets(),
        }
    }

    fn ask_remove(&mut self, ctx: &mut Ctx) {
        let chosen: Vec<&Network> = self.targets().iter().filter_map(|id| self.get(id)).collect();
        let gone: Vec<(String, String)> = chosen.iter().filter(|n| !n.builtin()).map(|n| (n.id.clone(), n.name.clone())).collect();
        if gone.is_empty() {
            let why = if chosen.is_empty() { "No network to remove" } else { "bridge, host and none belong to the engine and stay" };
            ctx.toast(ToastKind::Info, why);
            return;
        }
        let mut body = vec!["Remove these networks and their settings?".to_owned()];
        for (_, name) in &gone {
            let members = self.members(name);
            let note = if members.is_empty() { String::new() } else { format!("  ({} connected: the engine refuses while they are)", members.len()) };
            body.push(format!("  {}{note}", clean(name)));
        }
        self.pending = Pending::Remove(gone);
        ctx.confirm("remove", "Remove networks", body);
    }

    fn ask_prune(&mut self, ctx: &mut Ctx) {
        let unused: Vec<String> = self.networks.iter().filter(|n| !n.builtin() && self.members(&n.name).is_empty()).map(|n| clean(&n.name)).collect();
        if unused.is_empty() {
            ctx.toast(ToastKind::Info, "No unused network");
            return;
        }
        let mut body = vec![format!("Remove the networks no container is on: {}.", unused.len())];
        body.extend(unused.into_iter().map(|n| format!("  {n}")));
        ctx.confirm("prune", "Prune networks", body);
    }

    fn ask_create(&mut self, ctx: &mut Ctx) {
        let fields = vec![
            Field::new("Name", ""),
            Field::new("Driver", "bridge"),
            Field::new("Subnet, such as 10.20.0.0/24 (empty: chosen)", ""),
            Field::new("Gateway (empty: the subnet's first)", ""),
            Field::new("Internal, no way out: yes or no", "no"),
        ];
        ctx.prompt("create", "New network", fields);
    }

    fn ask_connect(&mut self, ctx: &mut Ctx) {
        let Some(n) = self.current() else { return };
        let (id, name) = (n.id.clone(), n.name.clone());
        let on: Vec<&str> = self.members(&name).iter().map(|m| m.0.id.as_str()).collect();
        let others: Vec<&str> = self.holders.iter().filter(|h| !on.contains(&h.id.as_str())).map(|h| h.name.as_str()).collect();
        if others.is_empty() {
            ctx.toast(ToastKind::Info, "No other container to connect");
            return;
        }
        let label = format!("Container: {}", others.join(", "));
        self.pending = Pending::Connect(id);
        ctx.prompt("connect", format!("Connect to {}", clean(&name)), vec![Field::new(label, "")]);
    }

    fn ask_disconnect(&mut self, ctx: &mut Ctx) {
        let found = self.detail.as_ref().filter(|d| self.inside && d.tab != INSPECT).and_then(|d| {
            let n = self.get(&d.id)?;
            let members = self.members(&n.name);
            let (holder, _) = members.get(d.at)?;
            Some((n.id.clone(), clean(&n.name), holder.id.clone(), holder.name.clone(), holder.live))
        });
        let Some((network, network_name, container, name, live)) = found else {
            ctx.toast(ToastKind::Info, "Open the network (Enter) and pick a container");
            return;
        };
        let mut body = vec![format!("Disconnect {name} from {network_name}?")];
        if live {
            body.push("It is running: its connections over this network are cut.".to_owned());
        }
        self.pending = Pending::Disconnect(network, container);
        ctx.confirm("disconnect", "Disconnect", body);
    }

    fn action_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        match key.code {
            KeyCode::Char('c') => self.ask_create(ctx),
            KeyCode::Char('n') => self.ask_connect(ctx),
            KeyCode::Char('x') => self.ask_disconnect(ctx),
            KeyCode::Char('d') | KeyCode::Delete => self.ask_remove(ctx),
            KeyCode::Char('z') => self.ask_prune(ctx),
            KeyCode::Char('i') => {
                let Some(id) = self.current().map(|n| n.id.clone()) else { return true };
                self.inside = true;
                self.open(id, INSPECT, ctx);
            }
            _ => return false,
        }
        true
    }

    fn detail_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let Some(d) = &self.detail else {
            self.inside = false;
            return false;
        };
        let (tab, at) = (d.tab, d.at);
        let count = self.get(&d.id).map_or(0, |n| self.members(&n.name).len());
        let to = |at: usize| at.min(count.saturating_sub(1));
        match key.code {
            KeyCode::Tab | KeyCode::Right | KeyCode::BackTab | KeyCode::Left => self.select_tab((tab + 1) % TABS.len(), ctx),
            KeyCode::Char(c @ '1'..='2') => self.select_tab(c as usize - '1' as usize, ctx),
            KeyCode::Down | KeyCode::Char('j') if tab != INSPECT => self.detail.iter_mut().for_each(|d| d.at = to(at + 1)),
            KeyCode::Up | KeyCode::Char('k') if tab != INSPECT => self.detail.iter_mut().for_each(|d| d.at = to(at.saturating_sub(1))),
            KeyCode::Char('y') => {
                let text = match (&d.inspect, tab) {
                    (Some(Ok(info)), INSPECT) => clean_lines(&serde_json::to_string_pretty(info).unwrap_or_default()).join("\n"),
                    _ => d.id.clone(),
                };
                ctx.copy(text);
            }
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

    fn render_detail(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let Some(mut d) = self.detail.take() else {
            panel(area, buf, theme, "Network", focused);
            return;
        };
        let network = self.get(&d.id).cloned().unwrap_or_default();
        let inside = panel(area, buf, theme, &clean(&network.name), focused);
        if inside.width > 4 && inside.height > 2 {
            let pad = Rect::new(inside.x + 1, inside.y, inside.width - 2, inside.height);
            self.tab_spots = tabs(Rect::new(pad.x, pad.y, pad.width, 1), buf, theme, &TABS, d.tab, focused);
            let gap = if pad.height > 12 { 2 } else { 1 };
            let body = Rect::new(pad.x, pad.y + gap, pad.width, pad.height - gap);
            if d.tab == INSPECT {
                let lines: Vec<Line<'_>> = match &d.inspect {
                    None => vec![Line::styled("Loading…", theme.fg(Tone::Muted))],
                    Some(Err(why)) => vec![Line::styled(why.clone(), theme.fg(Tone::Err))],
                    Some(Ok(info)) => clean_lines(&serde_json::to_string_pretty(info).unwrap_or_default()).into_iter().map(Line::raw).collect(),
                };
                d.text.render(body, buf, &lines);
            } else {
                self.render_members(&network, &mut d, body, buf, theme, focused);
            }
        }
        self.detail = Some(d);
    }

    /// The network's settings, then its containers with a cursor.
    fn render_members(&self, n: &Network, d: &mut Detail, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let pair = |label: &str, value: String| Line::from(vec![Span::styled(format!("{label:<9}"), theme.fg(Tone::Muted)), Span::raw(value)]);
        let mut head = vec![pair("ID", short_id(&n.id)), pair("Driver", format!("{}{}", n.driver, if n.internal { ", internal (no way out)" } else { "" }))];
        head.extend(n.subnets.iter().map(|(s, g)| pair("Subnet", format!("{s}  gateway {g}"))));
        if !n.labels.is_empty() {
            head.push(pair("Labels", n.labels.join(", ")));
        }
        let members = self.members(&n.name);
        head.push(Line::styled(if members.is_empty() { "No containers. n connects one." } else { "Containers (n connects, x disconnects)" }, theme.fg(Tone::Faint)));
        // A short pane keeps room for two containers.
        let top = (head.len() as u16).min(area.height.saturating_sub(members.len().min(2) as u16));
        let skip = head.len() - top as usize;
        for (y, line) in head.iter().skip(skip).enumerate() {
            put_line(buf, area.x, area.y + y as u16, area.width, line);
        }
        d.at = d.at.min(members.len().saturating_sub(1));
        let room = area.height.saturating_sub(top) as usize;
        let first = d.at.saturating_sub(room.saturating_sub(1));
        for (row, (i, (h, ip))) in members.iter().enumerate().skip(first).take(room).enumerate() {
            let y = area.y + top + row as u16;
            let chosen = self.inside && i == d.at;
            let style = if chosen { theme.selected(focused) } else { Style::new() };
            buf.set_style(Rect::new(area.x, y, area.width, 1), style);
            put(buf, area.x + 2, y, area.width.saturating_sub(20), &h.name, style, theme);
            let from = area.x + area.width.saturating_sub(17);
            put(buf, from, y, 17, if ip.is_empty() { if h.live { "" } else { "stopped" } } else { ip }, style.patch(theme.fg(Tone::Faint)), theme);
        }
    }
}

impl Screen for Networks {
    fn id(&self) -> &'static str {
        "networks"
    }
    fn title(&self) -> &'static str {
        "Networks"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        self.follow(ctx);
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        self.visible = false;
        if !self.wide {
            self.inside = false;
            self.detail = None;
        }
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        self.follow(ctx);
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        match kind {
            "state" => self.stopped = event["state"] == "stopped",
            "lists" => {
                self.holders = holders(event);
                if let Some(all) = event["networks"].as_array() {
                    self.networks = all.iter().map(network).collect();
                    self.networks.sort_by(|a, b| (a.builtin(), &a.name).cmp(&(b.builtin(), &b.name)));
                    self.loaded = true;
                }
                // What was asked of the engine before may have changed.
                if let Some(d) = &mut self.detail
                    && d.inspect.take().is_some()
                    && d.tab == INSPECT
                {
                    ctx.api("GET", format!("/networks/{}", encode(&d.id)), None, format!("networks:inspect:{}", d.id));
                }
                self.redraw_rows();
                self.follow(ctx);
            }
            "networkremoved" => {
                let name = text_of(&event["name"]);
                if !name.is_empty() {
                    ctx.toast(ToastKind::Ok, format!("Removed network {name}"));
                }
            }
            "tui-api" => {
                let Some(tag) = event["tag"].as_str().and_then(|t| t.strip_prefix("networks:")) else { return };
                let ok = event["ok"] == true;
                let (kind, id) = tag.split_once(':').unwrap_or((tag, ""));
                match kind {
                    "inspect" => {
                        if let Some(d) = self.detail.as_mut().filter(|d| d.id == id) {
                            d.inspect = Some(if ok { Ok(event["body"].clone()) } else { Err(clean(event["error"].as_str().unwrap_or("the engine refused"))) });
                        }
                    }
                    "create" | "connect" | "disconnect" if ok => {
                        ctx.toast(ToastKind::Ok, match kind {
                            "create" => "Network created",
                            "connect" => "Connected",
                            _ => "Disconnected",
                        });
                        ctx.send("refresh", Value::Null);
                    }
                    "prune" if ok => {
                        let n = event["body"]["NetworksDeleted"].as_array().map_or(0, Vec::len);
                        ctx.toast(ToastKind::Ok, format!("Removed {n} network{}", if n == 1 { "" } else { "s" }));
                        ctx.send("refresh", Value::Null);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if self.inside {
            return self.detail_key(key, ctx);
        }
        let current = self.table.current_id().map(str::to_owned);
        match key.code {
            KeyCode::Enter | KeyCode::Char('l') => {
                if let Some(id) = current {
                    let tab = self.detail.as_ref().map_or(0, |d| d.tab);
                    self.inside = true;
                    self.open(id, tab, ctx);
                }
            }
            KeyCode::Char(c @ '1'..='2') if self.wide => self.select_tab(c as usize - '1' as usize, ctx),
            KeyCode::Char('y') => {
                if let Some(id) = current {
                    ctx.copy(id);
                }
            }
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

    fn on_mouse(&mut self, m: MouseEvent, ctx: &mut Ctx) {
        let inside = |r: Rect| m.column >= r.x && m.column < r.right() && m.row >= r.y && m.row < r.bottom();
        let click = m.kind == MouseEventKind::Down(MouseButton::Left);
        if let Some(&(_, tab)) = self.tab_spots.iter().find(|(r, _)| click && inside(*r)) {
            if self.detail.is_some() {
                self.inside = true;
                self.select_tab(tab, ctx);
            }
            return;
        }
        if inside(self.list_area) {
            let hit = self.table.mouse(m);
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
            ("remove", Pending::Remove(all)) => {
                for (id, name) in all {
                    ctx.send("rmnet", json!({"id": id, "name": name}));
                }
                self.table.clear_marks();
            }
            ("disconnect", Pending::Disconnect(network, container)) => {
                ctx.api("POST", format!("/networks/{}/disconnect", encode(&network)), Some(json!({"Container": container})), "networks:disconnect");
            }
            ("prune", _) => ctx.api("POST", "/networks/prune", None, "networks:prune"),
            _ => {}
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        let value = |i: usize| values.get(i).map_or("", |v| v.trim());
        match tag {
            "connect" => {
                let Pending::Connect(network) = std::mem::take(&mut self.pending) else { return };
                let typed = value(0);
                if typed.is_empty() {
                    return;
                }
                let container = self.holders.iter().find(|h| h.name == typed).map_or_else(|| typed.to_owned(), |h| h.id.clone());
                ctx.api("POST", format!("/networks/{}/connect", encode(&network)), Some(json!({"Container": container})), "networks:connect");
            }
            "create" => {
                let (name, driver, subnet, gateway) = (value(0), value(1), value(2), value(3));
                let internal = matches!(value(4).to_ascii_lowercase().as_str(), "yes" | "y" | "true");
                if name.is_empty() {
                    ctx.toast(ToastKind::Error, "A network needs a name");
                } else if !gateway.is_empty() && subnet.is_empty() {
                    ctx.toast(ToastKind::Error, "A gateway needs its subnet");
                } else {
                    let mut body = json!({"Name": name, "Driver": if driver.is_empty() { "bridge" } else { driver }, "Internal": internal});
                    if !subnet.is_empty() {
                        let mut config = json!({"Subnet": subnet});
                        if !gateway.is_empty() {
                            config["Gateway"] = gateway.into();
                        }
                        body["IPAM"] = json!({"Config": [config]});
                    }
                    ctx.api("POST", "/networks/create", Some(body), "networks:create");
                }
            }
            _ => {}
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        self.tab_spots.clear();
        self.list_area = Rect::default();
        let beside = area.width >= WIDE;
        self.wide = beside || (area.height >= TALL && area.width >= 60);
        if !self.wide && self.inside {
            self.render_detail(area, buf, theme, focused);
            return;
        }
        let list = if beside {
            Rect::new(area.x, area.y, area.width - (area.width * 2 / 5).max(54), area.height)
        } else if self.wide {
            Rect::new(area.x, area.y, area.width, area.height / 2)
        } else {
            area
        };
        self.list_area = list;
        let mut title = if self.loaded { format!("Networks {}", self.networks.len()) } else { "Networks".to_owned() };
        if self.stopped {
            title += ", engine stopped";
        }
        if self.table.marked() > 0 {
            title += &format!(", {} marked", self.table.marked());
        }
        let inside = panel(list, buf, theme, &title, focused && !(self.wide && self.inside));
        let empty = if self.stopped { "The engine is stopped." } else if self.loaded { "No networks. c creates one." } else { "Waiting for the engine…" };
        self.table.render(inside, buf, theme, focused && !self.inside, empty);
        if self.wide {
            let detail = if beside { Rect::new(list.right(), area.y, area.width - list.width, area.height) } else { Rect::new(area.x, list.bottom(), area.width, area.height - list.height) };
            self.render_detail(detail, buf, theme, focused && self.inside);
        }
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        let mut all = if self.inside {
            vec![
                Action::new("Esc", KeyCode::Esc, "back").hint(),
                Action::new("Tab", KeyCode::Tab, "next tab").hint(),
                Action::new("x", C('x'), "disconnect the container").hint(),
                Action::new("y", C('y'), "copy ID or inspect"),
            ]
        } else {
            vec![
                Action::new("Enter", KeyCode::Enter, "details").hint(),
                Action::new("space", C(' '), "mark"),
                Action::new("a", C('a'), "mark all"),
                Action::new("o O", C('o'), "sort, reverse"),
                Action::new("y", C('y'), "copy ID"),
            ]
        };
        all.extend([
            Action::new("c", C('c'), "create").hint(),
            Action::new("n", C('n'), "connect a container").hint(),
            Action::new("d", C('d'), "remove").hint(),
            Action::new("i", C('i'), "inspect"),
            Action::new("z", C('z'), "prune unused"),
        ]);
        all
    }

    fn count(&self) -> Option<usize> {
        self.loaded.then_some(self.networks.len())
    }
}

#[cfg(test)]
#[path = "networks_tests.rs"]
mod tests;
