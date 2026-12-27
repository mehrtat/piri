use ratatui::crossterm::event::KeyCode;
use serde_json::{Value, json};

use super::*;
use crate::tui::screens::images::tests::{asked, drawn, event, lists, outputs, press, toasts, typed, whole};

const ANON: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn events() -> Value {
    let mut all = lists();
    all["volumes"] = json!([
        {"Name": "pgdata", "Driver": "local", "Mountpoint": "/var/lib/piri/volumes/pgdata/_data", "CreatedAt": "2026-12-01T10:00:00Z", "Labels": {}, "Options": {}},
        {"Name": "site", "Driver": "local", "Mountpoint": "/m/site", "CreatedAt": "2026-12-20T10:00:00Z", "Labels": {"team": "web\u{1b}[31m"}, "Options": {}},
        {"Name": "spare", "Driver": "local", "Mountpoint": "/m/spare", "CreatedAt": "2026-12-20T10:00:00Z", "Labels": {}, "Options": {}},
        {"Name": "share", "Driver": "local", "Mountpoint": "/m/share", "CreatedAt": "", "Labels": {}, "Options": {"type": "cifs", "o": "username=u,password=hunter2"}},
        {"Name": ANON, "Driver": "local", "Mountpoint": "/m/a", "CreatedAt": "", "Labels": {}, "Options": {}},
    ]);
    all
}

fn volumes() -> Volumes {
    let mut s = Volumes::default();
    event(&mut s, events());
    event(&mut s, json!({"type": "volumesizes", "sizes": {"pgdata": 41_943_040, "site": 4096, "share": -1, "spare": 0}}));
    s
}

fn on(s: &mut Volumes, name: &str) {
    press(s, KeyCode::Home);
    for _ in 0..8 {
        if s.table.current_id() == Some(name) {
            return;
        }
        press(s, KeyCode::Down);
    }
    panic!("no row {name}");
}

#[test]
fn sizes_and_users_are_listed_and_measured_when_shown_or_new() {
    let mut s = Volumes::default();
    assert!(outputs(&event(&mut s, events())).is_empty(), "not shown: nothing measured");
    let mut ctx = Ctx::default();
    s.enter(&mut ctx);
    assert_eq!(outputs(&ctx)[0], json!({"cmd": "volumesizes"}));
    assert!(!outputs(&event(&mut s, events())).iter().any(|o| o["cmd"] == "volumesizes"), "the same volumes again");
    let mut s = volumes();
    let text = drawn(&mut s, 80, 24);
    for part in ["Volumes 5, 40.0 MB", "pgdata", "40.0 MB", "external", "0123456789ab (anonymous)", "old-db", "web"] {
        assert!(text.contains(part), "{part}:\n{text}");
    }
}

#[test]
fn a_volume_in_use_is_left_alone_and_removal_asks() {
    let mut s = volumes();
    on(&mut s, "pgdata");
    let ctx = typed(&mut s, 'd');
    assert!(asked(&ctx).is_empty() && toasts(&ctx).contains("In use by old-db"), "{}", toasts(&ctx));
    typed(&mut s, 'a');
    let ctx = typed(&mut s, 'd');
    assert!(outputs(&ctx).is_empty());
    assert!(asked(&ctx).contains("deleted for good") && asked(&ctx).contains("spare") && asked(&ctx).contains("2 in use"), "{}", asked(&ctx));
    let mut yes = Ctx::default();
    s.on_confirm("remove", &mut yes);
    assert_eq!(outputs(&yes), [json!({"cmd": "rmvol", "name": "share"}), json!({"cmd": "rmvol", "name": "spare"}), json!({"cmd": "rmvol", "name": ANON})]);
}

