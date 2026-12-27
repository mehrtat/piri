use serde_json::json;

use super::super::page::testing::*;
use super::*;
use crate::tui::ctx::{External, Output, Request};

/// As `piri registry mirror order --test` prints it.
const ORDER: &str = "A Docker Hub pull tries, in this order:\n  1. focker.ir                     41 ms  built-in  alpine:latest as most give it\n  2. mine.example.com              90 ms  yours  alpine:latest DIFFERS: sha256:abc\n  3. registry-1.docker.io      no answer  Docker Hub  failed: timed out\nThe built-in mirrors are off (kiri registry mirror builtin on).\n";

fn config() -> Value {
    json!({"type": "registryconfig", "insecure-registries": ["registry.lan:5000"], "registry-mirrors": ["https://mirror.lan/"],
        "path": "/var/lib/kiri-daemon/.kiri/daemon.json", "problems": []})
}

fn logins() -> Value {
    json!({"type": "logins", "items": [{"server": "https://index.docker.io/v1/", "username": "ada", "via": "config.json"},
        {"server": "ghcr.io", "username": "ada\u{1b}[31m", "via": "config.json"}], "store": "", "stores": {}})
}

fn cmd(tag: &str, out: &str) -> Value {
    json!({"type": "tui-cmd", "tag": tag, "ok": true, "code": 0, "out": out, "err": ""})
}

const CERTS: &str = "harbor.lan\n  /etc/docker/certs.d/harbor.lan/ca.crt\n";

fn loaded() -> Registries {
    let mut r = Registries::default();
    event(&mut r, config());
    event(&mut r, logins());
    event(&mut r, cmd("registries-ls", CERTS));
    r
}

fn run_argv(ctx: &Ctx) -> Vec<String> {
    ctx.output.iter().find_map(|o| if let Output::External(External::Run { argv }) = o { Some(argv.clone()) } else { None }).unwrap_or_default()
}

fn captured(ctx: &Ctx) -> Vec<Vec<String>> {
    ctx.output.iter().filter_map(|o| if let Output::Capture { argv, .. } = o { Some(argv[1..].to_vec()) } else { None }).collect()
}

#[test]
fn the_commands_lines_are_read() {
    let (order, builtin) = parse_order(ORDER);
    assert!(!builtin);
    assert_eq!(order.iter().map(|m| (m.host.as_str(), m.time.as_str(), m.from.as_str())).collect::<Vec<_>>(), [
        ("focker.ir", "41 ms", "built-in"),
        ("mine.example.com", "90 ms", "yours"),
        ("registry-1.docker.io", "no answer", "Docker Hub"),
    ]);
    assert!(order[1].test.contains("DIFFERS"));
    assert_eq!(parse_certs(CERTS), [("harbor.lan".to_owned(), vec!["/etc/docker/certs.d/harbor.lan/ca.crt".to_owned()])]);
    assert!(parse_certs("No registry has certificates of its own (/etc/docker/certs.d).\n").is_empty());
}

#[test]
fn entering_measures_nothing_and_the_list_still_shows_the_mirrors_in_use() {
    let mut r = loaded();
    let ctx = entered(&mut r);
    assert_eq!(sent(&ctx), [json!({"cmd": "logins"}), json!({"cmd": "registryconfig"})]);
    assert_eq!(captured(&ctx), [["registry", "ls"]]);
    let text = render(&mut r, 103, 33);
    for part in ["mirror.lan", "focker.ir", "registry-1.docker.io", "Docker Hub", "Not measured yet"] {
        assert!(text.contains(part), "no {part}:\n{text}");
    }
}

