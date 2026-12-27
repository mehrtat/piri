//! GPU: what containers can use of this server's GPU, what is missing and the
//! command that fixes it, a self-test, and the local inference servers that
//! containers can reach.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use serde_json::{Value, json};

use super::{Action, Ctx, Screen, Theme, ToastKind, Tone};
use crate::tui::text::clean;
use crate::tui::widgets::{TextView, panel};

/// Seconds between two readings while the screen is shown.
const POLL: u8 = 10;

#[derive(Debug, Default)]
pub struct Gpu {
    /// The last `gpu` answer.
    report: Option<Value>,
    test: Option<Value>,
    testing: bool,
    /// The last `gpudetect` answer.
    servers: Option<Value>,
    detecting: bool,
    saving: bool,
    stopped: bool,
    since: u8,
    view: TextView,
}

fn text_of(v: &Value) -> String {
    clean(v.as_str().unwrap_or(""))
}

fn list(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().map(text_of).filter(|s| !s.is_empty()).collect()
}

/// The engine's advice names the `kiri` command; here it is `piri`.
fn piri_words(s: &str) -> String {
    s.replace("`kiri ", "`piri ").replace("sudo kiri ", "sudo piri ")
}

/// The command an advice asks to run: what it puts between backticks.
fn command_in(hint: &str) -> Option<String> {
    let mut parts = hint.split('`');
    parts.next()?;
    let command = parts.next()?;
    parts.next()?;
    Some(command.to_owned())
}

/// How a container reaches a server that listens on this host.
fn from_a_container(url: &str) -> String {
    match url.rsplit(':').next() {
        Some(port) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => format!("http://host.docker.internal:{port}"),
        _ => url.to_owned(),
    }
}

fn pair(theme: &Theme, label: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![Span::styled(format!("{label:<11}"), theme.fg(Tone::Muted)), Span::raw(value.into())])
}

impl Gpu {
    /// The report, when it is one and not an error.
    fn ok(&self) -> Option<&Value> {
        self.report.as_ref().filter(|r| r["error"].as_str().is_none())
    }

    fn hint(&self) -> String {
        self.ok().map(|r| piri_words(&text_of(&r["hint"]))).unwrap_or_default()
    }

    fn fix(&self) -> Option<String> {
        command_in(&self.hint())
    }

    fn server_urls(&self) -> Vec<String> {
        let servers = self.servers.as_ref().and_then(|s| s["servers"].as_array());
        servers.into_iter().flatten().map(|s| from_a_container(&text_of(&s["url"]))).collect()
    }

