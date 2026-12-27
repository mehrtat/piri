//! Updates: what runs, what the latest release is, and the commands that
//! install it for the way Piri was installed (deb, rpm, Arch, or a copied
//! binary); Forge's own check and update. Releases are this fork's, on
//! github.com/mehrtat/piri, and nothing is installed without a yes.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseEvent};
use ratatui::layout::Rect;
use ratatui::text::Line;
use serde_json::{Value, json};

use super::page::{self, Engine, text_of};
use super::{Action, Ctx, Screen, Theme, ToastKind, Tone};
use crate::tui::text::{bytes, clean, clean_lines};
use crate::tui::widgets::TextView;

const REPO: &str = "https://github.com/mehrtat/piri";

/// Says how the running program was installed: `deb|rpm|arch <package>` or
/// `static <path>`.
const DETECT: &str = r#"exe=$(readlink -f "$1") || exit 1
if command -v dpkg >/dev/null 2>&1 && p=$(dpkg -S "$exe" 2>/dev/null); then echo "deb ${p%%:*}"
elif command -v pacman >/dev/null 2>&1 && p=$(pacman -Qqo "$exe" 2>/dev/null); then echo "arch $p"
elif command -v rpm >/dev/null 2>&1 && p=$(rpm -qf --qf '%{NAME}' "$exe" 2>/dev/null); then echo "rpm $p"
else echo "static $exe"; fi"#;

