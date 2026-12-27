//! `piri tui`: the window's features in a terminal, for servers reached over
//! SSH. A third front end of the window's backend (ui/): it sends the page's
//! JSON commands and reads the events the page reads.
//!
//! One thread (this one) owns the terminal and the model. Everything else
//! (keys, the backend, workers) reaches it as messages; nothing is drawn when
//! nothing changed.

mod app;
mod ctx;
pub(crate) mod host;
#[cfg(test)]
mod parity;
mod screens;
mod shell;
mod stream;
mod text;
mod theme;
mod tty;
mod widgets;

use std::io::{self, IsTerminal, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{self, Event};
use serde_json::{Value, json};

use self::app::App;
use self::ctx::{External, Output, ToastKind};
use self::host::HostEvent;
use self::theme::Theme;
use crate::client;
use crate::ui::bridge::Backend;

const USAGE: &str = "usage: piri tui [--ascii] [--no-mouse]\n\
    Manage Piri in the terminal, for a server over SSH (ssh -t HOST piri tui).\n\
    --ascii     plain characters only\n\
    --no-mouse  leave the mouse to the terminal (selecting text)\n\
    NO_COLOR turns colours off; COLORTERM=truecolor turns on full colour.";

/// At most one frame per this.
const FRAME: Duration = Duration::from_millis(33);
const TICK: Duration = Duration::from_secs(1);
/// The most that goes to the clipboard through the terminal.
const COPY_MAX: usize = 100_000;

enum Msg {
    Host(HostEvent),
    Input(Event),
    /// The terminal cannot be read any more.
    Closed,
}

#[derive(Debug, Default, PartialEq)]
struct Options {
    ascii: bool,
    no_mouse: bool,
    help: bool,
}

fn options(args: &[String]) -> io::Result<Options> {
    let mut o = Options::default();
    for arg in args {
        match arg.as_str() {
            "--ascii" => o.ascii = true,
            "--no-mouse" => o.no_mouse = true,
            "-h" | "--help" | "help" => o.help = true,
            _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
        }
    }
    Ok(o)
}

/// Reads the keyboard on its own thread; parked while another program has the
/// terminal, so it takes none of that program's keys.
struct Input {
    park: Arc<AtomicBool>,
    parked: Arc<AtomicBool>,
}

impl Input {
    fn start(tx: Sender<Msg>) -> io::Result<Input> {
        let park = Arc::new(AtomicBool::new(false));
        let parked = Arc::new(AtomicBool::new(false));
        let (asked, answer) = (park.clone(), parked.clone());
        std::thread::Builder::new().name("kiri-tui-input".into()).spawn(move || {
            loop {
                if asked.load(Ordering::SeqCst) {
                    answer.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }
                answer.store(false, Ordering::SeqCst);
                let read = match event::poll(Duration::from_millis(100)) {
                    Ok(false) => continue,
                    Ok(true) => event::read(),
                    Err(e) => Err(e),
                };
                let sent = match read {
                    Ok(e) => tx.send(Msg::Input(e)),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(()),
                    Err(_) => {
                        let _ = tx.send(Msg::Closed);
                        return;
                    }
                };
                if sent.is_err() {
                    return;
                }
            }
        })?;
        Ok(Input { park, parked })
    }

    fn pause(&self) {
        self.park.store(true, Ordering::SeqCst);
        let until = Instant::now() + Duration::from_secs(1);
        while !self.parked.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn resume(&self) {
        self.park.store(false, Ordering::SeqCst);
    }
}

/// Standard base64, for OSC 52.
fn base64(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= c.len() { SET[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: gethostname writes at most `buf.len()` bytes into `buf`.
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return String::new();
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// Workers answer with events, like the backend.
fn post(event: Value) {
    host::post(HostEvent::Event(event));
}

fn api(method: &'static str, path: String, body: Option<Value>, tag: String) {
    let _ = std::thread::Builder::new().name("kiri-tui-api".into()).spawn(move || {
        let answer = client::request(method, &path, body.as_ref());
        let event = match answer {
            // 304 is Docker's "already so".
            Ok(r) => {
                let ok = r.ok() || r.status == 304;
                json!({"type": "tui-api", "tag": tag, "ok": ok, "status": r.status, "body": r.json(), "error": (!ok).then(|| r.error())})
            }
            Err(e) => json!({"type": "tui-api", "tag": tag, "ok": false, "status": 0, "error": e.to_string()}),
        };
        post(event);
    });
}

/// The most kept of what a captured program prints, and the longest it may run.
const CAPTURE_MAX: usize = 256 << 10;
const CAPTURE_WAIT: Duration = Duration::from_secs(120);

fn capture(argv: Vec<String>, tag: String) {
    let _ = std::thread::Builder::new().name("kiri-tui-cmd".into()).spawn(move || post(captured(&argv, &tag, CAPTURE_WAIT)));
}

/// Runs `argv` with no input and gives what it printed as a "tui-cmd" event.
fn captured(argv: &[String], tag: &str, wait: Duration) -> Value {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let failed = |why: String| json!({"type": "tui-cmd", "tag": tag, "ok": false, "code": null, "out": "", "err": why});
    let Some((program, args)) = argv.split_first() else { return failed("nothing to run".to_owned()) };
    let mut child = match Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => return failed(format!("could not run {program}: {e}")),
    };
    // Both pipes are emptied as they fill, so a chatty program never stalls.
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            if let Some(mut pipe) = pipe {
                let mut buf = [0u8; 8192];
                while let Ok(n @ 1..) = pipe.read(&mut buf) {
                    let room = CAPTURE_MAX.saturating_sub(kept.len());
                    kept.extend_from_slice(&buf[..n.min(room)]);
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&kept).into_owned());
        });
        rx
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let until = Instant::now() + wait;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return failed(format!("{program} did not finish in {} seconds", wait.as_secs()));
            }
        }
    };
    let text = |rx: std::sync::mpsc::Receiver<String>| rx.recv_timeout(Duration::from_secs(5)).unwrap_or_default();
    json!({"type": "tui-cmd", "tag": tag, "ok": status.success(), "code": status.code(), "out": text(out), "err": text(err)})
}

