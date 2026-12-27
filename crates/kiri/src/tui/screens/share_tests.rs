use std::time::Instant;

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;
use crate::tui::app::App;
use crate::tui::ctx::{External, Output, Request};
use crate::tui::screens;

fn lists() -> Value {
    let port = |inner: u16, host: u16| json!({"PrivatePort": inner, "PublicPort": host, "Type": "tcp"});
    json!({"type": "lists", "containers": [
        {"Id": "c1", "Names": ["/web\u{1b}[31m"], "Image": "nginx", "State": "exited", "Ports": [port(80, 1)]},
        {"Id": "c2", "Names": ["/shop"], "Image": "nginx:1", "State": "running", "Ports": [port(9000, 9000), port(80, 8080), port(80, 8080)]},
        {"Id": "c3", "Names": ["/db"], "Image": "library/postgres:17", "State": "running", "Ports": [port(5432, 15432)]},
        {"Id": "c4", "Names": ["/quiet"], "Image": "alpine", "State": "running", "Ports": [{"PrivatePort": 80, "Type": "tcp"}]},
    ], "images": [], "volumes": [], "networks": []})
}

fn feed(s: &mut Share, event: Value) -> Ctx {
    let mut ctx = Ctx::default();
    let kind = event["type"].as_str().unwrap().to_owned();
    s.on_event(&kind, &event, &mut ctx);
    ctx
}

fn account(signed_in: bool) -> Value {
    json!({"type": "shareaccount", "signedIn": signed_in, "login": "me\u{7}", "server": "https://edge.example"})
}

fn signed_in() -> Share {
    let mut s = Share::default();
    feed(&mut s, lists());
    feed(&mut s, account(true));
    s
}