#[derive(Debug, Clone, PartialEq)]
enum Package {
    /// By the name its next release has.
    Deb(&'static str),
    Rpm(&'static str),
    Arch,
    /// A binary no package owns, and the folder it is in.
    Static { dir: String },
}

#[derive(Debug, Default)]
pub struct Updates {
    engine: Engine,
    visible: bool,
    package: Option<Package>,
    /// The `updatestate` event.
    state: Option<Value>,
    checking: bool,
    /// The last `forgecheck` answer.
    forge: Option<Value>,
    /// The `nativebuild` report: what Forge is installed.
    builder: Option<Value>,
    forge_note: (bool, String),
    /// Whether to check when this screen opens; on until said otherwise.
    auto_off: bool,
    view: TextView,
}

fn parse_package(out: &str) -> Option<Package> {
    let (kind, name) = out.trim().split_once(' ')?;
    // `kiri` and `kiri-lite` are the names from before the rebrand.
    let next = match name {
        "piri-tui" => "piri-tui",
        n if n.contains("lite") => "piri-lite",
        _ => "piri",
    };
    match kind {
        "deb" => Some(Package::Deb(next)),
        "rpm" => Some(Package::Rpm(next)),
        "arch" => Some(Package::Arch),
        "static" => Some(Package::Static { dir: name.rsplit_once('/').map(|(d, _)| if d.is_empty() { "/" } else { d })?.to_owned() }),
        _ => None,
    }
}

/// A release's version, and nothing that could be more than that: it goes
/// into commands.
fn valid_version(v: &str) -> bool {
    let (numbers, pre) = v.split_once('-').map_or((v, None), |(n, p)| (n, Some(p)));
    let parts: Vec<&str> = numbers.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && pre.is_none_or(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'))
}

fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The shell lines that install release `v`, or why there are none.
fn install_script(package: &Package, v: &str, arch: &str) -> Result<String, &'static str> {
    if !valid_version(v) {
        return Err("The release's version is not one Piri can put in a command");
    }
    let (deb, rpm) = match arch {
        "x86_64" => ("amd64", "x86_64"),
        "aarch64" => ("arm64", "aarch64"),
        _ => return Err("There is no release for this processor"),
    };
    let fetch = |file: &str| {
        format!(
            "set -e\ncd \"$(mktemp -d)\"\nu={REPO}/releases/download/v{v}\ncurl -fLO $u/{file}\ncurl -fLO $u/SHA256SUMS-linux\nsha256sum -c --ignore-missing SHA256SUMS-linux\n"
        )
    };
    Ok(match package {
        Package::Deb(name) => {
            let file = format!("{name}_{v}_{deb}.deb");
            format!("{}sudo apt-get install ./{file}", fetch(&file))
        }
        Package::Rpm(name) => {
            let file = format!("{name}-{v}-1.{rpm}.rpm");
            format!("{}sudo rpm -Uvh ./{file}", fetch(&file))
        }
        // The PKGBUILD on the default branch is updated after each release.
        Package::Arch => format!("set -e\nd=$(mktemp -d)\ngit clone --depth 1 {REPO} \"$d/piri\"\ncd \"$d/piri/contrib/linux/arch\"\nmakepkg -si"),
        Package::Static { dir } => {
            let file = format!("piri-lite_{v}_{deb}.deb");
            format!(
                "{}ar x {file}\ntar -xf data.tar.*\nsudo install -m755 usr/bin/kiri usr/bin/kiri-init {}\nsudo systemctl try-restart kiri",
                fetch(&file),
                quoted(&format!("{dir}/"))
            )
        }
    })
}

impl Updates {
    fn state_str(&self, key: &str) -> &str {
        self.state.as_ref().and_then(|s| s[key].as_str()).unwrap_or("")
    }

    /// The newer release, when a check found one.
    fn newer(&self) -> Option<&str> {
        let latest = self.state_str("latest");
        (self.state_str("state") == "package" && !latest.is_empty() && latest != self.state_str("current")).then_some(latest)
    }

    fn script(&self) -> Option<Result<String, &'static str>> {
        Some(install_script(self.package.as_ref()?, self.newer()?, std::env::consts::ARCH))
    }

    fn forge_update(&self) -> Option<&str> {
        self.forge.as_ref().filter(|f| f["update_available"] == true).and_then(|f| f["latest"].as_str())
    }

    fn check(&mut self, ctx: &mut Ctx) {
        self.checking = true;
        self.forge_note = (true, String::new());
        ctx.send("updatecheck", Value::Null);
        ctx.send("forgecheck", Value::Null);
    }

    fn lines(&self, theme: &Theme, width: u16) -> Vec<Line<'static>> {
        let mut lines = self.engine.lines(theme);
        lines.push(page::heading(theme, "Piri"));
        let current = self.state_str("current");
        let current = if current.is_empty() { env!("CARGO_PKG_VERSION") } else { current };
        lines.push(page::pair(theme, "Installed", clean(current)));
        let installed_as = match &self.package {
            Some(Package::Deb(name)) => format!("Debian package {name}"),
            Some(Package::Rpm(name)) => format!("RPM package {name}"),
            Some(Package::Arch) => "Arch package".to_owned(),
            Some(Package::Static { dir }) => format!("a binary of no package, in {}", clean(dir)),
            None => "not known yet".to_owned(),
        };
        lines.push(page::pair(theme, "Installed as", installed_as));
        let latest = match (self.checking, self.state_str("state")) {
            (true, _) => "checking…".to_owned(),
            (_, "package") => self.newer().map_or_else(|| "none newer: up to date".to_owned(), clean),
            (_, "dev" | "test") => "a development build: releases are not offered".to_owned(),
            (_, "error") => "the check failed".to_owned(),
            (_, "") => "not checked (c checks now)".to_owned(),
            (_, other) => clean(other),
        };
        lines.push(page::pair(theme, "Latest", latest));
        let error = self.state_str("error");
        if !error.is_empty() {
            lines.extend(page::error(theme, error));
        }
        lines.push(page::pair(theme, "Automatic", if self.auto_off { "off" } else { "on: checks when this screen is first opened" }));
        lines.push(page::pair(theme, "Releases from", format!("{REPO}/releases")));
        if let Some(v) = self.newer() {
            lines.push(page::pair(theme, "Release notes", format!("{REPO}/releases/tag/v{}", clean(v))));
            match self.script() {
                Some(Ok(script)) => {
                    lines.push(Line::default());
                    lines.push(page::heading(theme, "To install it (i runs this here)"));
                    lines.extend(clean_lines(&script).into_iter().map(Line::raw));
                    lines.push(page::note(theme, "Upgrading restarts a running engine: containers stop, and those with a restart policy start again."));
                    if self.package == Some(Package::Arch) {
                        lines.push(page::note(theme, "The package is built from the newest PKGBUILD, which can trail the release by a little. makepkg refuses to run as root."));
                    }
                }
                Some(Err(why)) => lines.push(Line::styled(why, theme.fg(Tone::Warn))),
                None => lines.push(page::note(theme, "Working out how Piri was installed…")),
            }
        }
        lines.push(Line::default());
        lines.push(page::heading(theme, "Forge"));
        match &self.builder {
            Some(b) if b["forge"]["installed"] == true => lines.push(page::pair(theme, "Installed", text_of(&b["forge"]["version"]))),
            Some(b) if b["forge"].is_object() => lines.push(page::pair(theme, "Installed", "no")),
            Some(b) => lines.extend(page::error(theme, b["error"].as_str().unwrap_or(""))),
            None => lines.push(page::note(theme, "Loading…")),
        }
        match &self.forge {
            Some(f) if f["error"].is_string() => lines.extend(page::error(theme, f["error"].as_str().unwrap_or(""))),
            Some(f) => {
                if let Some(v) = self.forge_update() {
                    let size = f["size"].as_f64().filter(|s| *s > 0.0).map_or_else(String::new, |s| format!(" ({})", bytes(s)));
                    lines.push(page::pair(theme, "Update", format!("{}{size} (f installs it)", clean(v))));
                    lines.extend(clean_lines(f["notes"].as_str().unwrap_or("")).into_iter().map(Line::raw));
                    if f["notes_url"].is_string() {
                        lines.push(page::pair(theme, "Notes", text_of(&f["notes_url"])));
                    }
                } else {
                    lines.push(page::pair(theme, "Update", "none newer"));
                }
            }
            None => {}
        }
        let (ok, note) = &self.forge_note;
        if !note.is_empty() {
            if *ok {
                lines.push(Line::styled(note.clone(), theme.fg(Tone::Ok)));
            } else {
                lines.extend(page::error(theme, note));
            }
        }
        lines.push(Line::default());
        let mut keys = vec![("c", "check now"), ("a", "automatic on/off"), ("r", "copy release address")];
        if self.newer().is_some() {
            keys.extend([("i", "install"), ("y", "copy the commands")]);
        }
        if self.forge_update().is_some() {
            keys.push(("f", "update Forge"));
        }
        lines.extend(page::keys(theme, width, &keys));
        lines
    }
}

