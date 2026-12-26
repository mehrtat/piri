//! Setup: why the engine is not reached (stopped, or its socket refused) and
//! the commands that fix it, run in the person's own terminal.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use serde_json::Value;

use super::{Action, Ctx, Screen, Theme, Tone};
use crate::tui::text::clean;
use crate::tui::widgets::{TextView, panel};

/// The checklist's rows, as `piri setup` names them.
const CHECKS: [(&str, &str); 5] = [("engine", "engine installed"), ("running", "engine running"), ("access", "access"), ("docker", "docker uses Piri"), ("builds", "Piri's builder")];

#[derive(Debug, Default)]
pub struct Setup {
    state: String,
    error: String,
    /// The backend's `onboarding` event, when it sent one.
    checks: Option<Value>,
    view: TextView,
}

/// This program, to run again with other words.
fn piri(args: &[&str]) -> Vec<String> {
    let exe = std::env::current_exe().map_or_else(|_| "piri".to_owned(), |p| p.to_string_lossy().into_owned());
    std::iter::once(exe).chain(args.iter().map(|a| (*a).to_owned())).collect()
}

fn words(argv: &[&str]) -> Vec<String> {
    argv.iter().map(|a| (*a).to_owned()).collect()
}

impl Setup {
    fn lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        let (word, tone) = match self.state.as_str() {
            "running" => ("The engine is running.", Tone::Ok),
            "asleep" => ("The engine is ready.", Tone::Ok),
            "booting" => ("The engine is starting…", Tone::Warn),
            "stopping" => ("The engine is stopping…", Tone::Warn),
            "stopped" => ("The engine is not running, or this account cannot reach it.", Tone::Err),
            _ => ("Looking for the engine…", Tone::Muted),
        };
        lines.push(Line::styled(word, theme.bold(tone)));
        if !self.error.is_empty() {
            lines.push(Line::styled(self.error.clone(), theme.fg(Tone::Warn)));
        }
        if let Some(c) = &self.checks {
            lines.push(Line::default());
            for (key, label) in CHECKS {
                let state = c["checks"][key].as_str().unwrap_or("off");
                let (mark, tone) = match state {
                    "ok" => (theme.glyph("✓", "+"), Tone::Ok),
                    "off" => (theme.glyph("·", "."), Tone::Faint),
                    _ => (theme.glyph("✗", "x"), Tone::Warn),
                };
                let hint = match (key, state) {
                    (_, "restart") => "log out and back in once, so the kiri group applies",
                    ("engine", "no") => "install the piri package",
                    _ => "",
                };
                lines.push(Line::from(vec![Span::styled(format!("{mark} {label:<18}"), theme.fg(tone)), Span::styled(hint, theme.fg(Tone::Muted))]));
            }
        }
        lines.push(Line::default());
        lines.push(Line::styled("Fix it here (each runs in this terminal, after you confirm)", theme.bold(Tone::Accent)));
        for (key, what) in [
            ("s", "start the engine now and at boot: sudo systemctl enable --now kiri"),
            ("R", "restart a stuck engine: sudo systemctl restart kiri"),
            ("g", "let this account use it: sudo usermod -aG kiri (then log in again)"),
            ("f", "all of the above that are needed: piri setup all"),
        ] {
            lines.push(Line::from(vec![Span::styled(format!("  {key}  "), theme.bold(Tone::Light)), Span::raw(what)]));
        }
        lines.push(Line::from(vec![Span::styled("  c  ", theme.bold(Tone::Light)), Span::raw("check again")]));
        lines
    }
}

impl Screen for Setup {
    fn id(&self) -> &'static str {
        "setup"
    }
    fn title(&self) -> &'static str {
        "Setup"
    }

    fn enter(&mut self, _ctx: &mut Ctx) {
        self.view.wrap = true;
        self.view.top();
    }

    fn on_event(&mut self, kind: &str, event: &Value, _ctx: &mut Ctx) {
        match kind {
            "state" => {
                let state = event["state"].as_str().unwrap_or("");
                if let Some(e) = event["error"].as_str() {
                    self.error = clean(e);
                } else if state != "stopped" {
                    self.error.clear();
                }
                self.state = clean(state);
            }
            "onboarding" => {
                if let Some(e) = event["error"].as_str() {
                    self.error = clean(e);
                }
                self.checks = Some(event.clone());
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let ask = |ctx: &mut Ctx, tag: &str, command: &str| ctx.confirm(tag, "Run with your rights?", vec![command.to_owned()]);
        match key.code {
            KeyCode::Char('s') => ask(ctx, "start", "sudo systemctl enable --now kiri"),
            KeyCode::Char('R') => ask(ctx, "restart", "sudo systemctl restart kiri"),
            KeyCode::Char('g') => ask(ctx, "group", "sudo usermod -aG kiri \"$USER\""),
            KeyCode::Char('f') => ask(ctx, "setup", "piri setup all"),
            KeyCode::Char('c') => {
                ctx.send("onbcheck", Value::Null);
                ctx.send("refresh", Value::Null);
            }
            _ => return self.view.key(key),
        }
        true
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        match tag {
            "start" => ctx.run(words(&["sudo", "systemctl", "enable", "--now", "kiri"])),
            "restart" => ctx.run(words(&["sudo", "systemctl", "restart", "kiri"])),
            "group" => {
                let user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).unwrap_or_default();
                if !user.is_empty() {
                    ctx.run(words(&["sudo", "usermod", "-aG", "kiri", &user]));
                }
            }
            "setup" => ctx.run(piri(&["setup", "all"])),
            _ => {}
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let inside = panel(area, buf, theme, "Setup", focused);
        if inside.width > 2 {
            let lines = self.lines(theme);
            self.view.wrap = true;
            self.view.render(Rect::new(inside.x + 1, inside.y, inside.width - 2, inside.height), buf, &lines);
        }
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        vec![
            Action::new("s", C('s'), "start the engine").hint(),
            Action::new("g", C('g'), "join the kiri group").hint(),
            Action::new("f", C('f'), "fix all").hint(),
            Action::new("R", C('R'), "restart the engine"),
            Action::new("c", C('c'), "check again").hint(),
        ]
    }
}