fn press(s: &mut Share, code: KeyCode) -> Ctx {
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

fn draw(s: &mut Share, w: u16, h: u16) -> String {
    let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
    s.render(Rect::new(0, 0, w, h), &mut buf, &Theme::default(), true);
    text(&buf)
}

fn confirm(ctx: &Ctx) -> (String, String) {
    let [Request::Confirm { tag, body, .. }] = &ctx.requests[..] else { panic!("{:?}", ctx.requests) };
    (tag.clone(), body.join("\n"))
}

fn form(s: &mut Share, target: &str, name: &str, auth: &str, port: &str) -> Ctx {
    let mut ctx = Ctx::default();
    s.on_prompt("share", vec![target.into(), name.into(), auth.into(), port.into()], &mut ctx);
    ctx
}

fn yes(s: &mut Share, tag: &str) -> Vec<Value> {
    let mut ctx = Ctx::default();
    s.on_confirm(tag, &mut ctx);
    sent(&ctx)
}

#[test]
fn nothing_is_shared_without_the_account_or_the_yes() {
    let mut s = Share::default();
    feed(&mut s, lists());
    feed(&mut s, account(false));
    for key in [KeyCode::Char('n'), KeyCode::Enter] {
        let ctx = press(&mut s, key);
        assert!(ctx.output.is_empty() && ctx.requests.iter().all(|r| matches!(r, Request::Toast(..))), "{ctx:?}");
    }

    let mut s = signed_in();
    // The first row is `db`: rows are by name and stopped ones are left out.
    let ctx = press(&mut s, KeyCode::Enter);
    let [Request::Prompt { tag, fields, .. }] = &ctx.requests[..] else { panic!("{:?}", ctx.requests) };
    assert_eq!((tag.as_str(), fields[0].value.as_str(), fields[3].value.as_str()), ("share", "db", "15432"));
    assert!(fields[2].secret);
    let ctx = form(&mut s, "db", "", "", "15432");
    assert!(ctx.output.is_empty(), "nothing goes out before the answer");
    let (tag, body) = confirm(&ctx);
    assert_eq!(tag, "share");
    assert!(body.starts_with("Container db, host port 15432 (its port 5432) becomes PUBLIC"), "{body}");
    assert!(body.contains("NO PASSWORD"), "{body}");
    assert!(body.contains("WARNING: port 5432"), "{body}");
    assert_eq!(yes(&mut s, "share"), [json!({"cmd": "share", "name": "db", "value": {"name": "", "port": 15432}})]);
    assert!(yes(&mut s, "share").is_empty(), "one yes, one share");
}

#[test]
fn the_form_takes_containers_ports_and_addresses() {
    let mut s = signed_in();
    let ctx = form(&mut s, "shop", "my-shop", "me:secret", "");
    let (_, body) = confirm(&ctx);
    assert!(body.contains("host port 8080") && !body.contains("NO PASSWORD") && !body.contains("WARNING"), "{body}");
    assert_eq!(yes(&mut s, "share"), [json!({"cmd": "share", "name": "shop", "value": {"name": "my-shop", "port": 8080, "auth": "me:secret"}})]);

    for (target, warned) in [("3000", false), ("6379", true), ("10.0.0.5:27017", true), ("localhost:15432", true), ("15432", true)] {
        let ctx = form(&mut s, target, "", "", "9999");
        let (_, body) = confirm(&ctx);
        assert_eq!(body.contains("WARNING"), warned, "{target}: {body}");
        assert_eq!(yes(&mut s, "share"), [json!({"cmd": "share", "name": target, "value": {"name": ""}})]);
    }
    for bad in [form(&mut s, "nothing", "", "", ""), form(&mut s, "shop", "", "user:", ""), form(&mut s, "shop", "a.b", "", ""), form(&mut s, "shop", "", "", "1234"), form(&mut s, "0", "", "", "")] {
        assert!(bad.output.is_empty() && matches!(&bad.requests[..], [Request::Toast(..)]), "{bad:?}");
    }
}

#[test]
fn a_link_shows_its_address_and_hides_the_password() {
    let mut s = signed_in();
    form(&mut s, "shop", "", "hunter2", "");
    yes(&mut s, "share");
    feed(&mut s, json!({"type": "share", "id": 3, "source": "shop", "target": "localhost:8080", "name": null, "state": "connecting", "protected": true}));
    feed(&mut s, json!({"type": "share", "id": 3, "state": "live", "url": "https://a.example.net", "warning": false, "domains": ["https://my.example.org"]}));
    feed(&mut s, json!({"type": "share", "id": 3, "request": {"method": "GET", "path": "/x\u{1b}[2J", "status": 200, "ms": 4, "in": 10, "out": 2048}}));
    assert_eq!(s.count(), Some(1));
    for (w, h) in [(63, 22), (103, 33)] {
        let shown = draw(&mut s, w, h);
        assert!(shown.contains("a.example.net") && shown.contains("Signed in as me?"), "{shown}");
        assert!(!shown.contains("hunter2") && !shown.contains('\u{1b}'), "{shown}");
    }
    let shown = draw(&mut s, 103, 33);
    assert!(shown.contains("GET /x?[2J") && shown.contains("my.example.org"), "{shown}");
    press(&mut s, KeyCode::Char('x'));
    assert!(draw(&mut s, 103, 33).contains("hunter2"));
    assert_eq!(press(&mut s, KeyCode::Char('Y')).output, [Output::Copy("hunter2".into())]);
    assert_eq!(press(&mut s, KeyCode::Char('u')).output, [Output::Copy("https://a.example.net".into())]);

    let ctx = press(&mut s, KeyCode::Char('d'));
    assert!(ctx.output.is_empty(), "nothing closes before the answer");
    let (tag, body) = confirm(&ctx);
    assert_eq!(body, "Close https://a.example.net?\nVisitors lose it at once.");
    assert_eq!(yes(&mut s, &tag), [json!({"cmd": "unshare", "id": "3"})]);
    feed(&mut s, json!({"type": "share", "id": 3, "state": "ended", "reason": "stopped", "error": false}));
    assert_eq!(s.count(), None);
    assert!(s.links.is_empty() && s.codes.is_empty());
}

#[test]
fn a_password_is_set_at_once_and_removed_only_after_a_yes() {
    let mut s = signed_in();
    feed(&mut s, json!({"type": "shares", "shares": [{"id": 5, "source": "3000", "target": "localhost:3000", "url": "https://b.example.net", "state": "live", "protected": true}], "served": {}}));
    press(&mut s, KeyCode::Home);
    let ctx = press(&mut s, KeyCode::Char('p'));
    assert!(matches!(&ctx.requests[..], [Request::Prompt { tag, fields, .. }] if tag == "lock" && fields[0].secret));
    let mut ctx = Ctx::default();
    s.on_prompt("lock", vec!["next".into()], &mut ctx);
    assert_eq!(sent(&ctx), [json!({"cmd": "sharelock", "id": "5", "value": "next"})]);
    feed(&mut s, json!({"type": "share", "id": 5, "protected": true}));
    assert_eq!(s.codes[&5], "next");

    press(&mut s, KeyCode::Char('p'));
    let mut ctx = Ctx::default();
    s.on_prompt("lock", vec![String::new()], &mut ctx);
    assert!(ctx.output.is_empty());
    let (tag, body) = confirm(&ctx);
    assert!(tag == "unlock" && body.contains("Anyone with the link"), "{body}");
    assert_eq!(yes(&mut s, "unlock"), [json!({"cmd": "sharelock", "id": "5", "value": null})]);
}

#[test]
fn signing_in_shows_the_address_and_code_to_copy() {
    let mut s = Share::default();
    feed(&mut s, account(false));
    assert_eq!(sent(&press(&mut s, KeyCode::Char('i'))), [json!({"cmd": "sharelogin"})]);
    feed(&mut s, json!({"type": "sharelogin", "code": "AB-12", "uri": "https://github.com/login/device"}));
    let shown = draw(&mut s, 63, 22);
    assert!(shown.contains("AB-12") && shown.contains("github.com/login/device"), "{shown}");
    assert_eq!(press(&mut s, KeyCode::Char('c')).output, [Output::Copy("AB-12".into())]);
    assert_eq!(press(&mut s, KeyCode::Char('u')).output, [Output::Copy("https://github.com/login/device".into())]);
    assert_eq!(sent(&press(&mut s, KeyCode::Esc)), [json!({"cmd": "sharecancel"})]);
    feed(&mut s, json!({"type": "sharelogin", "error": "cancelled"}));
    assert!(!draw(&mut s, 63, 22).contains("cancelled"));
    press(&mut s, KeyCode::Char('i'));
    feed(&mut s, json!({"type": "sharelogin", "error": "expired"}));
    assert!(draw(&mut s, 63, 22).contains("Sign-in failed: expired"));
}

#[test]
fn stop_all_and_sign_out_name_what_closes_and_leave_other_computers() {
    let mut s = signed_in();
    feed(&mut s, json!({"type": "shares", "shares": [{"id": 1, "source": "3000", "url": "https://own.example.net", "state": "live"}], "served": {}}));
    feed(&mut s, json!({"type": "sharetunnels", "limit": 3, "items": [
        {"name": "own", "url": "https://own.example.net", "mine": true, "where": "here"},
        {"name": "cli", "label": "cli", "url": "https://cli.example.net", "program": "kiri share", "mine": false, "where": "here", "started": 0},
        {"name": "far", "label": "far", "url": "https://far.example.net", "host": "laptop", "mine": false, "where": "external", "started": 0},
    ]}));
    let shown = draw(&mut s, 103, 33);
    assert!(shown.contains("cli.example.net") && shown.contains("Other computers"), "{shown}");
    let ctx = press(&mut s, KeyCode::Char('D'));
    assert!(ctx.output.is_empty());
    let (tag, body) = confirm(&ctx);
    assert!(tag == "stop" && body.contains("own.example") && body.contains("cli.example") && !body.contains("far.example"), "{body}");
    assert_eq!(yes(&mut s, "stop"), [json!({"cmd": "unshare", "id": "1"}), json!({"cmd": "sharestop", "name": "cli"})]);

    // Another computer's link: named, asked about, then stopped.
    press(&mut s, KeyCode::Home);
    press(&mut s, KeyCode::Down);
    press(&mut s, KeyCode::Down);
    let (_, body) = confirm(&press(&mut s, KeyCode::Char('d')));
    assert!(body.contains("far.example") && body.contains("laptop"), "{body}");
    assert_eq!(yes(&mut s, "stop"), [json!({"cmd": "sharestop", "name": "far"})]);

    let ctx = press(&mut s, KeyCode::Char('o'));
    assert!(ctx.output.is_empty());
    assert!(confirm(&ctx).1.contains("own.example"));
    assert_eq!(yes(&mut s, "signout"), [json!({"cmd": "sharelogout"})]);
}

#[test]
fn entering_asks_for_the_list_and_the_account_only_when_signed_in() {
    let mut s = Share::default();
    let mut ctx = Ctx::default();
    s.enter(&mut ctx);
    for _ in 0..30 {
        s.tick(&mut ctx);
    }
    assert_eq!(sent(&ctx), [json!({"cmd": "shares"})]);
    let ctx = feed(&mut s, account(true));
    assert_eq!(sent(&ctx), [json!({"cmd": "shareusage"}), json!({"cmd": "sharetunnels"})]);
    let ctx = press(&mut s, KeyCode::Char('N'));
    let [Output::External(External::Run { argv })] = &ctx.output[..] else { panic!("{:?}", ctx.output) };
    assert_eq!(argv[1..], ["share", "names"]);
}

#[test]
fn a_stopped_engine_leaves_ports_to_share() {
    let mut s = signed_in();
    feed(&mut s, json!({"type": "state", "state": "stopped"}));
    let shown = draw(&mut s, 103, 33);
    assert!(shown.contains("The engine is not running") && !shown.contains("shop"), "{shown}");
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
    app.show(screens::registry().iter().position(|(_, s)| s.id() == "share").unwrap());
    app.tick(Instant::now());
    app.event(json!({"type": "shareaccount", "signedIn": true, "login": "octocat"}));
    app.event(json!({"type": "shareusage", "login": "octocat", "used": 120_000_000, "cap": 1_000_000_000, "tunnels": 3}));
    app.event(json!({"type": "shares", "shares": [{"id": 1, "source": "shop", "target": "localhost:8080", "url": "https://shop-octocat.example.net", "state": "live", "protected": false, "requests": 12, "in": 2048, "out": 81920}], "served": {}}));
    app.event(json!({"type": "sharetunnels", "limit": 3, "items": [{"name": "api", "label": "api", "url": "https://api-octocat.example.net", "host": "laptop", "program": "kiri share", "target": "localhost:4000", "mine": false, "where": "external", "started": 0}]}));
    let mut terminal = Terminal::new(TestBackend::new(120, 35)).unwrap();
    terminal.draw(|f| app.render(f.area(), f.buffer_mut())).unwrap();
    std::fs::write(std::path::Path::new(&dir).join("share-120x35.txt"), text(terminal.backend().buffer()) + "\n").unwrap();
}
