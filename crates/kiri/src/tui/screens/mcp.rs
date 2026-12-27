//! MCP: the server for coding agents (HTTP on or off, port, read-only, which
//! tools, the token), the agents on this machine, and the command an agent on
//! another computer runs over ssh.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseEvent};
use ratatui::layout::Rect;
use ratatui::text::Line;
use serde_json::{Value, json};

use super::page::{self, Tabs, text_of};
use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::tui::text::clean;
use crate::tui::widgets::{Cell, Column, Row, Table, TextView};

const TABS: [&str; 3] = ["Server", "Tools", "Agents"];
const SERVER: usize = 0;
const TOOLS: usize = 1;
const AGENTS: usize = 2;

#[derive(Debug, Default)]
struct Server {
    enabled: bool,
    read_only: bool,
    network: bool,
    running: bool,
    port: u64,
    url: String,
    /// As given, for copying; shown masked.
    token: String,
    token_file: String,
    error: String,
}

#[derive(Debug)]
struct Tool {
    name: String,
    writes: bool,
    destructive: bool,
    enabled: bool,
}

#[derive(Debug)]
struct Agent {
    id: String,
    name: String,
    installed: bool,
    connected: bool,
}

#[derive(Debug)]
pub struct Mcp {
    server: Option<Server>,
    tools: Vec<Tool>,
    agents: Option<Vec<Agent>>,
    /// Why the last connect or disconnect failed.
    agent_error: String,
    tabs: Tabs,
    show_token: bool,
    view: TextView,
    tool_table: Table,
    agent_table: Table,
    /// What a confirm is about: a change to the settings, or an agent.
    change: Value,
    /// Who runs `ssh` to here.
    user: String,
    host: String,
}

impl Default for Mcp {
    fn default() -> Mcp {
        Mcp {
            server: None,
            tools: Vec::new(),
            agents: None,
            agent_error: String::new(),
            tabs: Tabs::default(),
            show_token: false,
            view: TextView::wrapped(),
            tool_table: Table::new(vec![Column::new("TOOL", 18).grow(1), Column::new("DOES", 8), Column::new("FOR AGENTS", 16)]),
            agent_table: Table::new(vec![Column::new("AGENT", 14).grow(1), Column::new("INSTALLED", 9), Column::new("CONNECTED", 9), Column::new("CONFIG FILE", 22).grow(2).optional(1)]),
            change: Value::Null,
            user: clean(&std::env::var("USER").unwrap_or_default()),
            host: clean(&crate::tui::hostname()),
        }
    }
}

/// The file connecting an agent changes (mcp_clients.rs holds the same list),
/// and the agent's own command when it is what writes it.
fn config_of(id: &str) -> (&'static str, Option<&'static str>) {
    match id {
        "claude-code" => ("~/.claude.json", Some("claude mcp add -s user piri -- piri mcp --settings")),
        "codex" => ("~/.codex/config.toml", Some("codex mcp add piri -- piri mcp --settings")),
        "claude-desktop" => ("~/.config/Claude/claude_desktop_config.json", None),
        "cursor" => ("~/.cursor/mcp.json", None),
        "vscode" => ("~/.config/Code/User/mcp.json", None),
        "windsurf" => ("~/.codeium/windsurf/mcp_config.json", None),
        "gemini" => ("~/.gemini/settings.json", None),
        _ => ("its own settings file", None),
    }
}

impl Mcp {
    fn destination(&self) -> String {
        if self.user.is_empty() { self.host.clone() } else { format!("{}@{}", self.user, self.host) }
    }

    fn ssh_command(&self) -> String {
        format!("ssh {} piri mcp --settings", self.destination())
    }

