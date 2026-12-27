use std::time::Instant;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;

use super::*;
use crate::tui::app::App;
use crate::tui::ctx::{External, Output, Request};
use crate::tui::screens;

fn lists() -> Value {
    let machine = |id: &str, name: &str, image: &str, state: &str, status: &str| json!({"Id": id, "Names": [format!("/machine-{name}")], "Image": image, "State": state, "Status": status, "Labels": {"dev.kiri.machine": name}});
    json!({"type": "lists", "containers": [
        machine("m1", "dev", "ubuntu:24.04", "running", "Up 2 hours"),
        machine("m2", "old\u{1b}[2J", "alpine:3.22", "exited", "Exited (0) 3 days ago"),
        {"Id": "c1", "Names": ["/web"], "Image": "nginx", "State": "running", "Status": "Up", "Labels": {}},
    ], "images": [], "volumes": [], "networks": []})
}

fn loaded() -> Machines {
    let mut s = Machines::default();
    s.on_event("lists", &lists(), &mut Ctx::default());
    s
}

fn press(s: &mut Machines, code: KeyCode) -> Ctx {
    let mut ctx = Ctx::default();
    s.on_key(KeyEvent::from(code), &mut ctx);
    ctx
}

fn text(buf: &Buffer) -> String {
    (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_owned()).collect::<Vec<_>>().join("\n")
}

fn draw(s: &mut Machines, w: u16, h: u16) -> String {
    let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
    s.render(Rect::new(0, 0, w, h), &mut buf, &Theme::default(), true);
    text(&buf)
}

#[test]
fn only_machines_are_listed_and_their_names_are_cleaned() {
    let mut s = loaded();
    assert_eq!(s.count(), Some(2));
    for (w, h) in [(63, 22), (103, 33)] {
        let shown = draw(&mut s, w, h);
        assert!(shown.contains("dev") && shown.contains("old?[2J") && !shown.contains("web"), "{shown}");
        assert!(!shown.contains('\u{1b}'));
        assert!(shown.contains("piri machine shell dev"), "{shown}");
    }
}

#[test]
fn start_and_stop_ask_the_engine_about_those_they_fit() {
    let mut s = loaded();
    assert!(press(&mut s, KeyCode::Char('s')).output.is_empty(), "dev runs already");
    assert_eq!(press(&mut s, KeyCode::Char('S')).output, [Output::Api { method: "POST", path: "/containers/m1/stop".into(), body: None, tag: "machines:stop".into() }]);
    press(&mut s, KeyCode::Down);
    assert_eq!(press(&mut s, KeyCode::Char('s')).output, [Output::Api { method: "POST", path: "/containers/m2/start".into(), body: None, tag: "machines:start".into() }]);
}

#[test]
fn delete_asks_first_and_says_what_is_lost() {
    let mut s = loaded();
    let ctx = press(&mut s, KeyCode::Char('d'));
    assert!(ctx.output.is_empty());
    let [Request::Confirm { tag, body, .. }] = &ctx.requests[..] else { panic!("{:?}", ctx.requests) };
    assert!(tag == "delete" && body.iter().any(|l| l.contains("is lost")), "{body:?}");
    let mut ctx = Ctx::default();
    s.on_confirm("delete", &mut ctx);
    assert_eq!(ctx.output, [Output::Api { method: "DELETE", path: "/containers/m1?force=1&v=1".into(), body: None, tag: "machines:delete".into() }]);
}

#[test]
fn the_form_becomes_piri_machine_create() {
    let form = |a: &str, b: &str, c: &str, d: &str| create_args(&[a.into(), b.into(), c.into(), d.into()]);
    assert_eq!(form("box", "debian", "", "no").unwrap(), ["create", "box", "--distro", "debian"]);
    assert_eq!(form("box", "", "", "").unwrap(), ["create", "box", "--distro", "ubuntu"]);
    assert_eq!(form("box", "debian", "my/image:1", "yes").unwrap(), ["create", "box", "--image", "my/image:1", "--systemd"]);
    for bad in [form("-x", "ubuntu", "", ""), form("", "ubuntu", "", ""), form("a b", "ubuntu", "", ""), form("box", "gentoo", "", ""), form("box", "ubuntu", "--privileged", ""), form("box", "ubuntu", "", "maybe")] {
        assert!(bad.is_err(), "{bad:?}");
    }
    let mut s = loaded();
    let ctx = press(&mut s, KeyCode::Char('n'));
    assert!(matches!(&ctx.requests[..], [Request::Prompt { tag, .. }] if tag == "create"));
    let mut ctx = Ctx::default();
    s.on_prompt("create", vec!["box".into(), "arch".into(), String::new(), "no".into()], &mut ctx);
    let [Output::External(External::Run { argv })] = &ctx.output[..] else { panic!("{:?}", ctx.output) };
    assert_eq!(argv[1..], ["machine", "create", "box", "--distro", "arch"]);
}

#[test]
fn a_shell_is_piri_machine_shell_and_only_for_a_running_one() {
    let mut s = loaded();
    let ctx = press(&mut s, KeyCode::Enter);
    let [Output::External(External::Run { argv })] = &ctx.output[..] else { panic!("{:?}", ctx.output) };
    assert_eq!(argv[1..], ["machine", "shell", "dev"]);
    press(&mut s, KeyCode::Down);
    assert!(press(&mut s, KeyCode::Char('e')).output.is_empty());
}

#[test]
fn empty_loading_and_stopped_engine_say_so() {
    let mut s = Machines::default();
    assert!(draw(&mut s, 63, 22).contains("Waiting for the engine"));
    s.on_event("lists", &json!({"containers": []}), &mut Ctx::default());
    assert!(draw(&mut s, 63, 22).contains("No machines"));
    s.on_event("state", &json!({"state": "stopped"}), &mut Ctx::default());
    assert!(draw(&mut s, 63, 22).contains("The engine is not running"));
}

/// The whole UI with this screen, as text in `PIRI_TUI_SNAPSHOT_DIR`.
#[test]
fn snapshot() {
    let Some(dir) = std::env::var_os("PIRI_TUI_SNAPSHOT_DIR") else { return };
    let mut app = App::new(Theme::default(), screens::registry(), "server1".to_owned());
    app.start();
    app.event(json!({"type": "state", "state": "running"}));
    app.event(json!({"type": "about", "engine": "0.6.5"}));
    app.event(lists());
    app.show(screens::registry().iter().position(|(_, s)| s.id() == "machines").unwrap());
    app.tick(Instant::now());
    let mut terminal = Terminal::new(TestBackend::new(120, 35)).unwrap();
    terminal.draw(|f| app.render(f.area(), f.buffer_mut())).unwrap();
    std::fs::write(std::path::Path::new(&dir).join("machines-120x35.txt"), text(terminal.backend().buffer()) + "\n").unwrap();
}
