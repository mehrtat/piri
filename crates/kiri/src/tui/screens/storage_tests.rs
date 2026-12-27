use std::time::Instant;

use serde_json::json;

use super::super::page::testing::*;
use super::super::registry;
use super::*;
use crate::tui::app::App;
use crate::tui::ctx::Output;

fn info(more: Value) -> Value {
    let mut e = json!({"type": "storage", "path": "/var/lib/kiri", "default": "/var/lib/kiri", "custom": false, "env": false, "state": "ok",
        "used": 12u64 << 30, "free": 80u64 << 30, "fs": "ext4", "disk_host": null, "disk_in_use": null, "disk_limit": null,
        "reclaimable": null, "moving": null, "error": null, "old": null, "fs_capacity": 200u64 << 30, "fs_in_use": 120u64 << 30});
    for (k, v) in more.as_object().into_iter().flatten() {
        e[k] = v.clone();
    }
    e
}

fn usage() -> Value {
    json!({"type": "diskusage", "LayersSize": 5u64 << 30,
        "Images": [{"RepoTags": ["nginx:1"], "Size": 4u64 << 30, "SharedSize": 0, "Containers": 1},
                   {"RepoTags": ["<none>:<none>"], "Size": 1u64 << 30, "SharedSize": 0, "Containers": 0}],
        "Containers": [{"Names": ["/web"], "State": "running", "SizeRw": 1u64 << 20},
                       {"Names": ["/nightly\u{1b}[2J"], "State": "exited", "SizeRw": 2u64 << 20}],
        "Volumes": [{"Name": "db", "UsageData": {"Size": 1u64 << 30}}, {"Name": "buildx_buildkit_piri0_state", "UsageData": {"Size": 1u64 << 30}}],
        "BuildCache": [{"Size": 2u64 << 30, "InUse": false}]})
}

fn loaded(more: Value) -> Storage {
    let mut s = Storage::default();
    s.visible = true;
    event(&mut s, info(more));
    event(&mut s, usage());
    s
}

#[test]
fn the_folder_the_drive_and_what_uses_it_are_shown() {
    let mut s = loaded(json!({}));
    assert_eq!(sent(&entered(&mut s)), [json!({"cmd": "storage"}), json!({"cmd": "diskusage"})]);
    for size in [(63, 22), (103, 33)] {
        let text = render(&mut s, size.0, size.1);
        assert!(text.contains("/var/lib/kiri") && text.contains("60% of 200 GB"), "{text}");
    }
    let text = render(&mut s, 103, 33);
    assert!(text.contains("Volumes") && text.contains("Build cache") && text.contains("3.0 GB"), "{text}");
}

#[test]
fn a_prune_says_exactly_what_goes_before_it_does() {
    let mut s = loaded(json!({}));
    let ctx = key(&mut s, 'p');
    assert!(ctx.output.is_empty());
    let (tag, text) = asked(&ctx);
    for part in ["1 build cache records, 2.0 GB", "1 stopped containers, 2.0 MB", "nightly?[2J", "1 untagged images, 1.0 GB", "volumes are kept"] {
        assert!(text.contains(part), "no {part}:\n{text}");
    }
    assert_eq!(sent(&confirmed(&mut s, &tag)), [json!({"cmd": "storageprune"})]);
    event(&mut s, json!({"type": "storagepruned", "freed": 3u64 << 30, "containers": 1, "images": 1}));
    assert!(render(&mut s, 103, 33).contains("Freed 3.0 GB: 1 containers, 1 images"));
    event(&mut s, json!({"type": "storagepruned", "error": "busy\u{7}"}));
    let text = render(&mut s, 80, 24);
    assert!(text.contains("busy") && !text.contains('\u{7}'), "{text}");
}

#[test]
fn a_move_is_checked_confirmed_and_sent_with_the_checked_path() {
    let mut s = loaded(json!({}));
    assert!(sent(&answered(&mut s, "move", &["mnt/data", "move"])).is_empty());
    assert_eq!(sent(&answered(&mut s, "move", &["/mnt/data", "fresh"])), [json!({"cmd": "storagecheck", "path": "/mnt/data", "value": {"fresh": true, "reset": false}})]);
    let ctx = event(&mut s, json!({"type": "storagecheck", "path": "/mnt/data/kiri", "needed": 0, "free": 9u64 << 30, "replaces": true, "reset": false}));
    let (tag, text) = asked(&ctx);
    assert!(text.contains("replaced") && ctx.output.is_empty(), "{text}");
    assert_eq!(sent(&confirmed(&mut s, &tag)), [json!({"cmd": "storagemove", "path": "/mnt/data/kiri", "value": {"fresh": true}})]);
}