impl Screen for Updates {
    fn id(&self) -> &'static str {
        "updates"
    }
    fn title(&self) -> &'static str {
        "Updates"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        self.view.wrap = true;
        self.view.top();
        if self.package.is_none() {
            let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            ctx.capture(["sh", "-c", DETECT, "sh", &exe].map(str::to_owned).to_vec(), "updates-package");
        }
        ctx.send("nativebuild", Value::Null);
        if !self.auto_off && self.state.is_none() && !self.checking {
            self.check(ctx);
        }
    }

    fn leave(&mut self, _ctx: &mut Ctx) {
        self.visible = false;
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        if self.engine.on_event(kind, event) && self.visible {
            ctx.send("nativebuild", Value::Null);
        }
        match kind {
            "tui-cmd" if event["tag"] == "updates-package" => {
                self.package = parse_package(event["out"].as_str().unwrap_or(""));
            }
            "prefs" => self.auto_off = event["prefs"]["updateAuto"] == false,
            "updatestate" => {
                self.checking = false;
                self.state = Some(event.clone());
            }
            "forgecheck" => self.forge = Some(event.clone()),
            "nativebuild" => self.builder = Some(event.clone()),
            "forgeupdated" => {
                self.forge = None;
                self.forge_note = match event["error"].as_str() {
                    Some(e) => (false, e.to_owned()),
                    None => (true, format!("Forge is now {}", text_of(&event["updated_to"]))),
                };
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        match key.code {
            KeyCode::Char('c') => self.check(ctx),
            KeyCode::Char('a') => {
                // No answer comes back for a pref: take it as saved.
                self.auto_off = !self.auto_off;
                ctx.send("setpref", json!({"name": "updateAuto", "value": !self.auto_off}));
            }
            KeyCode::Char('r') => {
                let url = self.newer().map_or_else(|| format!("{REPO}/releases"), |v| format!("{REPO}/releases/tag/v{}", clean(v)));
                ctx.copy(url);
            }
            KeyCode::Char('y') => match self.script() {
                Some(Ok(script)) => ctx.copy(script),
                _ => ctx.toast(ToastKind::Info, "There is nothing to install"),
            },
            KeyCode::Char('i') => match self.script() {
                Some(Ok(script)) => {
                    let version = clean(self.newer().unwrap_or(""));
                    let mut body = vec![format!("Runs the commands on this screen, in this terminal, to install Piri {version}.")];
                    body.extend(script.lines().filter(|l| l.starts_with("sudo") || l.starts_with("makepkg")).map(clean));
                    body.push("A running engine restarts: containers stop; those with a restart policy start again.".to_owned());
                    ctx.confirm("install", "Install the update", body);
                }
                Some(Err(why)) => ctx.toast(ToastKind::Error, why),
                None => ctx.toast(ToastKind::Info, "Check first (c): no newer release is known"),
            },
            KeyCode::Char('f') => {
                if let Some(v) = self.forge_update() {
                    let body = vec![format!("Download and install Forge {}.", clean(v)), "Builds that are running may be interrupted.".to_owned()];
                    ctx.confirm("forge", "Update Forge", body);
                } else {
                    ctx.toast(ToastKind::Info, "No Forge update is known: c checks");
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
            "install" => {
                if let Some(Ok(script)) = self.script() {
                    ctx.run(vec!["sh".to_owned(), "-c".to_owned(), script]);
                }
            }
            "forge" => {
                self.forge_note = (true, "Updating Forge…".to_owned());
                ctx.send("forgeupdate", Value::Null);
            }
            _ => {}
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let body = page::body(area, buf, theme, "Updates", focused);
        let lines = self.lines(theme, body.width);
        self.view.wrap = true;
        self.view.render(body, buf, &lines);
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        vec![
            Action::new("c", C('c'), "check now").hint(),
            Action::new("i", C('i'), "install the update").hint(),
            Action::new("y", C('y'), "copy the install commands"),
            Action::new("r", C('r'), "copy the release address"),
            Action::new("a", C('a'), "automatic check on / off"),
            Action::new("f", C('f'), "update Forge"),
        ]
    }
}

#[cfg(test)]
#[path = "updates_tests.rs"]
mod tests;