    fn redraw_tables(&mut self) {
        let read_only = self.server.as_ref().is_some_and(|s| s.read_only);
        let rows = self
            .tools
            .iter()
            .map(|t| {
                let (does, tone) = if t.destructive { ("destroys", Tone::Err) } else if t.writes { ("changes", Tone::Warn) } else { ("reads", Tone::Muted) };
                let (state, state_tone) = match (t.enabled, read_only && t.writes) {
                    (false, _) => ("off", Tone::Muted),
                    (true, true) => ("off: read-only", Tone::Muted),
                    (true, false) => ("on", Tone::Ok),
                };
                Row { id: t.name.clone(), cells: vec![Cell::clean(&t.name), Cell::new(does).tone(tone), Cell::new(state).tone(state_tone)], ..Row::default() }
            })
            .collect();
        self.tool_table.set_rows(rows);
        let yes = |b: bool| if b { Cell::new("yes").tone(Tone::Ok) } else { Cell::new("no").tone(Tone::Muted) };
        let rows = self
            .agents
            .iter()
            .flatten()
            .map(|a| Row { id: a.id.clone(), cells: vec![Cell::clean(&a.name), yes(a.installed), yes(a.connected), Cell::new(config_of(&a.id).0).tone(Tone::Muted)], ..Row::default() })
            .collect();
        self.agent_table.set_rows(rows);
    }

    fn set(&self, change: Value, ctx: &mut Ctx) {
        ctx.send("setmcp", json!({"value": change}));
    }

    /// Applies `change`, after a confirm when it lets other machines in.
    fn serve(&mut self, change: Value, ctx: &mut Ctx) {
        let Some(s) = &self.server else { return };
        let enabled = change["enabled"].as_bool().unwrap_or(s.enabled);
        let network = change["network"].as_bool().unwrap_or(s.network);
        if enabled && network {
            let body = vec![
                format!("Port {} will listen on every network interface.", s.port),
                "There is no TLS: the token and everything an agent sends cross the network in the clear.".to_owned(),
                "Over ssh needs no port at all.".to_owned(),
            ];
            self.change = change;
            ctx.confirm("expose", "Listen to other machines", body);
        } else {
            self.set(change, ctx);
        }
    }

    fn server_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let ssh = self.ssh_command();
        let Some(s) = &self.server else { return false };
        match key.code {
            KeyCode::Char('t') => self.serve(json!({"enabled": !s.enabled}), ctx),
            KeyCode::Char('s') if s.enabled && !s.running => self.serve(json!({}), ctx),
            KeyCode::Char('o') => {
                if s.read_only {
                    ctx.confirm(
                        "writable",
                        "Let agents change things",
                        vec!["Agents will be able to run, stop and remove containers, run commands in them, and pull and remove images.".to_owned()],
                    );
                } else {
                    self.set(json!({"read_only": true}), ctx);
                }
            }
            KeyCode::Char('n') => self.serve(json!({"network": !s.network}), ctx),
            KeyCode::Char('p') => ctx.prompt("port", "Port of the HTTP server", vec![Field::new("Port (1024-65535)", s.port.to_string())]),
            KeyCode::Char('x') => self.show_token = !self.show_token,
            KeyCode::Char('y') => {
                if s.token.is_empty() {
                    ctx.toast(ToastKind::Info, "There is no token yet");
                } else {
                    ctx.copy(s.token.clone());
                }
            }
            KeyCode::Char('R') => ctx.confirm("token", "New token", vec!["The token is replaced: agents using the old one stop working at once.".to_owned()]),
            KeyCode::Char('c') => ctx.copy(ssh),
            KeyCode::Char('a') => ctx.copy(format!("claude mcp add piri -- {ssh}")),
            _ => return false,
        }
        true
    }

    fn toggle_tool(&mut self, ctx: &mut Ctx) {
        let Some(tool) = self.tool_table.current_id().and_then(|id| self.tools.iter().find(|t| t.name == id)) else { return };
        self.set(json!({"tool": tool.name, "on": !tool.enabled}), ctx);
    }

    fn connect_agent(&mut self, ctx: &mut Ctx) {
        let Some(a) = self.agent_table.current_id().and_then(|id| self.agents.iter().flatten().find(|a| a.id == id)) else { return };
        if !a.installed && !a.connected {
            ctx.toast(ToastKind::Info, format!("{} was not found on this machine", clean(&a.name)));
            return;
        }
        let (file, command) = config_of(&a.id);
        let on = !a.connected;
        let mut body = vec![format!("{} Piri {} {}.", if on { "Add" } else { "Remove" }, if on { "to" } else { "from" }, clean(&a.name))];
        body.push(format!("This changes {file}"));
        match command {
            Some(add) if on => body.push(format!("by running: {add}")),
            Some(_) => body.push("by running the agent's own `mcp remove piri`.".to_owned()),
            None => body.push("The first change keeps a copy of the file beside it.".to_owned()),
        }
        self.change = json!({"id": a.id, "on": on});
        ctx.confirm("agent", if on { "Connect" } else { "Disconnect" }, body);
    }

    fn server_lines(&self, theme: &Theme, width: u16) -> Vec<Line<'static>> {
        let Some(s) = &self.server else { return vec![page::note(theme, "Loading…")] };
        let mut lines = Vec::new();
        if !s.error.is_empty() {
            lines.extend(page::error(theme, &s.error));
            lines.push(Line::default());
        }
        let on = match (s.enabled, s.running) {
            (false, _) => "off".to_owned(),
            (true, true) => "on, served by this terminal until you quit".to_owned(),
            (true, false) => "on in the settings, not served yet: s serves it here".to_owned(),
        };
        lines.push(page::pair(theme, "HTTP server", on));
        lines.push(page::pair(theme, "Read only", if s.read_only { "on: agents can look, not change" } else { "off: agents can change things" }));
        lines.push(page::pair(theme, "Listens on", if s.network { "every interface, without TLS" } else { "this machine only" }));
        lines.push(page::pair(theme, "Address", s.url.clone()));
        let token = if s.token.is_empty() {
            "none yet".to_owned()
        } else if self.show_token {
            clean(&s.token)
        } else {
            theme.glyph("••••••••••••", "************").to_owned()
        };
        lines.push(page::pair(theme, "Token", token));
        lines.push(page::pair(theme, "Token file", s.token_file.clone()));
        lines.push(Line::default());
        lines.push(page::heading(theme, "From your computer, over ssh (no port, no token)"));
        lines.push(Line::raw(self.ssh_command()));
        lines.push(Line::raw(format!("claude mcp add piri -- {}", self.ssh_command())));
        lines.push(Line::default());
        lines.extend(page::keys(theme, width, &[("t", "HTTP on/off"), ("o", "read-only"), ("p", "port"), ("n", "network"), ("x", "show token"), ("y", "copy token"), ("R", "new token"), ("c", "copy ssh"), ("a", "copy claude")]));
        lines
    }
}

