//! The terminal itself: raw mode and the alternate screen, put back on every
//! way out (return, panic, SIGHUP, SIGTERM), and stepped out of for a shell or
//! an editor.
//!
//! While the UI is up, fds 1 and 2 go to a log file: the backend and the
//! programs it starts print, and a stray line would tear the screen. The UI
//! draws through its own copy of the terminal's descriptor.

use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use ratatui::crossterm::event::{DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture};
use ratatui::crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use ratatui::crossterm::{cursor, execute};

/// The terminal's fd 1 and 2 as they were, for restoring from anywhere.
static OUT: AtomicI32 = AtomicI32::new(-1);
static ERR: AtomicI32 = AtomicI32::new(-1);
/// Set while the UI holds the terminal.
static UP: AtomicBool = AtomicBool::new(false);
/// SIGHUP or SIGTERM arrived: end.
static ENDED: AtomicBool = AtomicBool::new(false);
/// SIGINT or SIGQUIT arrived (not from the keyboard: raw mode reads Ctrl-C).
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(signal: libc::c_int) {
    match signal {
        libc::SIGHUP | libc::SIGTERM => ENDED.store(true, Ordering::SeqCst),
        _ => INTERRUPTED.store(true, Ordering::SeqCst),
    }
}

/// Whether a signal asked the program to end.
pub fn signalled() -> bool {
    ENDED.load(Ordering::SeqCst) || INTERRUPTED.load(Ordering::SeqCst)
}

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 { Err(io::Error::last_os_error()) } else { Ok(result) }
}

fn dup(fd: libc::c_int) -> io::Result<OwnedFd> {
    // SAFETY: F_DUPFD_CLOEXEC returns a new descriptor this takes ownership of.
    let new = check(unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) })?;
    // SAFETY: `new` is open and owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(new) })
}

fn point(fd: libc::c_int, at: libc::c_int) {
    // SAFETY: both are open descriptors of this process; a failure leaves `at` as it was.
    unsafe {
        libc::dup2(fd, at);
    }
}

#[derive(Debug)]
pub struct Tty {
    out: OwnedFd,
    err: OwnedFd,
    log: File,
    mouse: bool,
}

impl Tty {
    /// Takes the terminal over. `log` receives what would have been printed.
    pub fn enter(log: File, mouse: bool) -> io::Result<Tty> {
        let tty = Tty { out: dup(1)?, err: dup(2)?, log, mouse };
        OUT.store(tty.out.as_raw_fd(), Ordering::SeqCst);
        ERR.store(tty.err.as_raw_fd(), Ordering::SeqCst);
        for signal in [libc::SIGHUP, libc::SIGTERM, libc::SIGINT, libc::SIGQUIT] {
            // SAFETY: the handler only stores to atomics, which is async-signal-safe.
            unsafe {
                libc::signal(signal, on_signal as extern "C" fn(libc::c_int) as *const () as libc::sighandler_t);
            }
        }
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // Release builds abort on panic: nothing runs after this hook.
            restore();
            before(info);
        }));
        tty.resume()?;
        Ok(tty)
    }

    /// A writer to the terminal, apart from fd 1.
    pub fn writer(&self) -> io::Result<File> {
        Ok(File::from(self.out.try_clone()?))
    }

    /// (Re)takes the screen.
    pub fn resume(&self) -> io::Result<()> {
        point(self.log.as_raw_fd(), 1);
        point(self.log.as_raw_fd(), 2);
        UP.store(true, Ordering::SeqCst);
        enable_raw_mode()?;
        let mut out = self.writer()?;
        execute!(out, EnterAlternateScreen, EnableBracketedPaste, cursor::Hide)?;
        if self.mouse {
            execute!(out, EnableMouseCapture)?;
        }
        out.flush()
    }

    /// Hands the terminal to someone else: the normal screen, fds 1 and 2 back
    /// on it, and cooked mode unless `raw` (for a shell piped through here).
    pub fn suspend(&self, raw: bool) {
        restore();
        if raw {
            let _ = enable_raw_mode();
        }
    }

    /// After a program run in the terminal: its Ctrl-C was not for us.
    pub fn forget_interrupt(&self) {
        INTERRUPTED.store(false, Ordering::SeqCst);
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        restore();
        OUT.store(-1, Ordering::SeqCst);
        ERR.store(-1, Ordering::SeqCst);
    }
}

/// Puts the terminal back as it was. Safe to call twice, and from the panic hook.
pub fn restore() {
    if !UP.swap(false, Ordering::SeqCst) {
        let _ = disable_raw_mode();
        return;
    }
    let (out, err) = (OUT.load(Ordering::SeqCst), ERR.load(Ordering::SeqCst));
    if out < 0 || err < 0 {
        return;
    }
    point(out, 1);
    point(err, 2);
    // The terminal may be gone (SIGHUP): nothing to do about a failed write.
    let mut stdout = io::stdout();
    let _ = execute!(stdout, DisableMouseCapture, DisableBracketedPaste, LeaveAlternateScreen, cursor::Show);
    let _ = stdout.flush();
    let _ = disable_raw_mode();
}

/// Where the UI's own stray output goes: `~/.kiri/logs/tui.log`, private and
/// kept small; `/dev/null` when that cannot be written.
pub fn log_file() -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let open = |path: &std::path::Path| {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let big = std::fs::metadata(path).is_ok_and(|m| m.len() > 1 << 20);
        std::fs::OpenOptions::new().create(true).write(true).append(!big).truncate(big).mode(0o600).open(path)
    };
    match crate::diag::logs_dir().map(|d| open(&d.join("tui.log"))) {
        Some(Ok(file)) => Ok(file),
        _ => std::fs::OpenOptions::new().write(true).open("/dev/null"),
    }
}
