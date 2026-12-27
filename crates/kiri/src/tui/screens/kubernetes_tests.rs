use std::time::Instant;

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;
use crate::tui::app::App;
use crate::tui::ctx::{Output, Request};
use crate::tui::screens;

fn cluster() -> Value {
    let pod = |ns: &str, name: &str, status: &str, owner: &str, port: u16| {
        json!({"ns": ns, "name": name, "status": status, "phase": status, "ready": "1/1", "allReady": status == "Running", "restarts": 2, "created": "2026-01-01T00:00:00Z",
            "ip": "10.42.0.7", "node": "kiri", "owner": owner, "labels": {"app": name},
            "containers": [{"name": "main", "image": "nginx:1", "ready": true, "restarts": 2, "state": "running", "ports": [{"containerPort": port, "name": "", "protocol": "TCP"}]},
                {"name": "side", "image": "busybox", "ready": true, "restarts": 0, "state": "running", "ports": []}]})
    };
    let service = |ns: &str, name: &str, kind: &str, ip: &str, port: u16| {
        json!({"ns": ns, "name": name, "type": kind, "clusterIP": ip, "ports": [{"port": port, "targetPort": port, "protocol": "TCP", "name": ""}], "ingress": [], "selector": {"app": name}, "created": "2026-01-01T00:00:00Z"})
    };
    json!({"type": "k8s", "state": "running", "ready": true, "starting": false, "error": "", "op": null, "context": "kiri", "port": 6443,
        "config": {"lan": false, "tls_san": ["a.example"]}, "manifests_dir": "/home/u/.kiri/k8s",
        "pods": [pod("kube-system", "dns", "Running", "ReplicaSet/dns", 53), pod("default", "web\u{1b}[31m", "Running", "ReplicaSet/web-1", 80), pod("default", "alone", "Pending", "", 80)],
        "services": [service("default", "kubernetes", "ClusterIP", "10.43.0.1", 443), service("default", "web", "LoadBalancer", "10.43.0.9", 80), service("default", "db", "ClusterIP", "10.43.0.8", 5432),
            service("default", "heads", "ClusterIP", "None", 80)]})
}

fn loaded() -> Kubernetes {
    let mut s = Kubernetes::default();
    feed(&mut s, cluster());
    feed(&mut s, json!({"type": "shareaccount", "signedIn": true}));
    s
}

fn feed(s: &mut Kubernetes, event: Value) -> Ctx {
    let mut ctx = Ctx::default();
    let kind = event["type"].as_str().unwrap().to_owned();
    s.on_event(&kind, &event, &mut ctx);
    ctx
}

