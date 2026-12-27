use serde_json::json;

use super::super::page::testing::*;
use super::*;
use crate::tui::ctx::{External, Output};

fn doctor() -> Value {
    let out = json!({"ok": false, "checks": [
        {"name": "engine", "status": "ok", "detail": "Piri 0.6.5"},
        {"name": "docker", "status": "warn", "detail": "context `default`: run `docker context use piri`"},
        {"name": "storage", "status": "fail", "detail": "the store is read-only\u{1b}[2J: remount the drive read-write"}]});
    json!({"type": "tui-cmd", "tag": "diagnostics-doctor", "ok": false, "code": 1, "out": out.to_string(), "err": ""})
}

fn log(part: &str, times: &[(u8, &str, &str)]) -> Value {
    let lines: Vec<Value> = times
        .iter()
        .map(|(s, level, msg)| json!({"time": format!("2026-12-27T10:00:{s:02}Z"), "level": level, "part": "daemon", "msg": msg, "fields": {"id": "a1"}}))
        .collect();
    json!({"type": "diaglogs", "part": part, "op": "", "lines": lines})
}

fn crashes() -> Value {
    json!({"type": "diagcrashes", "crashes": [{"name": "crash-1.json", "time": "2026-12-26T09:00:00Z", "part": "daemon",
        "message": "index out of bounds", "location": "x.rs:1", "sent": false, "sending": false, "id": "", "text": "at x.rs:1\nstack\u{7}"}]})
}

fn loaded() -> Diagnostics {
    let mut d = Diagnostics::default();
    d.visible = true;
    event(&mut d, doctor());
    event(&mut d, crashes());
    d
}

#[test]
fn entering_runs_doctor_once_and_reads_logs_and_crashes() {
    let mut d = Diagnostics::default();
    let ctx = entered(&mut d);
    assert!(ctx.output.iter().any(|o| matches!(o, Output::Capture { argv, .. } if argv[1..] == ["doctor", "--json"])));
    assert_eq!(sent(&ctx), [json!({"cmd": "diaglogs", "name": "", "id": "", "value": {"errors": false, "n": 500}}), json!({"cmd": "diagcrashes"})]);
    event(&mut d, doctor());
    assert!(!entered(&mut d).output.iter().any(|o| matches!(o, Output::Capture { .. })));
}

#[test]
fn what_failed_comes_first_with_its_fix() {
    let mut d = loaded();
    for size in [(63, 22), (103, 33)] {
        let text = render(&mut d, size.0, size.1);
        assert!(text.contains("1 failed, 1 warnings, 1 fine") && text.contains("remount") && !text.contains('\u{1b}'), "{text}");
        assert!(text.find("storage").unwrap() < text.find("engine").unwrap(), "{text}");
    }
    event(&mut d, json!({"type": "tui-cmd", "tag": "diagnostics-doctor", "ok": false, "out": "", "err": "could not run piri"}));
    assert!(render(&mut d, 80, 24).contains("could not run piri"));
}

#[test]
fn only_newer_log_lines_are_added_and_the_search_owns_the_keys() {
    let mut d = loaded();
    key(&mut d, '2');
    event(&mut d, log("", &[(1, "info", "started"), (2, "error", "pull failed\u{1b}]0;x\u{7}")]));
    render(&mut d, 103, 33);
    event(&mut d, log("", &[(1, "info", "started"), (2, "error", "pull failed\u{1b}]0;x\u{7}"), (3, "info", "again")]));
    let text = render(&mut d, 103, 33);
    assert_eq!(text.matches("started").count(), 1, "{text}");
    assert!(text.contains("again") && text.contains("id=a1") && !text.contains('\u{7}'), "{text}");
    key(&mut d, '/');
    let ctx = key(&mut d, 'p');
    assert!(ctx.output.is_empty(), "p is a letter of the search");
    press(&mut d, KeyCode::Esc);
    assert_eq!(sent(&key(&mut d, 'p'))[0]["name"], "daemon");
    event(&mut d, log("", &[(9, "info", "stale")]));
    assert!(!render(&mut d, 103, 33).contains("stale"));
}

#[test]
fn levels_narrow_and_following_polls_only_while_shown() {
    let mut d = loaded();
    key(&mut d, '2');
    key(&mut d, 'l');
    key(&mut d, 'l');
    assert_eq!(sent(&key(&mut d, 'l'))[0]["value"]["errors"], true);
    event(&mut d, log("", &[(1, "warn", "only a warning"), (2, "error", "broken")]));
    let text = render(&mut d, 103, 33);
    assert!(text.contains("broken") && !text.contains("only a warning"), "{text}");
    let mut ctx = Ctx::default();
    d.tick(&mut ctx);
    d.tick(&mut ctx);
    assert_eq!(sent(&ctx).len(), 1);
    d.leave(&mut Ctx::default());
    let mut ctx = Ctx::default();
    d.tick(&mut ctx);
    d.tick(&mut ctx);
    assert!(ctx.output.is_empty());
}

#[test]
fn the_journal_is_read_with_sudo_after_a_yes() {
    let mut d = loaded();
    key(&mut d, '2');
    let ctx = key(&mut d, 'J');
    assert!(ctx.output.is_empty());
    let out = confirmed(&mut d, &asked(&ctx).0);
    assert!(matches!(&out.output[..], [Output::External(External::Run { argv })] if argv.ends_with(&["journalctl", "-u", "kiri", "-n", "500", "-e"].map(str::to_owned))), "{out:?}");
}

#[test]
fn nothing_is_sent_without_a_yes() {
    let mut d = loaded();
    key(&mut d, '3');
    let ctx = key(&mut d, 's');
    assert!(sent(&ctx).is_empty() && asked(&ctx).1.contains("Piri Cloud"));
    assert_eq!(sent(&confirmed(&mut d, "send-crash")), [json!({"cmd": "diagsendcrash", "name": "crash-1.json"})]);
    assert!(sent(&key(&mut d, 'S')).is_empty());
    let ctx = answered(&mut d, "send", &["yes"]);
    assert!(sent(&ctx).is_empty() && asked(&ctx).1.contains("your containers"));
    assert_eq!(sent(&confirmed(&mut d, "send-report")), [json!({"cmd": "diagsend", "value": {"containers": true}})]);
    assert!(sent(&answered(&mut d, "send", &["maybe"])).is_empty());
}

#[test]
fn a_report_is_written_and_its_path_copied_and_a_crash_read() {
    let mut d = loaded();
    key(&mut d, '3');
    assert_eq!(sent(&answered(&mut d, "write", &["no"])), [json!({"cmd": "diagreport", "value": {"containers": false}})]);
    event(&mut d, json!({"type": "diagreport", "path": "~/piri-report.zip"}));
    assert!(render(&mut d, 80, 24).contains("~/piri-report.zip"));
    assert_eq!(key(&mut d, 'y').output, [Output::Copy("~/piri-report.zip".into())]);
    press(&mut d, KeyCode::Enter);
    let text = render(&mut d, 103, 33);
    assert!(text.contains("at x.rs:1") && !text.contains('\u{7}'), "{text}");
    press(&mut d, KeyCode::Esc);
    assert!(render(&mut d, 103, 33).contains("index out of bounds"));
}

#[test]
fn snapshot() {
    window_snapshot("diagnostics", "diagnostics", &[doctor(), crashes()], &[]);
}
