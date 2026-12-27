use std::time::Instant;

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;
use crate::tui::app::App;
use crate::tui::ctx::{External, Output, Request};
use crate::tui::screens;

fn press(s: &mut Gpu, code: KeyCode) -> Ctx {
    let mut ctx = Ctx::default();
    s.on_key(KeyEvent::from(code), &mut ctx);
    ctx
}

fn sent(ctx: &Ctx) -> Vec<Value> {
    ctx.output
        .iter()
        .filter_map(|o| match o {
            Output::Send(s) => Some(serde_json::from_str(s).unwrap()),
            _ => None,
        })
        .collect()
}

fn report() -> Value {
    json!({"type": "gpu", "backend": "linux-cdi", "enabled": true, "ready": false, "devices": [], "detected_hardware": ["NVIDIA\u{1b}[31m RTX 4090"],
        "cdi_specs": [], "cdi_dirs": ["/etc/cdi"], "cdi_dirs_env": null,
        "hint": "Host GPU detected without a CDI spec; run `sudo kiri gpu setup` to generate a hook-free CDI spec"})
}

fn with(report: Value) -> Gpu {
    let mut s = Gpu::default();
    s.on_event("gpu", &report, &mut Ctx::default());
    s
}

fn draw(s: &mut Gpu, w: u16, h: u16) -> String {
    let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
    s.render(Rect::new(0, 0, w, h), &mut buf, &Theme::default(), true);
    text(&buf)
}

fn text(buf: &Buffer) -> String {
    (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_owned()).collect::<Vec<_>>().join("\n")
}

#[test]
fn the_report_names_what_is_missing_and_how_to_fix_it() {
    let mut s = with(report());
    let shown = draw(&mut s, 103, 33);
    assert!(shown.contains("Enabled, but not ready"), "{shown}");
    assert!(shown.contains("sudo piri gpu setup"), "{shown}");
    assert!(!shown.contains("kiri"), "{shown}");
    assert!(!shown.contains('\u{1b}'));
    assert!(draw(&mut s, 63, 22).contains("RTX 4090"));
}

#[test]
fn each_key_sends_its_command() {
    let mut s = with(report());
    let ctx = press(&mut s, KeyCode::Char('e'));
    assert_eq!(sent(&ctx), [json!({"cmd": "setgpu", "value": {"enabled": false}})]);
    assert!(press(&mut s, KeyCode::Char('e')).output.is_empty(), "a change is on its way");
    s.on_event("gpu", &json!({"enabled": false, "saved": true}), &mut Ctx::default());
    assert_eq!(sent(&press(&mut s, KeyCode::Char('e'))), [json!({"cmd": "setgpu", "value": {"enabled": true}})]);

    let mut s = with(report());
    assert_eq!(sent(&press(&mut s, KeyCode::Char('t'))), [json!({"cmd": "gputest"})]);
    assert_eq!(sent(&press(&mut s, KeyCode::Char('D'))), [json!({"cmd": "gpudetect"})]);
    assert_eq!(sent(&press(&mut s, KeyCode::Char('r'))), [json!({"cmd": "gpu"})]);
    let ctx = press(&mut s, KeyCode::Char('y'));
    assert_eq!(ctx.output, [Output::Copy("sudo piri gpu setup".into())]);
}

#[test]
fn the_setup_runs_only_after_a_yes() {
    let mut s = with(report());
    let ctx = press(&mut s, KeyCode::Char('s'));
    assert!(ctx.output.is_empty(), "nothing runs before the answer");
    assert!(matches!(&ctx.requests[..], [Request::Confirm { tag, .. }] if tag == "setup"));
    let mut ctx = Ctx::default();
    s.on_confirm("setup", &mut ctx);
    let [Output::External(External::Run { argv })] = &ctx.output[..] else { panic!("{:?}", ctx.output) };
    assert_eq!((argv[0].as_str(), &argv[2..]), ("sudo", &["gpu".to_owned(), "setup".to_owned()][..]));
}

#[test]
fn results_and_errors_are_shown_in_full() {
    let mut s = with(report());
    s.on_event("gputest", &json!({"ok": false, "error": "no device\u{7} found"}), &mut Ctx::default());
    s.on_event("gpudetect", &json!({"servers": [{"name": "ollama", "url": "http://127.0.0.1:11434", "models": ["llama3\u{1b}]0;x\u{7}"]}]}), &mut Ctx::default());
    let shown = draw(&mut s, 103, 33);
    assert!(shown.contains("no device? found"), "{shown}");
    assert!(shown.contains("http://host.docker.internal:11434"), "{shown}");
    assert!(!shown.contains('\u{1b}') && !shown.contains('\u{7}'), "{shown}");
    assert_eq!(press(&mut s, KeyCode::Char('1')).output, [Output::Copy("http://host.docker.internal:11434".into())]);

    let mut s = with(json!({"error": "GET /kiri/gpu: connection refused"}));
    assert!(draw(&mut s, 63, 22).contains("connection refused"));
    s.on_event("state", &json!({"state": "stopped"}), &mut Ctx::default());
    assert!(draw(&mut s, 63, 22).contains("The engine is not running"));
}

#[test]
fn it_is_loading_until_the_first_answer() {
    let mut s = Gpu::default();
    assert!(draw(&mut s, 63, 22).contains("Reading the GPU settings"));
    let mut ctx = Ctx::default();
    s.enter(&mut ctx);
    assert_eq!(sent(&ctx), [json!({"cmd": "gpu"})]);
}

/// The whole UI with this screen, as text in `PIRI_TUI_SNAPSHOT_DIR`.
#[test]
fn snapshot() {
    let Some(dir) = std::env::var_os("PIRI_TUI_SNAPSHOT_DIR") else { return };
    let mut app = App::new(Theme::default(), screens::registry(), "server1".to_owned());
    app.start();
    app.event(json!({"type": "state", "state": "running"}));
    app.event(json!({"type": "about", "engine": "0.6.5"}));
    app.show(screens::registry().iter().position(|(_, s)| s.id() == "gpu").unwrap());
    app.tick(Instant::now());
    app.event(report());
    app.event(json!({"type": "gpudetect", "servers": [{"name": "Ollama", "url": "http://127.0.0.1:11434", "models": ["llama3.2", "qwen3"]}]}));
    let mut terminal = Terminal::new(TestBackend::new(120, 35)).unwrap();
    terminal.draw(|f| app.render(f.area(), f.buffer_mut())).unwrap();
    std::fs::write(std::path::Path::new(&dir).join("gpu-120x35.txt"), text(terminal.backend().buffer()) + "\n").unwrap();
}
