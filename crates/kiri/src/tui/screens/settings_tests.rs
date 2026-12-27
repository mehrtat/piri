use serde_json::json;

use super::super::page::testing::*;
use super::*;
use crate::tui::ctx::{Output, Request};

fn proxy() -> Value {
    json!({"type": "proxy", "settings": {"mode": "custom", "http": "http://ada:hunter2@proxy.lan:3128", "https": "", "no_proxy": "localhost", "containers": true},
        "effective": {"http": "http://ada:hunter2@proxy.lan:3128", "https": null, "no_proxy": "localhost", "pac": null},
        "path": "/home/ada/.kiri/proxy.json", "problems": ["SOCKS is not used\u{1b}]0;x\u{7}"],
        "pool": {"pool": "", "default": "10.200.0.0/16", "bridge": "10.200.0.0/24", "host": ["192.168.1.0/24"]}})
}

fn ports() -> Value {
    let port = |n: u16| json!({"port": n, "default": n, "running": true, "serving": true, "env": false});
    json!({"type": "routerports", "http": port(80), "https": port(443), "host_loopback": true})
}

fn builder() -> Value {
    json!({"type": "nativebuild", "cache_gb": null, "default_cache_gb": 20, "idle_secs": 600, "native": false, "overridden": false, "state": "stopped",
        "forge": {"installed": true, "version": "0.3.1"}})
}

fn events() -> Vec<Value> {
    vec![
        proxy(),
        ports(),
        json!({"type": "domains", "on": true, "suffix": "kiri.localhost", "https": false}),
        json!({"type": "status", "version": "27.0.1", "ours": "piri", "context": "default", "pinned": null}),
        json!({"type": "dockersock", "path": "/var/run/docker.sock", "owner": "other", "target": null, "hint": "DOCKER_HOST=unix:///run/kiri/docker.sock"}),
        json!({"type": "buildwith", "with": "docker", "builder": "default", "context": "default", "ready": true}),
        builder(),
        json!({"type": "about", "app": "0.6.5", "engine": "27.0", "api": "1.47", "kernel": "6.12", "cpus": 8, "memory": 16u64 << 30, "os": "Debian 13"}),
    ]
}

fn loaded() -> Settings {
    let mut s = Settings::default();
    for e in events() {
        event(&mut s, e);
    }
    s
}

fn prompt_values(ctx: &Ctx) -> Vec<String> {
    ctx.requests.iter().find_map(|r| if let Request::Prompt { fields, .. } = r { Some(fields.iter().map(|f| f.value.clone()).collect()) } else { None }).unwrap_or_default()
}

#[test]
fn every_tab_shows_its_settings() {
    let mut s = loaded();
    let want: [&[&str]; 5] = [
        &["custom, as below", "10.200.0.0/16 (default)", "192.168.1.0/24"],
        &["kiri.localhost", "not on Linux yet", "443"],
        &["27.0.1", "(not Piri)", "another engine", "DOCKER_HOST=unix"],
        &["Docker's own builder", "default (20 GB)", "600 s idle"],
        &["0.6.5", "8 CPUs, 16.0 GB", "github.com/mehrtat/piri/releases"],
    ];
    for (i, parts) in want.iter().enumerate() {
        key(&mut s, char::from(b'1' + i as u8));
        for size in [(63, 22), (103, 33)] {
            let text = render(&mut s, size.0, size.1);
            assert!(!text.contains("hunter2") && !text.contains('\u{1b}'), "{text}");
            if size.0 > 100 {
                for part in *parts {
                    assert!(text.contains(part), "no {part}:\n{text}");
                }
            }
        }
    }
}