fn stats(ids: Vec<String>, busy: &Arc<AtomicBool>) {
    // A slow engine gets no second round on top of the first.
    if busy.swap(true, Ordering::SeqCst) {
        return;
    }
    let busy = busy.clone();
    let _ = std::thread::Builder::new().name("kiri-tui-stats".into()).spawn(move || {
        for id in ids {
            // Background: looking must not keep a resting engine awake.
            if let Ok(r) = client::request_background("GET", &format!("/containers/{id}/stats?stream=0&one-shot=1"), None)
                && r.ok()
            {
                post(json!({"type": "tui-stats", "id": id, "stats": r.json()}));
            }
        }
        busy.store(false, Ordering::SeqCst);
    });
}

type Screenful = Terminal<CrosstermBackend<std::fs::File>>;

/// Draws the frame, unless it is the one already on screen.
fn draw(terminal: &mut Screenful, app: &mut App, last: &mut Option<Buffer>) -> io::Result<bool> {
    terminal.autoresize()?;
    let area = terminal.get_frame().area();
    let mut next = Buffer::empty(area);
    app.render(area, &mut next);
    if last.as_ref() == Some(&next) {
        return Ok(true);
    }
    let mut drawn = false;
    terminal.draw(|frame| {
        let target = frame.buffer_mut();
        if target.area == next.area {
            target.content.clone_from(&next.content);
            drawn = true;
        }
    })?;
    // Resized in between: draw again.
    *last = drawn.then_some(next);
    Ok(drawn)
}

struct Runtime {
    app: App,
    backend: Backend,
    tty: tty::Tty,
    input: Input,
    terminal: Screenful,
    stats_busy: Arc<AtomicBool>,
    last: Option<Buffer>,
}

