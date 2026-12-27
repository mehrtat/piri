use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Value, json};

use super::*;
use crate::tui::app::App;
use crate::tui::ctx::{External, Output, Request};
use crate::tui::theme::Depth;

const THEME: Theme = Theme { depth: Depth::Ansi256, ascii: false };

fn history(status: &str) -> Value {
    json!({"type": "builds", "builds": [
        {"builder": "forge", "source": "forge", "id": "f1", "name": "shop/api", "status": status, "started": "2026-12-26T08:00:00.000Z", "completed": if status == "running" { Value::Null } else { json!("2026-12-26T08:01:05.500Z") }, "steps": 8, "done": 8, "cached": 6},
        {"builder": "kiri", "source": "buildx", "id": "k2", "name": "web\u{1b}[2J", "status": "error", "started": "2026-12-25T10:00:00Z", "completed": "2026-12-25T10:00:03Z", "steps": 4, "done": 2, "cached": 0},
    ]})
}

fn detail() -> Value {
    json!({"type": "build", "builder": "forge", "source": "forge", "id": "f1", "name": "shop/api", "status": "failed",
        "started": "2026-12-26T08:00:00Z", "completed": "2026-12-26T08:00:09Z", "context": "/srv/shop/api", "dockerfile": "Dockerfile",
        "total": 3, "done": 2, "cached": 1,
        "error": {"message": "process did not complete: exit code 2", "step": "[2/2] RUN make", "source": "Dockerfile:3\n>>> RUN make\n"},
        "steps": [
            {"name": "[internal] load build definition", "started": "2026-12-26T08:00:00Z", "completed": "2026-12-26T08:00:00.200Z", "cached": false, "error": null, "log": ""},
            {"name": "[1/2] FROM docker.io/library/alpine", "started": "2026-12-26T08:00:00Z", "completed": "2026-12-26T08:00:01Z", "cached": true, "error": null, "log": ""},
            {"name": "[2/2] RUN make", "started": "2026-12-26T08:00:01Z", "completed": "2026-12-26T08:00:09Z", "cached": false, "error": "exit code 2", "log": "cc main.c\n\u{1b}]0;x\u{7}main.c:1: boom\u{1b}[2J\n"},
        ],
        "warnings": [{"text": "SecretsUsedInArgOrEnv", "detail": "Do not use ARG for secrets", "url": "https://docs.docker.com/go/dockerfile/rule/secrets/", "line": 2}]})
}

fn layers() -> Value {
    json!({"type": "buildlayers", "builder": "forge", "source": "forge", "id": "f1", "images": [{"platform": "linux/amd64", "size": 5242880, "config_digest": "sha256:aa",
        "layers": [{"by": "ADD rootfs /", "size": 3145728, "empty": false, "base": true}, {"by": "RUN make", "size": 2097152, "empty": false, "base": false}, {"by": "CMD [\"api\"]", "size": 0, "empty": true, "base": false}],
        "config": {"cmd": ["api"], "entrypoint": null, "workdir": "/app", "user": "", "env": ["PATH=/bin", "API_TOKEN=abc123"], "ports": ["80/tcp"], "volumes": null}}], "materials": [{"URI": "pkg:docker/alpine@3"}]})
}

fn screen() -> Builds {
    let mut b = Builds { has_cli: || true, ..Builds::default() };
    b.enter(&mut Ctx::default());
    b.on_event("builds", &history("completed"), &mut Ctx::default());
    b
}

fn opened() -> Builds {
    let mut b = screen();
    press(&mut b, KeyCode::Enter);
    event(&mut b, detail());
    b
}

fn press(b: &mut Builds, code: KeyCode) -> Ctx {
    let mut ctx = Ctx::default();
    b.on_key(KeyEvent::from(code), &mut ctx);
    ctx
}

fn key(b: &mut Builds, ch: char) -> Ctx {
    press(b, KeyCode::Char(ch))
}

