use std::time::Instant;

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;
use crate::tui::app::App;
use crate::tui::ctx::{Output, Request};
use crate::tui::screens;

fn plugin() -> Value {
    json!({"id": "tunnel", "name": "Tunnel\u{1b}[31m", "publisher": "acme", "version": "1.2.0", "description": "Opens tunnels", "on": true, "state": "ready", "error": "",
        "runs": "wasm", "signed": true, "digest": "abc", "sites": ["api.example.com"],
        "perms": ["See your containers", "Reach api.example.com", "Warning: can combine local container/secret data with outbound access (api.example.com)"],
        "settings": [
            {"key": "token", "label": "API token", "type": "secret", "value": "", "set": true, "help": "From your account", "link": "https://example.com/token", "when": {}},
            {"key": "region", "label": "Region", "type": "choice", "choices": ["eu", "us"], "value": "eu", "when": {}},
            {"key": "debug", "label": "Debug", "type": "switch", "value": false, "when": {}},
            {"key": "usonly", "label": "US only", "type": "text", "value": "", "when": {"region": "us"}},
        ],
        "shares": {"web": {"label": "web", "url": "https://web.example.net"}}, "containers": []})
}

fn loaded() -> Plugins {
    let mut s = Plugins::default();
    s.on_event("plugins", &json!({"plugins": [plugin()]}), &mut Ctx::default());
    s
}

