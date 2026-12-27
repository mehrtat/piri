use serde_json::json;

use super::super::page::testing::*;
use super::*;
use crate::tui::ctx::{External, Output};

fn state(more: Value) -> Value {
    let mut e = json!({"type": "updatestate", "state": "package", "current": "0.6.5", "latest": "0.7.0", "error": null, "checked": 1});
    for (k, v) in more.as_object().into_iter().flatten() {
        e[k] = v.clone();
    }
    e
}

fn detected(out: &str) -> Value {
    json!({"type": "tui-cmd", "tag": "updates-package", "ok": true, "code": 0, "out": out, "err": ""})
}

fn forge() -> Value {
    json!({"type": "forgecheck", "manual": true, "installed": true, "current": "0.3.0", "latest": "0.3.1", "update_available": true,
        "notes": "Faster caches\u{1b}[2J", "notes_url": "https://github.com/mehrtat/piri/releases/tag/forge-0.3.1", "size": 3u64 << 20})
}

fn builder() -> Value {
    json!({"type": "nativebuild", "forge": {"installed": true, "version": "0.3.0"}})
}

fn loaded(package: &str) -> Updates {
    let mut u = Updates::default();
    for e in [detected(package), state(json!({})), builder(), forge()] {
        event(&mut u, e);
    }
    u
}

#[test]
fn the_package_is_read_and_each_gets_its_own_commands() {
    assert_eq!(parse_package("deb piri-lite\n"), Some(Package::Deb("piri-lite")));
    assert_eq!(parse_package("rpm piri\n"), Some(Package::Rpm("piri")));
    assert_eq!(parse_package("deb kiri-lite"), Some(Package::Deb("piri-lite")));
    assert_eq!(parse_package("arch piri-bin"), Some(Package::Arch));
    assert_eq!(parse_package("static /usr/local/bin/kiri"), Some(Package::Static { dir: "/usr/local/bin".into() }));
    let script = |p: &str| install_script(&parse_package(p).unwrap(), "0.7.0", "x86_64").unwrap();
    let deb = script("deb piri");
    assert!(deb.contains("https://github.com/mehrtat/piri/releases/download/v0.7.0") && deb.ends_with("sudo apt-get install ./piri_0.7.0_amd64.deb"), "{deb}");
    assert!(deb.find("sha256sum -c").unwrap() < deb.find("sudo").unwrap());
    assert!(script("rpm piri-lite").ends_with("sudo rpm -Uvh ./piri-lite-0.7.0-1.x86_64.rpm"));
    // The one without a window stays the one without a window.
    assert!(script("deb piri-tui").ends_with("sudo apt-get install ./piri-tui_0.7.0_amd64.deb"));
    assert!(script("rpm piri-tui").ends_with("sudo rpm -Uvh ./piri-tui-0.7.0-1.x86_64.rpm"));
    assert!(script("arch piri-bin").contains("makepkg -si"));
    assert!(script("static /opt/it's/kiri").contains(r"usr/bin/kiri-init '/opt/it'\''s/'"));
    assert!(install_script(&Package::Arch, "0.7.0", "riscv64").is_err());
}

#[test]
fn a_version_that_is_not_one_never_reaches_a_command() {
    for bad in ["1.2", "1.2.3; rm -rf /", "1.2.3$(x)", "", "v1.2.3", "1.2.3-", "1..3"] {
        assert!(!valid_version(bad), "{bad}");
    }
    assert!(valid_version("0.6.5") && valid_version("1.0.0-rc.1"));
    let mut u = loaded("deb piri");
    event(&mut u, state(json!({"latest": "9.9.9 && reboot"})));
    let ctx = key(&mut u, 'i');
    assert!(ctx.output.is_empty() && asked(&ctx).0.is_empty());
}

#[test]
fn the_commands_are_shown_copied_and_run_only_after_a_yes() {
    let mut u = loaded("deb piri");
    let text = render(&mut u, 103, 33);
    assert!(text.contains("0.7.0") && text.contains("releases/tag/v0.7.0") && text.contains("sudo apt-get install"), "{text}");
    let out = key(&mut u, 'y').output;
    assert!(matches!(&out[..], [Output::Copy(s)] if s.starts_with("set -e\n")), "{out:?}");
    let ctx = key(&mut u, 'i');
    assert!(ctx.output.is_empty());
    assert!(asked(&ctx).1.contains("sudo apt-get install ./piri_0.7.0_amd64.deb"), "{ctx:?}");
    let ran = confirmed(&mut u, "install").output;
    assert!(matches!(&ran[..], [Output::External(External::Run { argv })] if argv[..2] == ["sh", "-c"] && argv[2].contains("sha256sum")), "{ran:?}");
}

#[test]
fn up_to_date_failed_and_development_builds_offer_nothing() {
    for e in [state(json!({"latest": null})), state(json!({"state": "error", "latest": null, "error": "no network\u{7}"})), state(json!({"state": "dev", "latest": null}))] {
        let mut u = loaded("deb piri");
        event(&mut u, e);
        assert!(key(&mut u, 'i').output.is_empty() && confirmed(&mut u, "install").output.is_empty());
        let text = render(&mut u, 80, 24);
        assert!(!text.contains("apt-get") && !text.contains('\u{7}'), "{text}");
    }
}

#[test]
fn checking_is_on_a_key_or_on_opening_when_automatic() {
    let commands = |ctx: &Ctx| sent(ctx).iter().map(|c| c["cmd"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let mut u = Updates::default();
    let ctx = entered(&mut u);
    assert_eq!(commands(&ctx), ["nativebuild", "updatecheck", "forgecheck"]);
    assert!(ctx.output.iter().any(|o| matches!(o, Output::Capture { argv, .. } if argv[0] == "sh")));
    let mut u = Updates::default();
    event(&mut u, json!({"type": "prefs", "prefs": {"updateAuto": false}}));
    assert_eq!(commands(&entered(&mut u)), ["nativebuild"]);
    assert_eq!(commands(&key(&mut u, 'c')), ["updatecheck", "forgecheck"]);
    assert_eq!(sent(&key(&mut u, 'a')), [json!({"cmd": "setpref", "name": "updateAuto", "value": true})]);
}

#[test]
fn forge_updates_after_a_yes() {
    let mut u = loaded("deb piri");
    let text = render(&mut u, 103, 60);
    assert!(text.contains("0.3.1 (3.0 MB)") && text.contains("Faster caches") && !text.contains('\u{1b}'), "{text}");
    let ctx = key(&mut u, 'f');
    assert!(sent(&ctx).is_empty());
    assert_eq!(sent(&confirmed(&mut u, &asked(&ctx).0)), [json!({"cmd": "forgeupdate"})]);
    event(&mut u, json!({"type": "forgeupdated", "updated_to": "0.3.1", "ms": 5}));
    assert!(render(&mut u, 103, 60).contains("Forge is now 0.3.1"));
}

#[test]
fn snapshot() {
    window_snapshot("updates", "updates", &[detected("deb piri"), state(json!({})), builder(), forge()], &[]);
}