#[test]
fn measuring_shows_the_order_with_the_engines_own_mirrors() {
    let mut r = loaded();
    assert_eq!(captured(&key(&mut r, 'T')), [["registry", "mirror", "order", "--test"]]);
    assert!(captured(&key(&mut r, 't')).is_empty(), "one at a time");
    event(&mut r, cmd("registries-order", ORDER));
    for size in [(63, 22), (103, 33)] {
        let text = render(&mut r, size.0, size.1);
        assert!(text.contains("41 ms") && text.contains("mirror.lan") && text.contains("mirrors off"), "{text}");
    }
    event(&mut r, json!({"type": "tui-cmd", "tag": "registries-order", "ok": false, "err": "no network\u{7}"}));
    let text = render(&mut r, 103, 33);
    assert!(text.contains("no network") && !text.contains('\u{7}'), "{text}");
}

#[test]
fn the_built_in_switch_needs_a_measurement_and_a_yes() {
    let mut r = loaded();
    assert!(asked(&key(&mut r, 'b')).0.is_empty());
    event(&mut r, cmd("registries-order", ORDER));
    let ctx = key(&mut r, 'b');
    assert!(ctx.output.is_empty());
    let argv = run_argv(&confirmed(&mut r, &asked(&ctx).0));
    assert!(argv.ends_with(&["registry", "mirror", "builtin", "on"].map(str::to_owned)), "{argv:?}");
}

#[test]
fn daemon_json_mirrors_are_added_and_removed_with_the_whole_list() {
    let mut r = loaded();
    assert_eq!(sent(&answered(&mut r, "mirror", &["https://m2.lan"])), [json!({"cmd": "setregistryconfig", "value": {"registry-mirrors": ["https://mirror.lan/", "https://m2.lan"]}})]);
    let ctx = key(&mut r, 'd');
    assert!(sent(&ctx).is_empty());
    assert_eq!(sent(&confirmed(&mut r, &asked(&ctx).0)), [json!({"cmd": "setregistryconfig", "value": {"registry-mirrors": []}})]);
    let mut unread = Registries::default();
    assert!(sent(&answered(&mut unread, "mirror", &["https://m2.lan"])).is_empty(), "nothing is saved over an unread list");
}

#[test]
fn signing_in_sends_the_secret_only_to_the_backend_and_it_is_typed_hidden() {
    let mut r = loaded();
    key(&mut r, '2');
    let ctx = key(&mut r, 'n');
    assert!(ctx.requests.iter().any(|q| matches!(q, Request::Prompt { fields, .. } if fields[2].secret)));
    let ctx = answered(&mut r, "login", &["", "ada", "pa ss "]);
    assert_eq!(sent(&ctx), [json!({"cmd": "login", "name": "https://index.docker.io/v1/", "value": {"username": "ada", "secret": "pa ss "}})]);
    assert!(!render(&mut r, 103, 33).contains("pa ss"));
    event(&mut r, json!({"type": "login", "server": "https://index.docker.io/v1/", "error": "Docker Hub didn't accept that."}));
    let text = render(&mut r, 80, 24);
    assert!(text.contains("didn't accept") && !text.contains('\u{1b}'), "{text}");
}

#[test]
fn signing_out_is_confirmed() {
    let mut r = loaded();
    key(&mut r, '2');
    let ctx = key(&mut r, 'd');
    assert!(sent(&ctx).is_empty() && asked(&ctx).1.contains("Docker Hub"));
    assert_eq!(sent(&confirmed(&mut r, "logout")), [json!({"cmd": "logout", "name": "https://index.docker.io/v1/"})]);
}

#[test]
fn a_web_sign_in_shows_the_address_and_code_and_copies_them() {
    let mut r = loaded();
    key(&mut r, '2');
    assert_eq!(sent(&answered(&mut r, "web", &["ghcr"])), [json!({"cmd": "weblogin", "name": "ghcr"})]);
    event(&mut r, json!({"type": "weblogin", "reg": "ghcr", "state": "code", "code": "AB12-CD34", "url": "https://github.com/login/device"}));
    let text = render(&mut r, 63, 22);
    assert!(text.contains("AB12-CD34") && text.contains("https://github.com/login/device"), "{text}");
    assert_eq!(key(&mut r, 'c').output, [Output::Copy("AB12-CD34".into())]);
    assert_eq!(key(&mut r, 'u').output, [Output::Copy("https://github.com/login/device".into())]);
    assert_eq!(sent(&press(&mut r, KeyCode::Enter)), [json!({"cmd": "webloginopen"})]);
    assert_eq!(sent(&press(&mut r, KeyCode::Esc)), [json!({"cmd": "weblogincancel"})]);
}