#[test]
fn passwords_are_hidden_until_asked_and_kept_when_the_field_is_left_alone() {
    assert_eq!(masked("http://ada:hunter2@proxy.lan:3128/x@y"), "http://ada:****@proxy.lan:3128/x@y");
    assert_eq!(masked("ada:p@ss@proxy.lan:1"), "ada:****@proxy.lan:1");
    assert_eq!(masked("http://proxy.lan:1"), "http://proxy.lan:1");
    let mut s = loaded();
    assert!(!render(&mut s, 103, 33).contains("hunter2"));
    key(&mut s, 'x');
    assert!(render(&mut s, 103, 33).contains("hunter2"));
    let values = prompt_values(&key(&mut s, 'e'));
    assert_eq!(values[1], "http://ada:****@proxy.lan:3128");
    let mut values: Vec<&str> = values.iter().map(String::as_str).collect();
    values[4] = "no";
    assert_eq!(sent(&answered(&mut s, "proxy", &values)), [json!({"cmd": "setproxy",
        "value": {"mode": "custom", "http": "http://ada:hunter2@proxy.lan:3128", "https": "", "no_proxy": "localhost", "containers": false}})]);
    values[1] = "http://bob:****@other:1";
    assert!(sent(&answered(&mut s, "proxy", &values)).is_empty(), "a hidden password is not a password");
    values[1] = "";
    values[5] = "10.99.0.0/16";
    assert_eq!(sent(&answered(&mut s, "proxy", &values))[0]["value"]["pool"], "10.99.0.0/16");
}

#[test]
fn ports_are_checked() {
    let mut s = loaded();
    assert_eq!(sent(&answered(&mut s, "ports", &["8080", "8443"])), [json!({"cmd": "setrouterports", "value": {"http": 8080, "https": 8443}})]);
    for bad in [["0", "443"], ["80", "80"], ["x", "1"]] {
        assert!(sent(&answered(&mut s, "ports", &bad)).is_empty(), "{bad:?}");
    }
}

#[test]
fn the_context_and_the_builder_change_after_a_yes() {
    let mut s = loaded();
    key(&mut s, '3');
    let ctx = key(&mut s, 'u');
    assert!(sent(&ctx).is_empty());
    assert_eq!(sent(&confirmed(&mut s, &asked(&ctx).0)), [json!({"cmd": "usecontext", "name": "piri"})]);
    assert_eq!(key(&mut s, 'y').output, [Output::Copy("DOCKER_HOST=unix:///run/kiri/docker.sock".into())]);
    event(&mut s, json!({"type": "usedcontext", "name": "piri", "error": "context \"piri\" does not exist"}));
    assert!(render(&mut s, 80, 24).contains("does not exist"));
    key(&mut s, '4');
    let ctx = key(&mut s, 'w');
    assert_eq!(sent(&confirmed(&mut s, &asked(&ctx).0)), [json!({"cmd": "buildwith", "value": "kiri"})]);
    assert_eq!(sent(&key(&mut s, 'n')), [json!({"cmd": "nativebuild", "value": true})]);
}

#[test]
fn builder_settings_keep_what_was_not_changed() {
    let mut s = loaded();
    assert_eq!(sent(&answered(&mut s, "cache", &["40"])), [json!({"cmd": "setbuildersettings", "value": {"cache_gb": 40, "idle_secs": 600}})]);
    assert_eq!(sent(&answered(&mut s, "idle", &["0"])), [json!({"cmd": "setbuildersettings", "value": {"cache_gb": null, "idle_secs": 0}})]);
    assert!(sent(&answered(&mut s, "idle", &["9999999"])).is_empty());
    assert!(sent(&answered(&mut s, "cache", &["-1"])).is_empty());
}

#[test]
fn entering_asks_for_each_part() {
    let cmds: Vec<String> = sent(&entered(&mut Settings::default())).iter().map(|c| c["cmd"].as_str().unwrap().to_owned()).collect();
    assert_eq!(cmds, ["proxy", "routerports", "dockersock", "buildwith", "nativebuild", "about"]);
}

#[test]
fn snapshot() {
    window_snapshot("settings", "settings", &events(), &[]);
}
