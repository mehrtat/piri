//! The terminal UI's way into the window's backend. Mounted as a child of
//! `ui` (see ui/mod.rs), so it reaches what the page reaches without that
//! module being opened up.

use std::sync::mpsc::{self, Sender};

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
        handle_with(text, &self.tx, false, None, emit, spawn_builds, ready);
    }

    /// Before the program ends: this process's shares are closed. The engine
    /// is left as it is, whatever the window's "stop on quit" says.
    pub fn close(&self) {
        sharing::close_all();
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