#[test]
fn ecr_asks_for_a_profile_then_sso_and_mfa() {
    let mut r = loaded();
    key(&mut r, '2');
    assert_eq!(sent(&answered(&mut r, "web", &["ecr"])), [json!({"cmd": "awsprofiles"})]);
    let ctx = event(&mut r, json!({"type": "awsprofiles", "items": ["dev", "prod"], "tool": true}));
    assert!(ctx.requests.iter().any(|q| matches!(q, Request::Prompt { .. })));
    assert_eq!(sent(&answered(&mut r, "profile", &["dev"])), [json!({"cmd": "weblogin", "name": "ecr", "value": {"profile": "dev"}})]);
    event(&mut r, json!({"type": "weblogin", "reg": "ecr", "state": "sso", "profile": "dev"}));
    assert_eq!(sent(&press(&mut r, KeyCode::Enter)), [json!({"cmd": "webloginsso", "name": "ecr", "value": {"profile": "dev"}})]);
    assert_eq!(sent(&answered(&mut r, "mfa", &["123456"])), [json!({"cmd": "webloginmfa", "name": "ecr", "value": {"code": "123456"}})]);
}

#[test]
fn trusting_runs_the_command_as_root_and_refuses_odd_hosts() {
    let mut r = loaded();
    let ctx = answered(&mut r, "trust", &["harbor.lan", "/tmp/ca.crt", "", ""]);
    let argv = run_argv(&ctx);
    assert!(argv.ends_with(&["registry", "trust", "harbor.lan", "--ca", "/tmp/ca.crt"].map(str::to_owned)), "{argv:?}");
    for bad in [["-x", "", "", ""], ["a b", "", "", ""], ["h.lan", "", "c.cert", ""]] {
        assert!(answered(&mut r, "trust", &bad).output.is_empty(), "{bad:?}");
    }
}

#[test]
fn removing_trust_and_insecure_registries_is_confirmed() {
    let mut r = loaded();
    key(&mut r, '3');
    let text = render(&mut r, 80, 24);
    assert!(text.contains("harbor.lan") && text.contains("registry.lan:5000"), "{text}");
    press(&mut r, KeyCode::Home);
    let ctx = key(&mut r, 'd');
    assert!(ctx.output.is_empty() && asked(&ctx).1.contains("harbor.lan"));
    let argv = run_argv(&confirmed(&mut r, "untrust"));
    assert!(argv.ends_with(&["registry", "rm", "harbor.lan"].map(str::to_owned)), "{argv:?}");
    let mut r = loaded();
    key(&mut r, '3');
    press(&mut r, KeyCode::Down);
    let ctx = key(&mut r, 'd');
    assert_eq!(sent(&confirmed(&mut r, &asked(&ctx).0)), [json!({"cmd": "setregistryconfig", "value": {"insecure-registries": []}})]);
    let ctx = answered(&mut r, "insecure", &["10.0.0.0/8"]);
    assert!(sent(&ctx).is_empty() && asked(&ctx).1.contains("without a verified certificate"));
    assert_eq!(sent(&confirmed(&mut r, "insecure")), [json!({"cmd": "setregistryconfig", "value": {"insecure-registries": ["registry.lan:5000", "10.0.0.0/8"]}})]);
}

#[test]
fn a_stopped_engine_is_said() {
    let mut r = Registries::default();
    event(&mut r, json!({"type": "state", "state": "stopped", "error": "no socket"}));
    assert!(render(&mut r, 80, 24).contains("not running"));
}

#[test]
fn snapshot() {
    window_snapshot("registries", "registries", &[config(), logins(), cmd("registries-ls", CERTS), cmd("registries-order", ORDER)], &[]);
}
