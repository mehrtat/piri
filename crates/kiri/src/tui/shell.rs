//! What needs the real terminal: a shell in a container (over the engine's exec
//! API, so no docker CLI is needed), `$EDITOR`, and programs such as `sudo`.

use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use serde_json::json;

use super::tty;
use crate::client;

fn other(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

/// An interactive shell in the running container `id`, until it exits. The
/// terminal must be in raw mode; `out` is where its output goes.
pub fn exec(id: &str, out: &mut File) -> io::Result<()> {
    let term = std::env::var("TERM").unwrap_or_else(|_| "xterm".to_owned());
    let created = client::request(
        "POST",
        &format!("/containers/{id}/exec"),
        Some(&json!({
            "Cmd": ["/bin/sh", "-c", "command -v bash >/dev/null 2>&1 && exec bash || exec sh"],
            "AttachStdin": true, "AttachStdout": true, "AttachStderr": true, "Tty": true,
            "Env": [format!("TERM={term}")],
        })),
    )?;
    if !created.ok() {
        return Err(other(created.error()));
    }
    let exec_id = created.json()["Id"].as_str().unwrap_or_default().to_owned();
    let mut socket = UnixStream::connect(client::socket()?)?;
    let body = r#"{"Detach":false,"Tty":true}"#;
    let request = format!(
        "POST /exec/{exec_id}/start HTTP/1.1\r\nHost: kiri\r\nConnection: Upgrade\r\nUpgrade: tcp\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(request.as_bytes())?;
    // The answer's headers, byte by byte: what follows them is the shell's.
    let mut head = Vec::new();
    let mut byte = [0u8];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 << 10 || socket.read(&mut byte)? == 0 {
            return Err(other("exec: the engine closed the connection"));
        }
        head.push(byte[0]);
    }
    let status = head.split(|&b| b == b' ').nth(1).unwrap_or_default();
    if status != b"101" && status != b"200" {
        return Err(other(format!("exec: HTTP {}", String::from_utf8_lossy(status))));
    }

    let done = Arc::new(AtomicBool::new(false));
    let size = Arc::new(AtomicU32::new(0));
    let resize = |size: &AtomicU32| {
        if let Ok((cols, rows)) = ratatui::crossterm::terminal::size() {
            let now = u32::from(cols) << 16 | u32::from(rows);
            if size.swap(now, Ordering::SeqCst) != now {
                let _ = client::request("POST", &format!("/exec/{exec_id}/resize?h={rows}&w={cols}"), None);
            }
        }
    };
    resize(&size);
    let mut from_shell = socket.try_clone()?;
    let mut to_terminal = out.try_clone()?;
    let finished = done.clone();
    let reader = std::thread::Builder::new().name("kiri-tui-shell".into()).spawn(move || {
        let mut buf = [0u8; 8192];
        while let Ok(n) = from_shell.read(&mut buf) {
            if n == 0 || to_terminal.write_all(&buf[..n]).is_err() {
                break;
            }
            let _ = to_terminal.flush();
        }
        finished.store(true, Ordering::SeqCst);
    })?;
    // Keys are read only while the shell lives, so none is left behind in a
    // thread that would eat the UI's next one.
    let mut buf = [0u8; 4096];
    while !done.load(Ordering::SeqCst) && !tty::signalled() {
        resize(&size);
        let mut poll = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        // SAFETY: one initialised pollfd.
        let ready = unsafe { libc::poll(&mut poll, 1, 100) };
        if ready <= 0 {
            continue;
        }
        // SAFETY: fd 0 is open, and `buf` is writable for its whole length.
        let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 || socket.write_all(&buf[..n as usize]).is_err() {
            break;
        }
    }
    let _ = socket.shutdown(std::net::Shutdown::Both);
    let _ = reader.join();
    Ok(())
}

/// `$VISUAL`, else `$EDITOR`, else vi, on a private copy of `text`; the text it
/// saved.
pub fn edit(text: &str, suffix: &str) -> io::Result<String> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, std::path::PathBuf::from);
    let path = dir.join(format!("piri-tui-{}-{}{suffix}", std::process::id(), COUNT.fetch_add(1, Ordering::SeqCst)));
    let mut file = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&path)?;
    let result = (|| {
        file.write_all(text.as_bytes())?;
        drop(file);
        let status = Command::new("/bin/sh").args(["-c", "exec ${VISUAL:-${EDITOR:-vi}} \"$1\"", "sh"]).arg(&path).status()?;
        if !status.success() {
            return Err(other(format!("the editor ended with {status}")));
        }
        std::fs::read_to_string(&path)
    })();
    let _ = std::fs::remove_file(&path);
    result
}

/// Runs `argv` in the terminal, then waits for Enter so its output can be read.
pub fn run(argv: &[String]) -> io::Result<()> {
    let (program, args) = argv.split_first().ok_or_else(|| other("nothing to run"))?;
    println!("$ {}", argv.join(" "));
    let status = Command::new(program).args(args).status();
    match &status {
        Ok(s) if s.success() => println!("\n[done: press Enter to return]"),
        Ok(s) => println!("\n[{s}: press Enter to return]"),
        Err(e) => println!("\n[could not run {program}: {e}: press Enter to return]"),
    }
    let _ = io::stdin().lock().read_line(&mut String::new());
    status.map(|_| ())
}