fn press(s: &mut Kubernetes, code: KeyCode) -> Ctx {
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

fn draw(s: &mut Kubernetes, w: u16, h: u16) -> String {
    let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
    s.render(Rect::new(0, 0, w, h), &mut buf, &Theme::default(), true);
    text(&buf)
}

fn confirm(ctx: &Ctx) -> (String, String) {
    let [Request::Confirm { tag, body, .. }] = &ctx.requests[..] else { panic!("{:?}", ctx.requests) };
    (tag.clone(), body.join("\n"))
}

fn yes(s: &mut Kubernetes, tag: &str) -> Vec<Value> {
    let mut ctx = Ctx::default();
    s.on_confirm(tag, &mut ctx);
    sent(&ctx)
}

/// Puts the cursor on the row with this id.
fn on(s: &mut Kubernetes, id: &str) {
    let table = if s.tab == SERVICES { &mut s.services } else { &mut s.pods };
    let at = table.visible_ids().iter().position(|v| *v == id).unwrap();
    table.key(KeyEvent::from(KeyCode::Home));
    for _ in 0..at {
        table.key(KeyEvent::from(KeyCode::Down));
    }
}

#[test]
fn pods_are_grouped_by_namespace_with_the_system_last() {
    let mut s = loaded();
    assert_eq!(s.pods.visible_ids(), ["default/alone", "default/web\u{1b}[31m", "kube-system/dns"]);
    for (w, h) in [(63, 22), (103, 33)] {
        let shown = draw(&mut s, w, h);
        assert!(shown.contains("web?[31m") && shown.contains("Pending") && shown.contains("kube-system"), "{shown}");
        assert!(!shown.contains('\u{1b}'));
    }
    press(&mut s, KeyCode::Char('2'));
    let shown = draw(&mut s, 103, 33);
    assert!(shown.contains("LoadBalancer") && shown.contains("10.43.0.9"), "{shown}");
}

#[test]
fn entering_lists_and_polls() {
    let mut s = Kubernetes::default();
    assert!(draw(&mut s, 63, 22).contains("Reading the cluster"));
    let mut ctx = Ctx::default();
    s.enter(&mut ctx);
    for _ in 0..3 {
        s.tick(&mut ctx);
    }
    assert_eq!(sent(&ctx), [json!({"cmd": "k8s", "action": "list"}), json!({"cmd": "shares"}), json!({"cmd": "k8s", "action": "list"})]);
}

#[test]
fn the_cluster_starts_at_once_and_stops_or_goes_after_a_yes() {
    let mut s = Kubernetes::default();
    let mut stopped = cluster();
    stopped["state"] = json!("exited");
    stopped["pods"] = json!([]);
    feed(&mut s, stopped);
    assert!(draw(&mut s, 63, 22).contains("The cluster is stopped"));
    assert_eq!(sent(&press(&mut s, KeyCode::Char('s'))), [json!({"cmd": "k8s", "action": "start"})]);

    let mut s = loaded();
    for (key, action) in [(KeyCode::Char('S'), "stop"), (KeyCode::Char('X'), "deletecluster")] {
        let ctx = press(&mut s, key);
        assert!(ctx.output.is_empty());
        let (tag, body) = confirm(&ctx);
        assert_eq!(tag, action);
        assert!(action != "deletecluster" || body.contains("volumes") && body.contains("kiri"), "{body}");
        assert_eq!(yes(&mut s, &tag), [json!({"cmd": "k8s", "action": action})]);
    }
    feed(&mut s, json!({"type": "k8sop", "op": "start", "state": "error", "error": "k3s: no space\u{7} left"}));
    press(&mut s, KeyCode::Char('3'));
    assert!(draw(&mut s, 103, 33).contains("k3s: no space? left"));
}

#[test]
fn deleting_a_pod_says_what_happens_next() {
    let mut s = loaded();
    on(&mut s, "default/alone");
    let ctx = press(&mut s, KeyCode::Char('d'));
    assert!(ctx.output.is_empty());
    let (tag, body) = confirm(&ctx);
    assert!(tag == "delete" && body.contains("Nothing starts it again"), "{body}");
    assert_eq!(yes(&mut s, "delete"), [json!({"cmd": "k8s", "action": "delete", "value": {"ns": "default", "pod": "alone"}})]);
    on(&mut s, "kube-system/dns");
    assert!(confirm(&press(&mut s, KeyCode::Char('d'))).1.contains("starts a new pod"));
}

#[test]
fn publishing_follows_the_windows_rules_and_asks() {
    let mut s = loaded();
    press(&mut s, KeyCode::Char('2'));
    for never in ["default/kubernetes", "default/db", "default/heads"] {
        on(&mut s, never);
        let ctx = press(&mut s, KeyCode::Char('p'));
        assert!(ctx.output.is_empty() && matches!(&ctx.requests[..], [Request::Toast(..)]), "{never}: {ctx:?}");
    }
    on(&mut s, "default/web");
    let ctx = press(&mut s, KeyCode::Char('p'));
    let [Request::Prompt { tag, fields, .. }] = &ctx.requests[..] else { panic!("{:?}", ctx.requests) };
    assert!(tag == "publish" && fields[0].value == "80" && fields[2].secret);
    let mut ctx = Ctx::default();
    s.on_prompt("publish", vec!["80".into(), "shop".into(), String::new()], &mut ctx);
    assert!(ctx.output.is_empty(), "nothing goes out before the answer");
    let (tag, body) = confirm(&ctx);
    assert!(body.starts_with("Service default/web, port 80 becomes PUBLIC") && body.contains("NO PASSWORD"), "{body}");
    assert_eq!(
        yes(&mut s, &tag),
        [json!({"cmd": "k8sshare", "name": "service default/web :80", "value": {"ip": "10.43.0.9", "port": 80, "label": "web", "name": "shop"}})]
    );
    feed(&mut s, json!({"type": "share", "id": 4, "source": "service default/web :80", "state": "connecting"}));
    feed(&mut s, json!({"type": "share", "id": 4, "state": "live", "url": "https://w.example.net"}));
    assert!(draw(&mut s, 103, 33).contains("public"));
    assert_eq!(press(&mut s, KeyCode::Char('u')).output, [Output::Copy("https://w.example.net".into())]);
    let ctx = press(&mut s, KeyCode::Char('p'));
    assert!(ctx.output.is_empty(), "nothing closes before the answer");
    let (tag, body) = confirm(&ctx);
    assert_eq!(body, "https://w.example.net\nVisitors lose it at once.");
    assert_eq!(yes(&mut s, &tag), [json!({"cmd": "unshare", "id": "4"})]);

    let mut s = Kubernetes::default();
    feed(&mut s, cluster());
    on(&mut s, "default/web\u{1b}[31m");
    let ctx = press(&mut s, KeyCode::Char('p'));
    assert!(ctx.output.is_empty() && matches!(&ctx.requests[..], [Request::Toast(..)]), "signed out: {ctx:?}");
}

#[test]
fn logs_stream_while_shown() {
    let mut s = loaded();
    on(&mut s, "default/alone");
    press(&mut s, KeyCode::Enter);
    let ctx = press(&mut s, KeyCode::Tab);
    assert_eq!(sent(&ctx), [json!({"cmd": "k8s", "action": "logs", "value": {"ns": "default", "pod": "alone", "container": "main", "previous": false}})]);
    feed(&mut s, json!({"type": "k8slogs", "key": "default/alone/main", "parts": [{"e": false, "t": "hello\u{1b}]0;x\u{7}\n"}]}));
    feed(&mut s, json!({"type": "k8slogs", "key": "default/other/main", "parts": [{"e": false, "t": "not ours\n"}]}));
    let shown = draw(&mut s, 63, 22);
    assert!(shown.contains("hello") && !shown.contains("not ours") && !shown.contains('\u{1b}'), "{shown}");
    let ctx = press(&mut s, KeyCode::Char('c'));
    assert_eq!(sent(&ctx)[0], json!({"cmd": "k8s", "action": "logsstop"}));
    assert_eq!(sent(&ctx)[1]["value"]["container"], "side");
    let ctx = press(&mut s, KeyCode::Char('P'));
    assert_eq!(sent(&ctx)[1]["value"]["previous"], true);
    let mut ctx = Ctx::default();
    s.leave(&mut ctx);
    assert_eq!(sent(&ctx), [json!({"cmd": "k8s", "action": "logsstop"})]);
}

#[test]
fn a_setting_is_sent_with_the_rest_of_the_config() {
    let mut s = loaded();
    press(&mut s, KeyCode::Char('3'));
    let shown = draw(&mut s, 63, 22);
    assert!(shown.contains("kubectl --context kiri"), "{shown}");
    let ctx = press(&mut s, KeyCode::Char('l'));
    assert!(ctx.output.is_empty());
    let (tag, body) = confirm(&ctx);
    assert!(body.contains("network"), "{body}");
    assert_eq!(yes(&mut s, &tag), [json!({"cmd": "k8s", "action": "set", "value": {"lan": true, "tls_san": ["a.example"]}})]);

    let ctx = press(&mut s, KeyCode::Char('P'));
    assert!(matches!(&ctx.requests[..], [Request::Prompt { tag, .. }] if tag == "port"));
    let mut ctx = Ctx::default();
    s.on_prompt("port", vec!["7000".into()], &mut ctx);
    assert!(confirm(&ctx).1.contains("restarts"));
    assert_eq!(yes(&mut s, "set"), [json!({"cmd": "k8s", "action": "set", "value": {"lan": false, "tls_san": ["a.example"], "port": 7000}})]);
    let mut ctx = Ctx::default();
    s.on_prompt("port", vec!["0".into()], &mut ctx);
    assert!(ctx.output.is_empty() && matches!(&ctx.requests[..], [Request::Toast(..)]));
}

#[test]
fn ages_are_read_from_the_clusters_time() {
    assert_eq!(epoch("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(epoch("2000-03-01T12:30:05Z"), Some(951_913_805));
    assert_eq!(epoch("soon"), None);
}

/// The whole UI with this screen, as text in `PIRI_TUI_SNAPSHOT_DIR`.
#[test]
fn snapshot() {
    let Some(dir) = std::env::var_os("PIRI_TUI_SNAPSHOT_DIR") else { return };
    let mut app = App::new(Theme::default(), screens::registry(), "server1".to_owned());
    app.start();
    app.event(json!({"type": "state", "state": "running"}));
    app.event(json!({"type": "about", "engine": "0.6.5"}));
    app.show(screens::registry().iter().position(|(_, s)| s.id() == "kubernetes").unwrap());
    app.tick(Instant::now());
    let mut event = cluster();
    event["pods"][1]["name"] = json!("web");
    app.event(event);
    let mut terminal = Terminal::new(TestBackend::new(120, 35)).unwrap();
    terminal.draw(|f| app.render(f.area(), f.buffer_mut())).unwrap();
    std::fs::write(std::path::Path::new(&dir).join("kubernetes-120x35.txt"), text(terminal.backend().buffer()) + "\n").unwrap();
}
