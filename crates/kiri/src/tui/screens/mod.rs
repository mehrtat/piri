//! The screens. Each is one file with one type implementing [`Screen`]; all
//! are registered here, so filling one in touches only its own file.
//!
//! Writing one (screens/containers.rs does all of it):
//! - Data arrives in `on_event(kind, event)`: every event of the window's
//!   backend ("lists", "inspect", ...; see `kiri.on` in ui/index.html) and of
//!   this UI's workers. Clean the engine's strings before showing them.
//! - A screen does no I/O. It asks through [`Ctx`]: `send` (a command of the
//!   page), `api` (the engine's REST API; the answer is a "tui-api" event
//!   carrying your `tag`, so start tags with your id), `confirm` and `prompt`
//!   (answered in `on_confirm` / `on_prompt`), `shell`, `edit`, `run`, `copy`,
//!   `toast`, `open`.
//! - Streams start in `enter` or on a key, and stop in `leave`.
//! - `widgets` has the table, log view, text view, tabs and meters.
//! - Tests feed events in, read `ctx.output` out and `render` into a `Buffer`
//!   (screens/containers_tests.rs).

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseEvent};
use ratatui::layout::Rect;
use serde_json::Value;

pub use super::ctx::{Ctx, Field, ToastKind};
pub use super::theme::{Theme, Tone};

mod builds;
mod compose;
mod containers;
mod diagnostics;
mod from_docker;
mod gpu;
mod images;
mod kubernetes;
mod machines;
mod mcp;
mod networks;
/// What the SYSTEM screens share.
mod page;
mod plugins;
mod registries;
mod settings;
mod setup;
mod share;
mod storage;
mod updates;
mod volumes;

/// One key a screen answers: listed in the help and the command palette,
/// and in the status bar when `hint` is set.
#[derive(Debug, Clone, Copy)]
pub struct Action {
    pub key: KeyCode,
    /// The key as the help writes it.
    pub keys: &'static str,
    pub label: &'static str,
    pub hint: bool,
    /// Deletes something: a menu shows it in red.
    pub danger: bool,
}

impl Action {
    pub const fn new(keys: &'static str, key: KeyCode, label: &'static str) -> Action {
        Action { key, keys, label, hint: false, danger: false }
    }
    pub const fn hint(mut self) -> Action {
        self.hint = true;
        self
    }
    pub const fn danger(mut self) -> Action {
        self.danger = true;
        self
    }
}

/// What can be done with a row: opened by Enter or a right click on it.
#[derive(Debug, Clone)]
pub struct Menu {
    pub title: String,
    /// The rows it acts on. The app asks again before it acts: when they are
    /// others by then, nothing happens.
    pub about: Vec<String>,
    /// The cell it opens at.
    pub at: (u16, u16),
    /// Each is the key the screen answers.
    pub items: Vec<Action>,
}

pub trait Screen {
    /// The name parity.rs and `ctx.open` use.
    fn id(&self) -> &'static str;
    /// The name in the sidebar.
    fn title(&self) -> &'static str;

    /// Shown: ask for what it needs, start its streams.
    fn enter(&mut self, _ctx: &mut Ctx) {}
    /// Hidden: stop its streams.
    fn leave(&mut self, _ctx: &mut Ctx) {}
    /// Once a second while shown.
    fn tick(&mut self, _ctx: &mut Ctx) {}

    /// Every event of the backend and of the UI's workers, shown or not;
    /// `kind` is its `type`. Its strings are the engine's: clean them
    /// (`Cell::clean`, `text::clean`) before keeping them for display.
    fn on_event(&mut self, _kind: &str, _event: &Value, _ctx: &mut Ctx) {}

    /// A key, offered to the screen before the app's own keys. True when used.
    fn on_key(&mut self, _key: KeyEvent, _ctx: &mut Ctx) -> bool {
        false
    }
    /// Pasted text, while the screen has the focus.
    fn on_paste(&mut self, _text: &str, _ctx: &mut Ctx) {}
    fn on_mouse(&mut self, _event: MouseEvent, _ctx: &mut Ctx) {}
    /// What the person typed after `/`; "" clears it.
    fn on_filter(&mut self, _filter: &str) {}
    fn on_confirm(&mut self, _tag: &str, _ctx: &mut Ctx) {}
    fn on_prompt(&mut self, _tag: &str, _values: Vec<String>, _ctx: &mut Ctx) {}
    fn on_edited(&mut self, _tag: &str, _text: String, _ctx: &mut Ctx) {}

    /// Draws into `area`. `focused`: keys go here, not to the sidebar.
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool);

    fn actions(&self) -> Vec<Action> {
        Vec::new()
    }
    /// The menu of the row under the cursor, or with `click`, a cell, only
    /// if the row is there. A screen that has one gets no Enter in its list.
    fn menu(&self, _click: Option<(u16, u16)>) -> Option<Menu> {
        None
    }
    /// What ends with this UI, if anything: the question `q` asks says so.
    fn on_quit(&self) -> Option<String> {
        None
    }
    /// A line for the top of every other screen, which `M` or a click follows
    /// here.
    fn banner(&self) -> Option<String> {
        None
    }
    /// A question for a person who has just arrived and touched nothing yet:
    /// its title and text. Asking is showing it; yes is `on_confirm("offer")`.
    fn offer(&mut self, _ctx: &mut Ctx) -> Option<(String, Vec<String>)> {
        None
    }
    /// The number beside its name in the sidebar.
    fn count(&self) -> Option<usize> {
        None
    }
}

/// Every screen under its sidebar heading, in sidebar order.
pub fn registry() -> Vec<(&'static str, Box<dyn Screen>)> {
    const WORK: &str = "WORKLOADS";
    const BUILD: &str = "BUILD";
    const REACH: &str = "CONNECT";
    const SYSTEM: &str = "SYSTEM";
    vec![
        (WORK, Box::new(containers::Containers::new())),
        (WORK, Box::new(images::Images::default())),
        (WORK, Box::new(volumes::Volumes::default())),
        (WORK, Box::new(networks::Networks::default())),
        (BUILD, Box::new(compose::Compose::default())),
        (BUILD, Box::new(builds::Builds::default())),
        (BUILD, Box::new(kubernetes::Kubernetes::default())),
        (REACH, Box::new(share::Share::default())),
        (REACH, Box::new(machines::Machines::default())),
        (REACH, Box::new(registries::Registries::default())),
        (SYSTEM, Box::new(from_docker::FromDocker::default())),
        (SYSTEM, Box::new(plugins::Plugins::default())),
        (SYSTEM, Box::new(gpu::Gpu::default())),
        (SYSTEM, Box::new(storage::Storage::default())),
        (SYSTEM, Box::new(mcp::Mcp::default())),
        (SYSTEM, Box::new(settings::Settings::default())),
        (SYSTEM, Box::new(diagnostics::Diagnostics::default())),
        (SYSTEM, Box::new(updates::Updates::default())),
        (SYSTEM, Box::new(setup::Setup::default())),
    ]
}