    fn lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        let muted = |s: String| Line::styled(s, theme.fg(Tone::Muted));
        let Some(report) = &self.report else {
            return vec![muted("Reading the GPU settings…".into())];
        };
        if let Some(error) = report["error"].as_str() {
            return vec![
                Line::styled("Could not read the GPU settings:", theme.bold(Tone::Err)),
                Line::styled(clean(error), theme.fg(Tone::Err)),
                muted("r reads them again".into()),
            ];
        }
        let (enabled, ready) = (report["enabled"] == true, report["ready"] == true);
        let (mark, word, tone) = match (enabled, ready) {
            (true, true) => (theme.glyph("●", "*"), "Ready: containers can use the GPU", Tone::Ok),
            (true, false) => (theme.glyph("◑", "="), "Enabled, but not ready", Tone::Warn),
            _ => (theme.glyph("○", "-"), "Disabled", Tone::Muted),
        };
        let mut lines = vec![Line::styled(format!("{mark} {word}"), theme.bold(tone))];
        if self.saving {
            lines.push(muted("Saving…".into()));
        }
        let backend = text_of(&report["backend"]);
        let words = match backend.as_str() {
            "linux-cdi" => "Linux, through CDI device specs",
            "wsl2" => "WSL2, through /dev/dxg",
            "apple-metal" => "Apple GPU bridge",
            "unsupported" => "not supported on this computer",
            other => other,
        };
        lines.push(pair(theme, "Backend", words));
        let hint = self.hint();
        if !hint.is_empty() {
            lines.push(Line::default());
            lines.push(Line::styled("What is missing", theme.bold(Tone::Warn)));
            lines.push(Line::raw(hint.replace('`', "")));
            if let Some(fix) = self.fix() {
                let how = if fix.contains("gpu setup") { "  (s runs it, y copies)" } else if fix.contains("gpu enable") { "  (e does it)" } else { "  (y copies)" };
                lines.push(Line::from(vec![Span::styled("Fix        ", theme.fg(Tone::Muted)), Span::styled(fix, theme.bold(Tone::Light)), Span::styled(how, theme.fg(Tone::Faint))]));
            }
        }
        lines.push(Line::default());
        lines.push(Line::styled("Devices", theme.bold(Tone::Accent)));
        let devices = report["devices"].as_array().cloned().unwrap_or_default();
        for d in &devices {
            let mut about = text_of(&d["vendor"]);
            if let Some(mib) = d["memory_mib"].as_u64() {
                about += &format!(", {mib} MB");
            }
            let cdi = text_of(&d["cdi_name"]);
            let name = text_of(&d["name"]);
            lines.push(Line::from(vec![Span::styled(format!("  {name}"), theme.fg(Tone::Light)), Span::styled(format!("  {about}"), theme.fg(Tone::Faint))]));
            if !cdi.is_empty() && cdi != name {
                lines.push(muted(format!("    {cdi}")));
            }
        }
        if devices.is_empty() {
            lines.push(muted("  None yet".into()));
        }
        let found = list(&report["detected_hardware"]);
        if !found.is_empty() {
            lines.push(pair(theme, "Hardware", found.join(", ")));
        }
        for (label, key) in [("CDI specs", "cdi_specs"), ("Spec dirs", "cdi_dirs")] {
            let all = list(&report[key]);
            if !all.is_empty() {
                lines.push(pair(theme, label, all.join(", ")));
            }
        }
        let env = text_of(&report["cdi_dirs_env"]);
        if !env.is_empty() {
            lines.push(muted(format!("The spec directories come from {env}.")));
        }
        if ready {
            lines.push(pair(theme, "Use it", "piri run --rm --gpus all <image>"));
        }
        if self.testing {
            lines.push(Line::default());
            lines.push(muted("Testing the GPU…".into()));
        } else if let Some(t) = &self.test {
            lines.push(Line::default());
            if t["ok"] == true {
                let message = text_of(&t["message"]);
                let message = if message.is_empty() { "The GPU test passed".to_owned() } else { message };
                lines.push(Line::styled(format!("{} {message}", theme.glyph("✓", "+")), theme.fg(Tone::Ok)));
            } else {
                let error = piri_words(&text_of(&t["error"]));
                let error = if error.is_empty() { "The GPU test failed".to_owned() } else { error };
                lines.push(Line::styled(format!("{} {error}", theme.glyph("✗", "x")), theme.fg(Tone::Err)));
            }
        }
        lines.push(Line::default());
        lines.push(Line::styled("Local inference servers", theme.bold(Tone::Accent)));
        lines.push(muted("Containers reach a server on this host at host.docker.internal:<port>.".into()));
        if self.detecting {
            lines.push(muted("  Looking…".into()));
        } else if let Some(found) = &self.servers {
            if let Some(error) = found["error"].as_str() {
                lines.push(Line::styled(clean(error), theme.fg(Tone::Err)));
            } else {
                let urls = self.server_urls();
                for (i, s) in found["servers"].as_array().into_iter().flatten().enumerate() {
                    let models = list(&s["models"]);
                    let models = if models.is_empty() { String::new() } else { format!("  ({})", models.join(", ")) };
                    let name = text_of(&s["name"]);
                    let url = urls.get(i).cloned().unwrap_or_default();
                    lines.push(Line::from(vec![Span::styled(format!("  {}  ", i + 1), theme.bold(Tone::Light)), Span::raw(format!("{name}  {url}")), Span::styled(models, theme.fg(Tone::Faint))]));
                }
                if urls.is_empty() {
                    lines.push(muted("  None found".into()));
                } else {
                    lines.push(muted("  A number copies that address.".into()));
                }
            }
        } else {
            lines.push(muted("  D looks for them on this host.".into()));
        }
        lines
    }
}