fn press(s: &mut Plugins, code: KeyCode) -> Ctx {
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

fn text(buf: &Buffer) -> String {
    (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_owned()).collect::<Vec<_>>().join("\n")
}

fn draw(s: &mut Plugins, w: u16, h: u16) -> String {
    let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
    s.render(Rect::new(0, 0, w, h), &mut buf, &Theme::default(), true);
    text(&buf)
}

fn confirm_body(ctx: &Ctx) -> (String, Vec<String>) {
    let [Request::Confirm { tag, body, .. }] = &ctx.requests[..] else { panic!("{:?}", ctx.requests) };
    (tag.clone(), body.clone())
}

#[test]
fn a_plugin_shows_its_state_and_permissions_without_escapes() {
    let mut s = loaded();
    assert_eq!(s.count(), Some(1));
    let shown = draw(&mut s, 103, 33);
    assert!(shown.contains("Tunnel?[31m") && shown.contains("Permissions") && shown.contains("Warning"), "{shown}");
    assert!(shown.contains("https://web.example.net"), "{shown}");
    assert!(!shown.contains("US only") && !shown.contains('\u{1b}'), "{shown}");
    let narrow = draw(&mut s, 63, 22);
    assert!(narrow.contains("1.2.0"), "{narrow}");
    press(&mut s, KeyCode::Enter);
    assert!(draw(&mut s, 63, 22).contains("Permissions"));
}

#[test]
fn entering_lists_and_never_asks_the_directory() {
    let mut s = Plugins::default();
    let mut ctx = Ctx::default();
    s.enter(&mut ctx);
    for _ in 0..10 {
        s.tick(&mut ctx);
    }
    assert!(!format!("{:?}", ctx.output).contains("catalog"));
    let ctx = press(&mut s, KeyCode::Char('2'));
    assert_eq!(ctx.output, [Output::Api { method: "GET", path: "/kiri/plugins/catalog".into(), body: None, tag: "plugins:catalog".into() }]);
    assert!(press(&mut s, KeyCode::Char('2')).output.is_empty(), "asked already");
}

#[test]
fn on_off_and_remove() {
    let mut s = loaded();
    assert_eq!(press(&mut s, KeyCode::Char('o')).output, [Output::Api { method: "POST", path: "/kiri/plugins/tunnel/off".into(), body: None, tag: "plugins:off".into() }]);
    let ctx = press(&mut s, KeyCode::Char('d'));
    assert!(ctx.output.is_empty());
    assert_eq!(confirm_body(&ctx).0, "remove");
    let mut ctx = Ctx::default();
    s.on_confirm("remove", &mut ctx);
    assert_eq!(ctx.output, [Output::Api { method: "DELETE", path: "/kiri/plugins/tunnel".into(), body: None, tag: "plugins:remove".into() }]);
}

#[test]
fn an_install_needs_a_yes_to_its_permissions() {
    let mut s = loaded();
    press(&mut s, KeyCode::Char('2'));
    let catalog = json!({"tag": "plugins:catalog", "ok": true, "body": {"plugins": [{"id": "scanner", "name": "Scanner", "version": "1.0.0", "publisher": "acme", "verified": true, "perms": []}]}});
    s.on_event("tui-api", &catalog, &mut Ctx::default());
    assert!(draw(&mut s, 103, 33).contains("Scanner"));
    let ctx = press(&mut s, KeyCode::Enter);
    assert_eq!(sent(&ctx), [json!({"cmd": "plugin", "action": "prompt", "id": "scanner", "value": {"id": "scanner", "req": "1"}})]);
    assert!(press(&mut s, KeyCode::Char('a')).requests.is_empty(), "nothing to agree to yet");

    let manifest = json!({"id": "scanner", "name": "Scanner", "version": "1.0.0", "publisher": "acme", "signed": true, "digest": "d1", "perms": ["Scan your images", "Warning: networked"]});
    let mut ctx = Ctx::default();
    s.on_event("plugin-prompt", &json!({"req": "9", "plugin": manifest}), &mut ctx);
    assert!(s.adding.as_ref().unwrap().plugin.is_none(), "another request's answer");
    s.on_event("plugin-prompt", &json!({"req": "1", "plugin": manifest, "id": "scanner"}), &mut ctx);
    assert!(ctx.requests.is_empty() && ctx.output.is_empty(), "an answer never asks or installs by itself");

    let ctx = press(&mut s, KeyCode::Char('a'));
    assert!(ctx.output.is_empty());
    let (tag, body) = confirm_body(&ctx);
    assert_eq!(tag, "install");
    assert!(body[2].contains("Warning") && body.iter().any(|l| l.contains("Scan your images")), "{body:?}");
    let mut ctx = Ctx::default();
    s.on_confirm("install", &mut ctx);
    assert_eq!(sent(&ctx), [json!({"cmd": "plugin", "action": "install", "id": "scanner", "value": {"id": "scanner", "sha256": "d1"}})]);
    s.on_event("plugin-install", &json!({"error": "digest mismatch"}), &mut Ctx::default());
    assert!(draw(&mut s, 63, 22).contains("digest mismatch"));
}

#[test]
fn a_folder_is_added_by_its_full_path() {
    let mut s = loaded();
    let ctx = press(&mut s, KeyCode::Char('i'));
    assert!(matches!(&ctx.requests[..], [Request::Prompt { tag, .. }] if tag == "add"));
    let mut ctx = Ctx::default();
    s.on_prompt("add", vec!["relative".into()], &mut ctx);
    assert!(ctx.output.is_empty());
    s.on_prompt("add", vec!["/srv/plugin".into()], &mut ctx);
    assert_eq!(sent(&ctx), [json!({"cmd": "plugin", "action": "prompt", "id": "", "value": {"path": "/srv/plugin", "req": "1"}})]);
}

#[test]
fn settings_are_changed_one_at_a_time_and_secrets_stay_hidden() {
    let mut s = loaded();
    press(&mut s, KeyCode::Char('c'));
    let shown = draw(&mut s, 63, 22);
    assert!(shown.contains("API token") && shown.contains("set"), "{shown}");
    let ctx = press(&mut s, KeyCode::Enter);
    let [Request::Prompt { fields, .. }] = &ctx.requests[..] else { panic!() };
    assert!(fields[0].secret && fields[0].value.is_empty());
    let mut ctx = Ctx::default();
    s.on_prompt("setting", vec![String::new()], &mut ctx);
    assert!(ctx.output.is_empty(), "empty keeps the secret");
    let ctx = press(&mut s, KeyCode::Char('x'));
    assert!(ctx.output.is_empty());
    assert_eq!(confirm_body(&ctx).0, "clear");
    let mut ctx = Ctx::default();
    s.on_confirm("clear", &mut ctx);
    assert_eq!(sent(&ctx), [json!({"cmd": "plugin", "action": "set", "id": "tunnel", "value": {"token": ""}})]);

    press(&mut s, KeyCode::Down);
    press(&mut s, KeyCode::Down);
    assert_eq!(sent(&press(&mut s, KeyCode::Enter)), [json!({"cmd": "plugin", "action": "set", "id": "tunnel", "value": {"debug": true}})]);
    s.on_event("plugin-settings-error", &json!({"id": "tunnel", "errors": {"debug": "not now\u{7}"}}), &mut Ctx::default());
    assert!(draw(&mut s, 63, 22).contains("not now?"));
}

#[test]
fn activity_is_asked_and_only_the_answer_wanted_is_taken() {
    let mut s = loaded();
    let ctx = press(&mut s, KeyCode::Char('A'));
    assert_eq!(sent(&ctx), [json!({"cmd": "plugin", "action": "activity", "id": "tunnel", "value": {"filter": "all", "offset": 0, "limit": 200, "seq": 1}})]);
    let lines = json!([{"at": 0, "id": "tunnel", "kind": "http.fetch", "ok": false, "ms": 12, "text": "GET /x\u{1b}[2J"}]);
    s.on_event("plugin-activity", &json!({"seq": 7, "total": 1, "lines": lines}), &mut Ctx::default());
    assert!(draw(&mut s, 63, 22).contains("Loading"));
    s.on_event("plugin-activity", &json!({"seq": 1, "total": 1, "lines": lines}), &mut Ctx::default());
    let shown = draw(&mut s, 103, 33);
    assert!(shown.contains("GET /x?[2J") && !shown.contains('\u{1b}'), "{shown}");
    assert_eq!(sent(&press(&mut s, KeyCode::Char('f')))[0]["value"]["filter"], "http");
}

#[test]
fn loading_empty_and_failed_say_so() {
    let mut s = Plugins::default();
    assert!(draw(&mut s, 63, 22).contains("Waiting for the engine"));
    s.on_event("tui-api", &json!({"tag": "plugins:list", "ok": false, "error": "no such endpoint: update the engine"}), &mut Ctx::default());
    assert!(draw(&mut s, 63, 22).contains("update the engine"));
    s.on_event("tui-api", &json!({"tag": "plugins:list", "ok": true, "body": {"plugins": []}}), &mut Ctx::default());
    let shown = draw(&mut s, 63, 22);
    assert!(shown.contains("No plugins") && !shown.contains("update the engine"), "{shown}");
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
    app.show(screens::registry().iter().position(|(_, s)| s.id() == "plugins").unwrap());
    app.tick(Instant::now());
    let mut other = plugin();
    other["id"] = json!("grype");
    other["name"] = json!("Grype");
    other["on"] = json!(false);
    let mut first = plugin();
    first["name"] = json!("Tunnel");
    app.event(json!({"type": "plugins", "plugins": [first, other]}));
    let mut terminal = Terminal::new(TestBackend::new(120, 35)).unwrap();
    terminal.draw(|f| app.render(f.area(), f.buffer_mut())).unwrap();
    std::fs::write(std::path::Path::new(&dir).join("plugins-120x35.txt"), text(terminal.backend().buffer()) + "\n").unwrap();
}
