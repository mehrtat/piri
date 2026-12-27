//! The long answers and the files a screen asks for: a pull's or a push's
//! lines as they come, and a report written to disk. Each runs on its own
//! thread and answers with events, like the backend.

use std::collections::HashMap;
use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::host::{self, HostEvent};
use crate::client;
use crate::ui::bridge;

/// A layer's progress is passed on no more often than this.
const EVERY: Duration = Duration::from_millis(200);

#[derive(Default)]
struct Open {
    conn: Option<UnixStream>,
    stopped: bool,
}

static OPEN: LazyLock<Mutex<HashMap<String, Open>>> = LazyLock::new(Mutex::default);

fn open() -> MutexGuard<'static, HashMap<String, Open>> {
    OPEN.lock().unwrap_or_else(|e| e.into_inner())
}

fn post(event: Value) {
    host::post(HostEvent::Event(event));
}

/// Which lines go on to the screen: all but a layer's byte counts that
/// follow too closely on its last ones.
#[derive(Default)]
struct Throttle(HashMap<String, Instant>);

impl Throttle {
    fn pass(&mut self, line: &Value, now: Instant) -> bool {
        let detail = &line["progressDetail"];
        if detail["current"].is_null() || detail["current"] == detail["total"] {
            return true;
        }
        let id = line["id"].as_str().unwrap_or("").to_owned();
        if self.0.get(&id).is_some_and(|at| now.duration_since(*at) < EVERY) {
            return false;
        }
        self.0.insert(id, now);
        true
    }
}

/// The engine says why in a line of its own, even under HTTP 200.
fn error_of(line: &Value) -> Option<String> {
    line["error"].as_str().or_else(|| line["message"].as_str()).map(str::to_owned)
}

pub fn start(path: String, registry: Option<String>, tag: String) {
    open().insert(tag.clone(), Open::default());
    let spawned = std::thread::Builder::new().name("kiri-tui-stream".into()).spawn({
        let tag = tag.clone();
        move || {
            let auth = registry.as_deref().and_then(bridge::registry_auth);
            let (mut failed, mut throttle) = (None, Throttle::default());
            // Cancelled already, it is shut as soon as it opens.
            let opened = |c: &UnixStream| {
                if let Some(o) = open().get_mut(&tag) {
                    if o.stopped {
                        let _ = c.shutdown(std::net::Shutdown::Both);
                    } else {
                        o.conn = c.try_clone().ok();
                    }
                }
            };
            let status = client::post_lines_closable(&path, auth.as_deref(), opened, |line| {
                if let Some(e) = error_of(&line) {
                    failed = Some(e);
                }
                if throttle.pass(&line, Instant::now()) {
                    post(json!({"type": "tui-stream", "tag": tag, "line": line}));
                }
            });
            let stopped = open().remove(&tag).is_some_and(|o| o.stopped);
            let error = failed.or_else(|| match status {
                Ok(s) if (200..300).contains(&s) => None,
                Ok(s) => Some(format!("HTTP {s}")),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    Some("The engine sent nothing for 2 minutes. It may still be working: check again later.".to_owned())
                }
                Err(e) => Some(e.to_string()),
            });
            post(json!({"type": "tui-stream", "tag": tag, "done": true, "cancelled": stopped, "error": error.filter(|_| !stopped)}));
        }
    });
    if let Err(e) = spawned {
        open().remove(&tag);
        post(json!({"type": "tui-stream", "tag": tag, "done": true, "error": e.to_string()}));
    }
}

/// Shuts the request: the engine stops a pull nothing else is following.
pub fn stop(tag: &str) {
    if let Some(o) = open().get_mut(tag) {
        o.stopped = true;
        if let Some(c) = &o.conn {
            let _ = c.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// `~` and `~/…` are the home directory, as a shell reads them.
fn expand(file: &str, home: Option<&Path>) -> PathBuf {
    match (file.strip_prefix('~'), home) {
        (Some(""), Some(home)) => home.to_owned(),
        (Some(rest), Some(home)) if rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(file),
    }
}

/// A new file holding `bytes`; one already there is left alone.
fn write_new(to: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    f.write_all(bytes)
}

pub fn save(path: String, file: String, tag: String) {
    let _ = std::thread::Builder::new().name("kiri-tui-save".into()).spawn(move || {
        let to = expand(&file, std::env::var_os("HOME").map(PathBuf::from).as_deref());
        let result = client::request("GET", &path, None)
            .and_then(|r| if r.ok() { Ok(r.body) } else { Err(io::Error::other(r.error())) })
            .and_then(|body| write_new(&to, &body));
        // The whole path, so it can be found from anywhere.
        let shown = std::path::absolute(&to).unwrap_or(to);
        post(json!({"type": "tui-saved", "tag": tag, "file": shown.to_string_lossy(), "error": result.err().map(|e| e.to_string())}));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_counts_are_passed_on_a_few_times_a_second_and_the_rest_always() {
        let mut t = Throttle::default();
        let start = Instant::now();
        let at = |id: &str, current: u64| json!({"status": "Downloading", "id": id, "progressDetail": {"current": current, "total": 10}});
        assert!(t.pass(&at("a", 1), start));
        assert!(!t.pass(&at("a", 2), start + Duration::from_millis(50)));
        assert!(t.pass(&at("b", 2), start + Duration::from_millis(50)));
        assert!(t.pass(&at("a", 10), start + Duration::from_millis(60)), "the last count");
        assert!(t.pass(&at("a", 3), start + EVERY));
        assert!(t.pass(&json!({"status": "Pull complete", "id": "a"}), start));
        assert_eq!(error_of(&json!({"error": "no such tag"})).as_deref(), Some("no such tag"));
    }

    #[test]
    fn a_report_goes_to_a_new_file_only() {
        assert_eq!(expand("~/a.json", Some(Path::new("/home/u"))), Path::new("/home/u/a.json"));
        assert_eq!(expand("/tmp/~a", Some(Path::new("/home/u"))), Path::new("/tmp/~a"));
        let dir = std::env::temp_dir().join(format!("piri-tui-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sbom.json");
        let _ = std::fs::remove_file(&file);
        write_new(&file, b"one").unwrap();
        assert_eq!(write_new(&file, b"two").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&file).unwrap(), b"one");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