#[test]
fn prune_names_what_goes() {
    let mut s = volumes();
    let question = asked(&typed(&mut s, 'z'));
    assert!(question.contains("anonymous") && !question.contains("spare"), "{question}");
    let mut yes = Ctx::default();
    s.on_confirm("prune", &mut yes);
    assert_eq!(outputs(&yes), [json!({"api": "POST /volumes/prune", "body": null, "tag": "volumes:prune"})]);
    let question = asked(&typed(&mut s, 'Z'));
    assert!(question.contains("named ones too") && question.contains("spare") && !question.contains("share"), "{question}");
    let mut yes = Ctx::default();
    s.on_confirm("prune-all", &mut yes);
    assert_eq!(outputs(&yes)[0]["api"], "POST /volumes/prune?filters=%7B%22all%22:%5B%22true%22%5D%7D");
    let done = event(&mut s, json!({"type": "tui-api", "tag": "volumes:prune", "ok": true, "body": {"VolumesDeleted": ["spare"]}}));
    assert_eq!(toasts(&done), "Removed 1 volume");
    assert_eq!(outputs(&done), [json!({"cmd": "refresh"})]);
}

#[test]
fn create_sends_options_and_labels() {
    let mut s = volumes();
    assert!(asked(&typed(&mut s, 'c')).contains("Driver options"));
    let mut ctx = Ctx::default();
    s.on_prompt("create", vec!["data".into(), "type=tmpfs o=size=100m".into(), "a=b".into()], &mut ctx);
    assert_eq!(outputs(&ctx), [json!({"api": "POST /volumes/create", "tag": "volumes:create", "body": {"Name": "data", "Driver": "local", "DriverOpts": {"type": "tmpfs", "o": "size=100m"}, "Labels": {"a": "b"}}})]);
    let mut ctx = Ctx::default();
    s.on_prompt("create", vec!["x".into(), "nonsense".into(), String::new()], &mut ctx);
    assert!(outputs(&ctx).is_empty() && toasts(&ctx).contains("key=value"));
}

#[test]
fn overview_and_inspect_hide_secrets() {
    let mut s = volumes();
    on(&mut s, "share");
    press(&mut s, KeyCode::Enter);
    let text = drawn(&mut s, 80, 24);
    assert!(text.contains("username=u") && !text.contains("hunter2"), "{text}");
    let ask = typed(&mut s, '2');
    assert_eq!(outputs(&ask), [json!({"api": "GET /volumes/share", "body": null, "tag": "volumes:inspect:share"})]);
    event(&mut s, json!({"type": "tui-api", "tag": "volumes:inspect:share", "ok": true, "body": {"Name": "share", "Options": {"o": "password=hunter2"}}}));
    assert!(!drawn(&mut s, 80, 24).contains("hunter2"));
    assert!(!format!("{:?}", typed(&mut s, 'y').output).contains("hunter2"));
    typed(&mut s, 'x');
    assert!(drawn(&mut s, 80, 24).contains("hunter2"));
    press(&mut s, KeyCode::Esc);
    on(&mut s, "site");
    press(&mut s, KeyCode::Enter);
    typed(&mut s, '1');
    let text = drawn(&mut s, 80, 24);
    assert!(text.contains("read only") && text.contains("/usr/share/nginx/html") && !text.contains('\u{1b}'), "{text}");
}

#[test]
fn the_screen_holds_at_80x24_and_120x35() {
    let shown = [events(), json!({"type": "volumesizes", "sizes": {"pgdata": 41_943_040, "site": 4096, "share": -1, "spare": 0}})];
    for (w, h) in [(80, 24), (120, 35)] {
        let text = whole("volumes", 2, &shown, w, h);
        assert!(text.contains("pgdata") && text.contains("Volumes 5"), "{text}");
        assert!(h < 35 || text.contains("Overview"), "{text}");
    }
}

#[test]
fn a_stopped_engine_is_said() {
    let mut s = volumes();
    event(&mut s, json!({"type": "state", "state": "stopped"}));
    assert!(drawn(&mut s, 80, 24).contains("engine stopped"));
    event(&mut s, json!({"type": "lists", "volumes": []}));
    assert!(drawn(&mut s, 80, 24).contains("The engine is stopped."));
    event(&mut s, json!({"type": "state", "state": "running"}));
    assert!(!drawn(&mut s, 80, 24).contains("stopped"));
}
