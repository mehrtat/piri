//! What a screen may ask for. Screens do no I/O of their own: they describe it
//! here, the app takes the dialogs, and the main loop does the rest. So a
//! screen's tests never reach an engine.

use serde_json::{Map, Value};

use super::theme::Theme;

/// Something for the main loop to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    /// A command as the window's page sends it, JSON with its `cmd`.
    Send(String),
    /// A request to the engine for what the backend has no command for. The
    /// answer comes back as the event `{"type":"tui-api","tag":…,"ok":…,
    /// "status":…,"body":…,"error":…}`.
    Api { method: &'static str, path: String, body: Option<Value>, tag: String },
    /// One stats sample of each of these containers, as `tui-stats` events.
    Stats(Vec<String>),
    /// A POST whose answer is lines of JSON over time (a pull, a push): each
    /// comes back as `{"type":"tui-stream","tag":…,"line":…}` and the end as
    /// `{"type":"tui-stream","tag":…,"done":true,"cancelled":…,"error":…}`.
    /// `registry` names the image whose stored sign-in goes with it.
    Stream { path: String, registry: Option<String>, tag: String },
    /// Closes the stream with this tag.
    StreamStop(String),
    /// Writes what the engine answers to a GET into a new file, never over one
    /// that is there; the answer is `{"type":"tui-saved","tag":…,"file":…,"error":…}`.
    Save { path: String, file: String, tag: String },
    /// A program run off the screen for what it prints, for what neither the
    /// backend nor the engine's API answers (`piri doctor --json`). The answer
    /// comes back as the event `{"type":"tui-cmd","tag":…,"ok":…,"code":…,
    /// "out":…,"err":…}`.
    Capture { argv: Vec<String>, tag: String },
    Copy(String),
    External(External),
    Quit,
}

/// Work that needs the real terminal: the UI steps aside and comes back.
#[derive(Debug, Clone, PartialEq)]
pub enum External {
    /// A shell in a running container, over the engine's exec API.
    Shell { id: String, name: String },
    /// `$EDITOR` on `text`; the result comes to `Screen::on_edited`.
    Edit { screen: &'static str, tag: String, text: String, suffix: &'static str },
    /// A program the person watches and answers, such as `sudo`.
    Run { argv: Vec<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Ok,
    Info,
    Error,
}

/// One input of a form.
#[derive(Debug, Clone, Default)]
pub struct Field {
    pub label: String,
    pub value: String,
    /// Shown as dots: a password.
    pub secret: bool,
}

impl Field {
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Field {
        Field { label: label.into(), value: value.into(), secret: false }
    }
    #[allow(dead_code)] // for the screens still to be written
    pub fn secret(label: impl Into<String>) -> Field {
        Field { label: label.into(), value: String::new(), secret: true }
    }
}

/// What the app does itself.
#[derive(Debug, Clone)]
pub enum Request {
    Confirm { tag: String, title: String, body: Vec<String> },
    Prompt { tag: String, title: String, fields: Vec<Field> },
    #[allow(dead_code)] // for the screens still to be written
    Open(&'static str),
    Toast(ToastKind, String),
}

/// Handed to every hook of a screen.
#[derive(Debug, Default)]
pub struct Ctx {
    /// The colours and glyphs in use, for what is styled as it arrives.
    pub theme: Theme,
    pub output: Vec<Output>,
    pub requests: Vec<Request>,
}

impl Ctx {
    /// Sends `{"cmd": cmd, ...fields}`; `fields` is a JSON object (or null).
    pub fn send(&mut self, cmd: &str, fields: Value) {
        let mut all = Map::new();
        all.insert("cmd".into(), cmd.into());
        if let Value::Object(fields) = fields {
            all.extend(fields);
        }
        self.output.push(Output::Send(Value::Object(all).to_string()));
    }

    pub fn api(&mut self, method: &'static str, path: impl Into<String>, body: Option<Value>, tag: impl Into<String>) {
        self.output.push(Output::Api { method, path: path.into(), body, tag: tag.into() });
    }

    pub fn stream(&mut self, path: impl Into<String>, registry: Option<String>, tag: impl Into<String>) {
        self.output.push(Output::Stream { path: path.into(), registry, tag: tag.into() });
    }

    pub fn stream_stop(&mut self, tag: impl Into<String>) {
        self.output.push(Output::StreamStop(tag.into()));
    }

    pub fn save(&mut self, path: impl Into<String>, file: impl Into<String>, tag: impl Into<String>) {
        self.output.push(Output::Save { path: path.into(), file: file.into(), tag: tag.into() });
    }

    pub fn capture(&mut self, argv: Vec<String>, tag: impl Into<String>) {
        self.output.push(Output::Capture { argv, tag: tag.into() });
    }

    pub fn stats(&mut self, ids: Vec<String>) {
        self.output.push(Output::Stats(ids));
    }

    pub fn copy(&mut self, text: impl Into<String>) {
        self.output.push(Output::Copy(text.into()));
        self.toast(ToastKind::Info, "Copied (your terminal must allow OSC 52)");
    }

    pub fn toast(&mut self, kind: ToastKind, text: impl Into<String>) {
        self.requests.push(Request::Toast(kind, text.into()));
    }

    /// Asks yes or no; `Screen::on_confirm(tag)` on yes. For everything that
    /// deletes, prunes or shares.
    pub fn confirm(&mut self, tag: impl Into<String>, title: impl Into<String>, body: Vec<String>) {
        self.requests.push(Request::Confirm { tag: tag.into(), title: title.into(), body });
    }

    /// A form; `Screen::on_prompt(tag, values)` when sent.
    pub fn prompt(&mut self, tag: impl Into<String>, title: impl Into<String>, fields: Vec<Field>) {
        self.requests.push(Request::Prompt { tag: tag.into(), title: title.into(), fields });
    }

    #[allow(dead_code)] // for the screens still to be written
    /// Shows the screen with this id.
    pub fn open(&mut self, screen: &'static str) {
        self.requests.push(Request::Open(screen));
    }

    pub fn shell(&mut self, id: impl Into<String>, name: impl Into<String>) {
        self.output.push(Output::External(External::Shell { id: id.into(), name: name.into() }));
    }

    pub fn edit(&mut self, tag: impl Into<String>, text: impl Into<String>, suffix: &'static str) {
        self.output.push(Output::External(External::Edit { screen: "", tag: tag.into(), text: text.into(), suffix }));
    }

    pub fn run(&mut self, argv: Vec<String>) {
        self.output.push(Output::External(External::Run { argv }));
    }
}