impl Screen for Mcp {
    fn id(&self) -> &'static str {
        "mcp"
    }
    fn title(&self) -> &'static str {
        "MCP"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.view.top();
        ctx.send("mcp", Value::Null);
        ctx.send("mcpclients", Value::Null);
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        self.show_token = false;
    }

    fn on_quit(&self) -> Option<String> {
        self.server.as_ref().is_some_and(|s| s.running).then(|| "The MCP server on HTTP stops: agents connected to it lose Piri.".to_owned())
    }

    fn on_event(&mut self, kind: &str, event: &Value, _ctx: &mut Ctx) {
        match kind {
            "mcp" => {
                let is = |k: &str| event[k] == true;
                self.server = Some(Server {
                    enabled: is("enabled"),
                    read_only: is("read_only"),
                    network: is("network"),
                    running: is("running"),
                    port: event["port"].as_u64().unwrap_or(0),
                    url: text_of(&event["url"]),
                    token: event["token"].as_str().unwrap_or("").to_owned(),
                    token_file: text_of(&event["token_file"]),
                    error: event["error"].as_str().unwrap_or("").to_owned(),
                });
                self.tools = event["tools"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|t| Tool {
                        name: t["name"].as_str().unwrap_or("").to_owned(),
                        writes: t["writes"] == true,
                        destructive: t["destructive"] == true,
                        enabled: t["enabled"] == true,
                    })
                    .collect();
                self.redraw_tables();
            }
            "mcpclients" => {
                self.agents = Some(
                    event["clients"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|c| Agent {
                            id: c["id"].as_str().unwrap_or("").to_owned(),
                            name: c["name"].as_str().unwrap_or("").to_owned(),
                            installed: c["installed"] == true,
                            connected: c["connected"] == true,
                        })
                        .collect(),
                );
                // Only the answer to a change says how it went.
                if event.get("id").is_some() {
                    self.agent_error = event["error"].as_str().unwrap_or("").to_owned();
                }
                self.redraw_tables();
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if self.tabs.key(key, TABS.len()) {
            self.view.top();
            return true;
        }
        let toggle = matches!(key.code, KeyCode::Enter | KeyCode::Char(' '));
        match self.tabs.at {
            SERVER => self.server_key(key, ctx) || self.view.key(key),
            TOOLS if toggle => {
                self.toggle_tool(ctx);
                true
            }
            TOOLS => page::table_move(&mut self.tool_table, key),
            _ if toggle => {
                self.connect_agent(ctx);
                true
            }
            _ => page::table_move(&mut self.agent_table, key),
        }
    }

    fn on_mouse(&mut self, m: MouseEvent, _ctx: &mut Ctx) {
        if self.tabs.click(m) {
            return;
        }
        match self.tabs.at {
            SERVER => self.view.mouse(m),
            TOOLS => {
                self.tool_table.mouse(m);
            }
            _ => {
                self.agent_table.mouse(m);
            }
        }
    }

    fn on_filter(&mut self, filter: &str) {
        self.tool_table.set_filter(filter);
        self.agent_table.set_filter(filter);
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        let change = std::mem::take(&mut self.change);
        match tag {
            "expose" => self.set(change, ctx),
            "writable" => self.set(json!({"read_only": false}), ctx),
            "token" => ctx.send("resetmcptoken", Value::Null),
            "agent" => ctx.send("mcpconnect", json!({"value": change})),
            _ => {}
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        if tag != "port" {
            return;
        }
        match values.first().and_then(|v| v.trim().parse::<u16>().ok()).filter(|p| *p >= 1024) {
            Some(port) => self.set(json!({"port": port}), ctx),
            None => ctx.toast(ToastKind::Error, "The port must be between 1024 and 65535"),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let inside = page::body(area, buf, theme, "MCP for coding agents", focused);
        let body = self.tabs.render(inside, buf, theme, &TABS, focused);
        match self.tabs.at {
            SERVER => {
                let lines = self.server_lines(theme, body.width);
                self.view.render(body, buf, &lines);
            }
            TOOLS => {
                let (top, under) = page::split(body, body.height.saturating_sub(2));
                self.tool_table.render(top, buf, theme, focused, "Loading…");
                let note = [Line::default(), page::note(theme, "Enter or space turns a tool on or off. Read-only is on the Server tab.")];
                TextView::wrapped().render(under, buf, &note);
            }
            AGENTS => {
                let (top, under) = page::split(body, body.height.saturating_sub(5));
                let empty = if self.agents.is_some() { "No agents known" } else { "Loading…" };
                self.agent_table.render(top, buf, theme, focused, empty);
                let mut lines = vec![Line::default()];
                if let Some(id) = self.agent_table.current_id() {
                    lines.push(Line::raw(format!("Changes {}", config_of(id).0)));
                }
                if !self.agent_error.is_empty() {
                    lines.extend(page::error(theme, &self.agent_error));
                }
                lines.push(page::note(theme, "Agents on this machine. Enter or space connects and disconnects."));
                TextView::wrapped().render(under, buf, &lines);
            }
            _ => {}
        }
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        let mut all = vec![Action::new("1-3", C('1'), "tabs").hint()];
        match self.tabs.at {
            SERVER => all.extend([
                Action::new("t", C('t'), "HTTP on / off").hint(),
                Action::new("s", C('s'), "serve from this terminal"),
                Action::new("o", C('o'), "read-only").hint(),
                Action::new("p", C('p'), "port"),
                Action::new("n", C('n'), "listen on the network"),
                Action::new("x", C('x'), "show or hide the token"),
                Action::new("y", C('y'), "copy the token"),
                Action::new("R", C('R'), "new token"),
                Action::new("c", C('c'), "copy the ssh command").hint(),
                Action::new("a", C('a'), "copy the claude command"),
            ]),
            TOOLS => all.push(Action::new("Enter", KeyCode::Enter, "tool on / off").hint()),
            _ => all.push(Action::new("Enter", KeyCode::Enter, "connect / disconnect").hint()),
        }
        all
    }
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
