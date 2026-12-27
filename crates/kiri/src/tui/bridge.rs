//! The terminal UI's way into the window's backend. Mounted as a child of
//! `ui` (see ui/mod.rs), so it reaches what the page reaches without that
//! module being opened up.

use std::sync::mpsc::{self, Sender};

/// The rule the window's backend hides values by, for what a screen shows.
pub(crate) use super::compose::secret_name;
use super::{Cmd, about, domains_event, emit, emit_docker_state, engine, handle_with, linux, prefs, sharing, spawn_builds, state};
use crate::client;

/// The engine thread, as the window runs it.
#[derive(Debug)]
pub struct Backend {
    tx: Sender<Cmd>,
}

impl Backend {
    pub fn start() -> std::io::Result<Backend> {
        let (tx, rx) = mpsc::channel();
        let engine_tx = tx.clone();
        std::thread::Builder::new().name("kiri-engine".into()).spawn(move || engine(rx, engine_tx))?;
        Ok(Backend { tx })
    }

    /// One command, as the page sends it: `{"cmd": "...", ...}`.
    pub fn send(&self, text: &str) {
        if let Some(path) = typed_compose_path(text, std::env::var_os("HOME")) {
            crate::tui::host::picking(path);
        }
        handle_with(text, &self.tx, false, None, emit, spawn_builds, ready);
    }

    /// Before the program ends: this process's shares are closed, and only
    /// those. The engine is left as it is, whatever the window's "stop on
    /// quit" says.
    pub fn close(&self) {
        sharing::close_own();
    }
}

/// The stored sign-in for the registry of `reference`, as `X-Registry-Auth`
/// carries it; None when not signed in there.
pub(crate) fn registry_auth(reference: &str) -> Option<String> {
    super::logins::header_for(reference)
}

/// What "ready" starts here. The window's own (ready_background) also checks
/// for updates, sends crash reports and fetches tools: nothing a terminal
/// session over SSH should do by being opened.
fn ready(tx: &Sender<Cmd>, _autostart: bool) {
    let tx = tx.clone();
    let _ = std::thread::Builder::new().name("kiri-ready".into()).spawn(move || {
        emit(serde_json::json!({"type": "prefs", "prefs": prefs()}).to_string());
        emit(domains_event());
        emit_docker_state();
        about();
        if client::alive() {
            let _ = tx.send(Cmd::Refresh);
            return;
        }
        // An engine named by KIRI_SOCKET is not the system service: nothing
        // about that service is checked or said.
        if let Some(socket) = std::env::var_os("KIRI_SOCKET") {
            let why = format!("No engine answers at {}", socket.to_string_lossy());
            emit(state("stopped", Some(&why)));
            return;
        }
        let checks = linux::onboarding::checks();
        if linux::onboarding::needed(&checks) {
            emit(checks.to_string());
        }
        // Says why the engine is not reached; never starts it.
        let _ = tx.send(Cmd::Connect);
    });
}

/// The path of `{"cmd":"composeopen","path":…}`: typed in the terminal, where
/// the window asks with a dialog. "~" is the home folder.
fn typed_compose_path(text: &str, home: Option<std::ffi::OsString>) -> Option<std::path::PathBuf> {
    let command: serde_json::Value = serde_json::from_str(text).ok()?;
    if command["cmd"] != "composeopen" {
        return None;
    }
    let path = command["path"].as_str()?.trim();
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => Some(std::path::Path::new(&home).join(rest)),
        _ => (!path.is_empty()).then(|| path.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::typed_compose_path;

    #[test]
    fn only_composeopen_carries_a_typed_path() {
        let home = || Some("/home/x".into());
        assert_eq!(typed_compose_path(r#"{"cmd":"composeopen","path":"~/shop/compose.yaml"}"#, home()), Some("/home/x/shop/compose.yaml".into()));
        assert_eq!(typed_compose_path(r#"{"cmd":"composeopen","path":" ./c.yaml "}"#, home()), Some("./c.yaml".into()));
        assert_eq!(typed_compose_path(r#"{"cmd":"composeopen"}"#, home()), None);
        assert_eq!(typed_compose_path(r#"{"cmd":"files","path":"/etc"}"#, home()), None);
    }
}