impl Screen for Gpu {
    fn id(&self) -> &'static str {
        "gpu"
    }
    fn title(&self) -> &'static str {
        "GPU"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.view.top();
        self.since = 0;
        ctx.send("gpu", Value::Null);
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        self.since += 1;
        if self.since >= POLL && !self.saving && !self.stopped {
            self.since = 0;
            ctx.send("gpu", Value::Null);
        }
    }

    fn on_event(&mut self, kind: &str, event: &Value, _ctx: &mut Ctx) {
        match kind {
            "gpu" => {
                // Only the answer to a change ends the wait for it.
                if event.get("saved").is_some() {
                    self.saving = false;
                }
                self.report = Some(event.clone());
            }
            "gputest" => {
                self.testing = false;
                self.test = Some(event.clone());
            }
            "gpudetect" => {
                self.detecting = false;
                self.servers = Some(event.clone());
            }
            "state" => {
                self.stopped = event["state"] == "stopped";
                if self.stopped {
                    (self.saving, self.testing, self.detecting) = (false, false, false);
                }
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        match key.code {
            KeyCode::Char('r') => ctx.send("gpu", Value::Null),
            KeyCode::Char('e') => match self.ok().map(|r| r["enabled"] == true) {
                Some(on) if !self.saving => {
                    self.saving = true;
                    self.test = None;
                    ctx.send("setgpu", json!({"value": {"enabled": !on}}));
                }
                Some(_) => {}
                None => ctx.toast(ToastKind::Info, "The GPU settings are not read yet"),
            },
            KeyCode::Char('t') => {
                if !self.ok().is_some_and(|r| r["enabled"] == true) {
                    ctx.toast(ToastKind::Info, "Enable the GPU first (e)");
                } else if !self.testing {
                    self.testing = true;
                    self.test = None;
                    ctx.send("gputest", Value::Null);
                }
            }
            KeyCode::Char('D') => {
                if !self.detecting {
                    self.detecting = true;
                    self.servers = None;
                    ctx.send("gpudetect", Value::Null);
                }
            }
            KeyCode::Char('s') => match self.fix() {
                Some(fix) if fix.contains("gpu setup") => ctx.confirm(
                    "setup",
                    "Run with your rights?",
                    vec!["sudo piri gpu setup".to_owned(), "It writes a CDI device spec for this server's GPU, as root.".to_owned()],
                ),
                _ => ctx.toast(ToastKind::Info, "There is no setup to run"),
            },
            KeyCode::Char('y') => match self.fix() {
                Some(fix) => ctx.copy(fix),
                None => ctx.toast(ToastKind::Info, "There is no fix command to copy"),
            },
            KeyCode::Char(c @ '1'..='9') => match self.server_urls().into_iter().nth(c as usize - '1' as usize) {
                Some(url) => ctx.copy(url),
                None => return false,
            },
            _ => return self.view.key(key),
        }
        true
    }

    fn on_mouse(&mut self, event: MouseEvent, _ctx: &mut Ctx) {
        self.view.mouse(event);
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        if tag == "setup" {
            let exe = std::env::current_exe().map_or_else(|_| "piri".to_owned(), |p| p.to_string_lossy().into_owned());
            ctx.run(vec!["sudo".to_owned(), exe, "gpu".to_owned(), "setup".to_owned()]);
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let inside = panel(area, buf, theme, "GPU", focused);
        if inside.width <= 2 {
            return;
        }
        let lines = if self.stopped {
            vec![
                Line::styled("The engine is not running, or this account cannot reach it.", theme.fg(Tone::Err)),
                Line::styled("See the Setup screen.", theme.fg(Tone::Muted)),
            ]
        } else {
            self.lines(theme)
        };
        self.view.wrap = true;
        self.view.render(Rect::new(inside.x + 1, inside.y, inside.width - 2, inside.height), buf, &lines);
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        vec![
            Action::new("e", C('e'), "enable or disable").hint(),
            Action::new("t", C('t'), "test the GPU").hint(),
            Action::new("D", C('D'), "detect inference servers").hint(),
            Action::new("s", C('s'), "run the setup (sudo)").hint(),
            Action::new("y", C('y'), "copy the fix command").hint(),
            Action::new("r", C('r'), "read again"),
            Action::new("1-9", C('1'), "copy a server's address"),
        ]
    }
}

#[cfg(test)]
#[path = "gpu_tests.rs"]
mod tests;