#[test]
fn a_check_alone_asks_nothing() {
    let mut s = loaded(json!({}));
    answered(&mut s, "check", &["/mnt/data"]);
    let ctx = event(&mut s, json!({"type": "storagecheck", "path": "/mnt/data", "needed": 1, "free": 2, "replaces": false}));
    assert!(ctx.requests.is_empty() && render(&mut s, 103, 33).contains("/mnt/data can take the data"));
}

#[test]
fn a_reset_needs_a_yes_and_then_the_word_typed() {
    let mut app = App::new(THEME, registry(), "server".to_owned());
    app.show(registry().iter().position(|(_, s)| s.id() == "storage").unwrap());
    app.tick(Instant::now());
    app.event(info(json!({"state": "unavailable"})));
    app.take_output();
    let commands = |app: &mut App| app.take_output().into_iter().filter_map(|o| if let Output::Send(s) = o { Some(s) } else { None }).collect::<Vec<_>>();
    let press = |app: &mut App, c: char| app.key(KeyEvent::from(KeyCode::Char(c)));
    for word in ["no", "reset"] {
        press(&mut app, 'R');
        press(&mut app, 'y');
        assert!(commands(&mut app).is_empty(), "a yes is not enough");
        word.chars().for_each(|c| press(&mut app, c));
        app.key(KeyEvent::from(KeyCode::Enter));
        let sent = commands(&mut app);
        assert_eq!(sent, if word == "reset" { vec![r#"{"cmd":"storagereset"}"#.to_owned()] } else { Vec::new() });
    }
}

#[test]
fn going_back_to_the_default_folder_is_checked_first() {
    let mut s = loaded(json!({"custom": true}));
    assert_eq!(sent(&key(&mut s, 'R')), [json!({"cmd": "storagecheck", "path": "", "value": {"fresh": false, "reset": true}})]);
    let ctx = event(&mut s, json!({"type": "storagecheck", "path": "/var/lib/kiri", "needed": 1, "free": 2, "replaces": true, "reset": true}));
    assert!(asked(&ctx).1.contains("it is lost"));
    assert!(confirmed(&mut s, "reset").requests.len() == 1);
    assert_eq!(sent(&answered(&mut s, "reset-word", &["reset"])), [json!({"cmd": "storagereset"})]);
}

#[test]
fn the_old_copy_retry_and_reclaim() {
    let mut s = loaded(json!({"old": "/srv/old", "reclaimable": 1u64 << 30}));
    let ctx = key(&mut s, 'o');
    assert!(ctx.output.is_empty() && asked(&ctx).1.contains("/srv/old"));
    assert_eq!(sent(&confirmed(&mut s, "old")), [json!({"cmd": "storageremoveold"})]);
    let tag = asked(&key(&mut s, 'r')).0;
    assert_eq!(sent(&confirmed(&mut s, &tag)), [json!({"cmd": "storagereclaim"})]);
    let mut s = loaded(json!({"state": "unavailable"}));
    assert_eq!(sent(&key(&mut s, 't')), [json!({"cmd": "storageretry"})]);
    let mut s = loaded(json!({"env": true}));
    assert!(key(&mut s, 'm').requests.iter().all(|r| !matches!(r, crate::tui::ctx::Request::Prompt { .. })));
}

#[test]
fn a_moving_folder_shows_its_progress_and_an_error_is_whole() {
    let mut s = loaded(json!({"state": "moving", "moving": {"to": "/mnt/new", "phase": "copying", "done": 1u64 << 30, "total": 2u64 << 30}}));
    let text = render(&mut s, 103, 33);
    assert!(text.contains("Moving to /mnt/new: copying") && text.contains("1.0 GB of 2.0 GB"), "{text}");
    event(&mut s, json!({"type": "notice", "kind": "error", "text": "the drive is full\nfree some room"}));
    let text = render(&mut s, 80, 24);
    assert!(text.contains("the drive is full") && text.contains("free some room"), "{text}");
}

#[test]
fn snapshot() {
    window_snapshot("storage", "storage", &[info(json!({"old": "/srv/old-piri"})), usage()], &[]);
}