impl Runtime {
    /// Does what the app asked for; false to end.
    fn act(&mut self) -> io::Result<bool> {
        loop {
            let outputs = self.app.take_output();
            if outputs.is_empty() {
                return Ok(true);
            }
            for output in outputs {
                match output {
                    Output::Send(command) => self.backend.send(&command),
                    Output::Api { method, path, body, tag } => api(method, path, body, tag),
                    Output::Stats(ids) => stats(ids, &self.stats_busy),
                    Output::Stream { path, registry, tag } => stream::start(path, registry, tag),
                    Output::StreamStop(tag) => stream::stop(&tag),
                    Output::Save { path, file, tag } => stream::save(path, file, tag),
                    Output::Capture { argv, tag } => capture(argv, tag),
                    Output::Copy(text) => {
                        if text.len() <= COPY_MAX {
                            let mut out = self.tty.writer()?;
                            write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()))?;
                            out.flush()?;
                        } else {
                            self.app.toast(ToastKind::Error, "Too long to copy through the terminal");
                        }
                    }
                    Output::External(work) => self.external(work)?,
                    Output::Quit => return Ok(false),
                }
            }
        }
    }

    fn external(&mut self, work: External) -> io::Result<()> {
        self.input.pause();
        let raw = matches!(work, External::Shell { .. });
        self.tty.suspend(raw);
        let result = match &work {
            External::Shell { id, name } => {
                let mut out = self.tty.writer()?;
                write!(out, "\r\nShell in {} (exit or Ctrl-D to return)\r\n", text::clean(name))?;
                shell::exec(id, &mut out).map(|()| None)
            }
            External::Edit { text, suffix, .. } => shell::edit(text, suffix).map(Some),
            External::Run { argv } => shell::run(argv).map(|()| None),
        };
        self.tty.forget_interrupt();
        // What a shell or an editor left on screen is not what was last drawn.
        self.tty.resume()?;
        // Wipes the screen and ratatui's memory of it. Not `clear()`, which
        // asks the terminal where the cursor is and fails if nothing answers.
        let area = self.terminal.get_frame().area();
        self.terminal.resize(area)?;
        self.last = None;
        self.input.resume();
        match result {
            Ok(Some(new)) => {
                if let External::Edit { screen, tag, .. } = &work {
                    self.app.edited(screen, tag, new);
                }
            }
            Ok(None) => {}
            Err(e) => self.app.toast(ToastKind::Error, &e.to_string()),
        }
        // Whatever ran may have changed things.
        self.backend.send(r#"{"cmd":"refresh"}"#);
        Ok(())
    }

    fn run(&mut self, rx: &Receiver<Msg>) -> io::Result<()> {
        self.app.start();
        let mut tick = Instant::now() + TICK;
        let mut drawn_at = Instant::now() - FRAME;
        let mut dirty = true;
        loop {
            if !self.act()? || tty::signalled() {
                return Ok(());
            }
            let now = Instant::now();
            if dirty && now.duration_since(drawn_at) >= FRAME {
                dirty = !draw(&mut self.terminal, &mut self.app, &mut self.last)?;
                drawn_at = now;
            }
            let until = if dirty { drawn_at + FRAME } else { tick };
            // Capped so a signal is noticed soon.
            let wait = until.saturating_duration_since(Instant::now()).min(Duration::from_millis(250));
            match rx.recv_timeout(wait) {
                Ok(first) => {
                    let mut next = Some(first);
                    // What has piled up is handled before drawing once.
                    let mut budget = 500;
                    while let Some(msg) = next {
                        match msg {
                            Msg::Host(HostEvent::Event(e)) => self.app.event(e),
                            Msg::Host(HostEvent::Copy(text)) => self.app.copy(text),
                            Msg::Host(HostEvent::Quit) | Msg::Closed => return Ok(()),
                            Msg::Input(Event::Key(k)) => self.app.key(k),
                            Msg::Input(Event::Mouse(m)) => self.app.mouse(m),
                            Msg::Input(Event::Paste(p)) => self.app.paste(&p),
                            Msg::Input(Event::Resize(..)) => self.last = None,
                            Msg::Input(_) => {}
                        }
                        budget -= 1;
                        next = if budget > 0 { rx.try_recv().ok() } else { None };
                        // Act between messages, so a key's commands go in order.
                        if !self.act()? {
                            return Ok(());
                        }
                    }
                    dirty = true;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            if Instant::now() >= tick {
                self.app.tick(Instant::now());
                tick = Instant::now() + TICK;
                dirty = true;
            }
        }
    }
}

/// `piri tui`.
pub fn run(args: &[String]) -> io::Result<()> {
    let options = options(args)?;
    if options.help {
        println!("{USAGE}");
        return Ok(());
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("`piri tui` needs a terminal. Over SSH, ask for one: ssh -t HOST piri tui"));
    }
    let theme = Theme::detect(|k| std::env::var(k).ok(), options.ascii);
    let app = App::new(theme, screens::registry(), hostname());
    let (tx, rx) = mpsc::channel();
    let events = tx.clone();
    host::set_sink(move |e| {
        let _ = events.send(Msg::Host(e));
    });
    let backend = Backend::start()?;
    let tty = tty::Tty::enter(tty::log_file()?, !options.no_mouse)?;
    let terminal = Terminal::new(CrosstermBackend::new(tty.writer()?))?;
    let input = Input::start(tx)?;
    let mut runtime = Runtime { app, backend, tty, input, terminal, stats_busy: Arc::default(), last: None };
    let result = runtime.run(&rx);
    runtime.input.pause();
    runtime.backend.close();
    host::clear_sink();
    let Runtime { tty, terminal, .. } = runtime;
    drop(terminal);
    drop(tty);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_captured_program_gives_its_output_and_code() {
        let argv = |script: &str| ["/bin/sh", "-c", script].map(str::to_owned).to_vec();
        let e = captured(&argv("echo hi; echo no >&2; exit 3"), "t", Duration::from_secs(10));
        assert_eq!((e["type"].as_str(), e["tag"].as_str()), (Some("tui-cmd"), Some("t")));
        assert_eq!((e["ok"].as_bool(), e["code"].as_i64(), e["out"].as_str(), e["err"].as_str()), (Some(false), Some(3), Some("hi\n"), Some("no\n")));
        let slow = captured(&argv("exec sleep 30"), "t", Duration::from_millis(200));
        assert!(slow["err"].as_str().unwrap().contains("did not finish"), "{slow}");
        assert!(captured(&[], "t", Duration::from_secs(1))["ok"] == false);
    }

    #[test]
    fn the_options_are_checked() {
        let parse = |words: &[&str]| options(&words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>());
        assert_eq!(parse(&[]).unwrap(), Options::default());
        assert_eq!(parse(&["--ascii", "--no-mouse"]).unwrap(), Options { ascii: true, no_mouse: true, help: false });
        assert!(parse(&["--help"]).unwrap().help);
        assert!(parse(&["--nope"]).is_err());
        assert_eq!(base64(b"Piri!"), "UGlyaSE=");
    }
}