fn event(b: &mut Builds, value: Value) -> Ctx {
    let mut ctx = Ctx::default();
    let kind = value["type"].as_str().unwrap().to_owned();
    b.on_event(&kind, &value, &mut ctx);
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

fn yes(b: &mut Builds, asked: &Ctx) -> Ctx {
    let tag = asked.requests.iter().find_map(|r| match r {
        Request::Confirm { tag, .. } => Some(tag.clone()),
        _ => None,
    });
    let mut ctx = Ctx::default();
    b.on_confirm(&tag.expect("a question first"), &mut ctx);
    ctx
}

fn question(ctx: &Ctx) -> String {
    ctx.requests
        .iter()
        .find_map(|r| match r {
            Request::Confirm { title, body, .. } => Some(format!("{title}\n{}", body.join("\n"))),
            _ => None,
        })
        .expect("a question")
}

fn toasts(ctx: &Ctx) -> String {
    ctx.requests
        .iter()
        .filter_map(|r| match r {
            Request::Toast(_, t) => Some(t.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn draw(b: &mut Builds, width: u16, height: u16) -> String {
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    b.render(area, &mut buf, &THEME, true);
    buf.content.chunks(width as usize).map(|row| row.iter().map(|c| c.symbol()).collect::<String>().trim_end().to_owned()).collect::<Vec<_>>().join("\n")
}

fn disk() -> Value {
    json!({"type": "tui-api", "tag": "builds-cache", "ok": true, "status": 200, "body": {
        "BuildCache": [{"ID": "x1", "Size": 1048576, "Description": "kiri layer"}, {"ID": "abc", "Size": 2097152, "Description": "mount"}],
        "Volumes": [{"Name": "buildx_buildkit_kiri0_state", "UsageData": {"Size": 4194304}}, {"Name": "data", "UsageData": {"Size": 9999999}}]}})
}

#[test]
fn entering_asks_for_the_history_and_the_cache() {
    let mut b = Builds { has_cli: || true, ..Builds::default() };
    let mut ctx = Ctx::default();
    b.enter(&mut ctx);
    assert_eq!(sent(&ctx), [json!({"cmd": "builds"})]);
    assert!(matches!(&ctx.output[1], Output::Api { method: "GET", path, tag, .. } if path == "/kiri/disk-usage" && tag == "builds-cache"));
    assert!(draw(&mut b, 63, 22).contains("Reading build history"));
    event(&mut b, json!({"type": "builds", "builds": []}));
    assert!(draw(&mut b, 63, 22).contains("No builds yet"));
}

#[test]
fn the_history_shows_status_time_and_cache() {
    let mut b = screen();
    event(&mut b, disk());
    let text = draw(&mut b, 103, 33);
    for part in ["shop/api", "done", "failed", "12-26 08:00", "1m 05s", "8/8", "75%", "cache 5.0 MB"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!text.contains('\u{1b}') && text.contains("web?[2J"), "{text}");
    event(&mut b, json!({"type": "builds", "error": "No engine answers"}));
    assert_eq!(b.count(), Some(2), "a failed reading keeps the list");
    assert!(draw(&mut b, 80, 24).contains("No engine answers"));
}

#[test]
fn the_history_is_read_often_only_while_a_build_runs() {
    let ticks = |b: &mut Builds, n: u8| {
        let mut ctx = Ctx::default();
        for _ in 0..n {
            b.tick(&mut ctx);
        }
        sent(&ctx)
    };
    let mut b = screen();
    assert!(ticks(&mut b, IDLE_EVERY - 1).is_empty());
    assert_eq!(ticks(&mut b, 1), [json!({"cmd": "builds"})]);
    event(&mut b, history("running"));
    press(&mut b, KeyCode::Enter);
    assert_eq!(ticks(&mut b, BUSY_EVERY), [json!({"cmd": "builds"}), json!({"cmd": "build", "name": "forge", "source": "forge", "id": "f1"})]);
    let ctx = event(&mut b, history("completed"));
    assert!(sent(&ctx).contains(&json!({"cmd": "build", "name": "forge", "source": "forge", "id": "f1"})), "its last steps");
}

#[test]
fn a_build_shows_its_steps_error_and_warnings() {
    let mut b = screen();
    let ctx = press(&mut b, KeyCode::Enter);
    assert_eq!(sent(&ctx), [json!({"cmd": "build", "name": "forge", "source": "forge", "id": "f1"})]);
    let mut other = detail();
    other["id"] = "k2".into();
    event(&mut b, other);
    assert!(b.open.as_ref().unwrap().detail.is_none(), "only the answer asked for");
    event(&mut b, detail());
    let text = draw(&mut b, 103, 45);
    for part in ["failed", "9.0s", "steps 2/3, 1 cached", "[2/2] RUN make: process did not complete", ">>> RUN make", "warning: SecretsUsedInArgOrEnv (line 2)", "/srv/shop/api  Dockerfile", "cached"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!text.contains("load build definition"), "{text}");
    key(&mut b, 'i');
    assert!(draw(&mut b, 103, 45).contains("load build definition"));
}

#[test]
fn the_log_is_clean_and_one_step_can_be_read_alone() {
    let mut b = opened();
    key(&mut b, '2');
    let text = draw(&mut b, 103, 33);
    assert!(text.contains("main.c:1: boom") && text.contains("exit code 2") && text.contains(">>> RUN make") && !text.contains('\u{1b}'), "{text}");
    key(&mut b, '1');
    press(&mut b, KeyCode::Enter);
    let log = b.open.as_ref().unwrap().log.text();
    assert!(log.starts_with("[1/2] FROM") && !log.contains("boom"), "{log}");
    key(&mut b, 'A');
    assert!(b.open.as_ref().unwrap().log.text().contains("boom"));
    assert!(matches!(&key(&mut b, 'y').output[0], Output::Copy(t) if t.contains("cc main.c")));
}

#[test]
fn layers_are_asked_for_and_secrets_in_them_covered() {
    let mut b = opened();
    let ctx = key(&mut b, '3');
    assert_eq!(sent(&ctx), [json!({"cmd": "buildlayers", "name": "forge", "source": "forge", "id": "f1"})]);
    event(&mut b, layers());
    let text = draw(&mut b, 103, 45);
    for part in ["linux/amd64  5.0 MB", "3.0 MB base ADD rootfs /", "RUN make", "/app", "PATH=/bin", "API_TOKEN=••••••••", "pkg:docker/alpine@3"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!text.contains("abc123"), "{text}");
    key(&mut b, 'x');
    assert!(draw(&mut b, 103, 45).contains("API_TOKEN=abc123"));
}

#[test]
fn secret_build_args_are_covered_wherever_they_show() {
    let mut b = screen();
    press(&mut b, KeyCode::Enter);
    let mut d = detail();
    d["steps"][2]["name"] = "[2/2] RUN API_TOKEN=abc123 DB_PASSWORD=\"two words\" make".into();
    d["error"]["message"] = "\"/bin/sh -c API_TOKEN=abc123 make\" failed".into();
    event(&mut b, d);
    let shown = |b: &mut Builds| {
        let steps = draw(b, 103, 45);
        key(b, '2');
        let log = b.open.as_ref().unwrap().log.text();
        key(b, '1');
        steps + &log
    };
    let text = shown(&mut b);
    assert!(!text.contains("abc123") && !text.contains("two") && !text.contains("words") && text.contains("API_TOKEN=••••••••"), "{text}");
    key(&mut b, 'x');
    let text = shown(&mut b);
    assert!(text.contains("RUN API_TOKEN=abc123 DB_PASSWORD=\"two words\" make"), "{text}");
}

#[test]
fn a_record_is_removed_and_the_cache_cleared_only_after_a_yes() {
    let mut b = screen();
    let asked = key(&mut b, 'd');
    assert!(sent(&asked).is_empty() && question(&asked).contains("shop/api"));
    assert_eq!(sent(&yes(&mut b, &asked)), [json!({"cmd": "rmbuild", "name": "forge", "source": "forge", "id": "f1"})]);
    event(&mut b, disk());
    let asked = key(&mut b, 'P');
    assert!(sent(&asked).is_empty());
    let q = question(&asked);
    assert!(q.contains("5.0 MB in 2 records") && q.contains("Images, containers, volumes and the history stay"), "{q}");
    assert_eq!(sent(&yes(&mut b, &asked)), [json!({"cmd": "buildprune"})]);
    let ctx = event(&mut b, json!({"type": "buildpruned", "freed": 3145728}));
    assert!(toasts(&ctx).contains("freed 3.0 MB"));
    let ctx = event(&mut b, json!({"type": "buildpruned", "error": "the builder is busy"}));
    assert!(toasts(&ctx).contains("the builder is busy"));
    event(&mut b, history("running"));
    let ctx = key(&mut b, 'd');
    assert!(ctx.requests.iter().all(|r| !matches!(r, Request::Confirm { .. })), "a running build stays");
}

#[test]
fn the_form_becomes_a_piri_build_in_the_terminal() {
    let mut b = screen();
    let ctx = key(&mut b, 'b');
    assert!(matches!(&ctx.requests[0], Request::Prompt { tag, fields, .. } if tag == "builds-new" && fields.len() == 6));
    let values = ["/srv/shop", "Dockerfile.prod", "shop:1 shop:latest", "VERSION=1 NOTE=\"two words\"", "runtime", "y"].map(String::from).to_vec();
    let mut ctx = Ctx::default();
    b.on_prompt("builds-new", values, &mut ctx);
    let Output::External(External::Run { argv }) = &ctx.output[0] else { panic!("{:?}", ctx.output) };
    assert_eq!(&argv[1..], ["build", "-f", "/srv/shop/Dockerfile.prod", "-t", "shop:1", "-t", "shop:latest", "--build-arg", "VERSION=1", "--build-arg", "NOTE=two words", "--target", "runtime", "--no-cache", "/srv/shop"]);
    let ctx = key(&mut b, 'b');
    assert!(matches!(&ctx.requests[0], Request::Prompt { fields, .. } if fields[0].value == "/srv/shop"), "kept for next time");
}

#[test]
fn a_form_that_cannot_be_used_says_why() {
    let argv = |folder: &str, args: &str| build_argv(&[folder, "", "", args, "", "n"].map(String::from));
    assert_eq!(argv("", ""), Err("Give the folder to build"));
    assert_eq!(argv(".", "A=\"x"), Err("A quote in the build args is not closed"));
    assert_eq!(&argv("-x", "").unwrap()[1..], ["build", "./-x"]);
    assert_eq!(words("a  'b c' \"\""), Some(vec!["a".to_owned(), "b c".to_owned(), String::new()]));
}

#[test]
fn without_a_docker_cli_it_explains_buildkit() {
    let mut b = Builds { has_cli: || false, ..Builds::default() };
    b.enter(&mut Ctx::default());
    event(&mut b, history("completed"));
    assert!(draw(&mut b, 80, 24).contains("No docker CLI"));
    key(&mut b, 'j');
    press(&mut b, KeyCode::Enter);
    event(&mut b, json!({"type": "build", "builder": "kiri", "source": "buildx", "id": "k2", "error": {"message": "no docker CLI found (Kiri.app bundles one)"}, "steps": [], "failed": true}));
    let text = draw(&mut b, 103, 33);
    // Said in the list and again in place of the build's own error.
    assert!(text.matches("only builds by Piri's own builder").count() == 2 && !text.contains("Kiri.app"), "{text}");
}

#[test]
fn every_tab_draws_at_both_sizes() {
    let mut b = opened();
    for tab in '1'..='3' {
        key(&mut b, tab);
        for (w, h) in [(63, 22), (103, 33), (140, 40), (30, 8)] {
            draw(&mut b, w, h);
        }
    }
    let narrow = draw(&mut b, 63, 22);
    assert!(narrow.contains("shop/api") && narrow.contains("Layers"), "{narrow}");
}

/// Writes the screen as text to `PIRI_TUI_SNAPSHOT_BUILDS`, to look at.
#[test]
fn snapshot() {
    let Some(path) = std::env::var_os("PIRI_TUI_SNAPSHOT_BUILDS") else { return };
    let mut app = App::new(THEME, super::super::registry(), "server1".to_owned());
    app.start();
    app.event(json!({"type": "state", "state": "running"}));
    app.event(json!({"type": "about", "engine": "0.6.5"}));
    for _ in 0..5 {
        app.key(KeyEvent::from(KeyCode::Char(']')));
    }
    let mut terminal = Terminal::new(TestBackend::new(120, 35)).unwrap();
    let mut frame = |app: &mut App| {
        terminal.draw(|f| app.render(f.area(), f.buffer_mut())).unwrap();
        terminal.backend().buffer().content.chunks(120).map(|row| row.iter().map(|c| c.symbol()).collect::<String>().trim_end().to_owned()).collect::<Vec<_>>().join("\n")
    };
    app.event(history("completed"));
    app.event(disk());
    frame(&mut app);
    app.key(KeyEvent::from(KeyCode::Enter));
    let mut done = detail();
    for (field, value) in [("status", json!("completed")), ("completed", json!("2026-12-26T08:01:05.500Z")), ("error", Value::Null), ("total", json!(8)), ("done", json!(8)), ("cached", json!(6))] {
        done[field] = value;
    }
    done["steps"][2]["error"] = Value::Null;
    app.event(done);
    std::fs::write(path, frame(&mut app) + "\n").unwrap();
}
