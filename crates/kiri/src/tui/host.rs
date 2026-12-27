//! What the window's backend (ui/) asks of its front end, for the terminal:
//! the functions gtk.rs has, with the page's scripts turned back into events.

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::Value;

/// Something the backend asked of the terminal. Delivered to the main loop, so
/// that only one thread ever writes to the terminal.
#[derive(Debug, Clone, PartialEq)]
pub enum HostEvent {
    /// One of the page's events (`{"type": ...}`).
    Event(Value),
    /// Put this text on the person's clipboard.
    Copy(String),
    /// Close the terminal UI.
    Quit,
}

type Sink = Box<dyn Fn(HostEvent) + Send>;

static SINK: Mutex<Option<Sink>> = Mutex::new(None);

/// Where the backend's events go from now on. Events sent before are dropped,
/// as the window drops those sent before its page has loaded.
pub fn set_sink(sink: impl Fn(HostEvent) + Send + 'static) {
    *SINK.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(sink));
}

pub fn clear_sink() {
    *SINK.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Hands `event` to the main loop. Callable from any thread.
pub fn post(event: HostEvent) {
    if let Some(sink) = SINK.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        sink(event);
    }
}

/// The event inside a script the backend wrote for the page, None for any
/// other script (the page's words in another language).
pub fn event_of(js: &str) -> Option<Value> {
    let json = js.strip_prefix("window.kiri && kiri.on(")?.strip_suffix(')')?;
    serde_json::from_str(json).ok()
}

pub fn eval(js: String) {
    if let Some(event) = event_of(&js) {
        post(HostEvent::Event(event));
    }
}

pub fn copy(text: &str) {
    post(HostEvent::Copy(text.to_owned()));
}

/// A terminal gives no way to read the clipboard: its own paste types the text.
pub fn paste(_done: impl FnOnce(String) + Send + 'static) {}

pub fn quit() {
    post(HostEvent::Quit);
}

#[allow(dead_code)] // part of the window module's shape
pub fn close_window() {
    post(HostEvent::Quit);
}

pub fn zoom() {}

pub fn drag() {}

pub fn relang() {}

pub fn set_appearance(_theme: &str) {}

pub fn font_families(_mono: bool) -> Vec<String> {
    Vec::new()
}

/// No file dialogs in a terminal: the screens ask for a path as text.
pub fn pick_folder(_title: &str, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    done(None);
}

/// The path typed for the next "Open a compose file": the terminal's stand-in
/// for the window's file dialog.
static PICKED: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn picking(path: PathBuf) {
    *PICKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
}

pub fn pick_compose_file(_title: &str, _filters: &[String; 2], done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    done(PICKED.lock().unwrap_or_else(|e| e.into_inner()).take());
}

#[cfg(test)]
mod tests {
    use super::{event_of, pick_compose_file, picking};
    use serde_json::json;

    #[test]
    fn a_typed_path_answers_the_next_file_dialog_once() {
        picking("/srv/shop/compose.yaml".into());
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 0..2 {
            let tx = tx.clone();
            pick_compose_file("", &[String::new(), String::new()], move |p| tx.send(p).unwrap());
        }
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [Some("/srv/shop/compose.yaml".into()), None]);
    }

    #[test]
    fn the_pages_scripts_become_events() {
        assert_eq!(event_of(r#"window.kiri && kiri.on({"type":"state","state":"running"})"#), Some(json!({"type": "state", "state": "running"})));
        assert_eq!(event_of(r#"window.kiriWords && kiriWords({"de":[]})"#), None);
        assert_eq!(event_of("window.kiri && kiri.on(not json)"), None);
    }
}
