use serde_json::json;

use super::*;

fn ctx() -> Ctx {
    Ctx::default()
}

fn with_one(state: &str) -> Containers {
    let mut c = Containers::new();
    c.on_event("lists", &json!({"containers": [{"Id": "a", "Names": ["/web"], "State": state}]}), &mut ctx());
    c
}

#[test]
fn the_engines_sentence_becomes_a_short_age() {
    let short = |state, status| uptime(state, status).0;
    assert_eq!(short("running", "Up 3 hours (healthy)"), "3h");
    assert_eq!(short("running", "Up About an hour"), "1h");
    assert_eq!(short("running", "Up About a minute"), "1m");
    assert_eq!(short("running", "Up 5 months"), "5mo");
    assert_eq!(short("exited", "Exited (137) 5 minutes ago"), "exit 137");
    assert_eq!(short("created", "Created"), "created");
    assert!(uptime("running", "Up 2 days").1 > uptime("running", "Up 3 hours").1);
}

#[test]
fn secrets_are_known_by_name_and_by_address() {
    for name in ["POSTGRES_PASSWORD", "API_KEY", "github_token", "AUTHORIZATION", "DB_PWD"] {
        assert!(secret(name, "x"), "{name}");
    }
    assert!(secret("DATABASE_URL", "postgres://app:hunter2@db:5432/app"));
    assert!(!secret("DATABASE_URL", "postgres://db:5432/app"));
    assert!(!secret("PGDATA", "/var/lib/postgresql/data"));
}

#[test]
fn cpu_is_worked_out_between_two_samples() {
    let mut c = with_one("running");
    let sample = |total: u64, system: u64| json!({"id": "a", "stats": {"cpu_stats": {"cpu_usage": {"total_usage": total}, "system_cpu_usage": system}, "memory_stats": {"usage": 3000, "stats": {"inactive_file": 1000}}}});
    c.on_event("tui-stats", &sample(100, 1000), &mut ctx());
    assert!(c.usage["a"].cpu.is_empty());
    c.on_event("tui-stats", &sample(350, 2000), &mut ctx());
    assert_eq!(c.usage["a"].cpu.back(), Some(&25.0));
    assert_eq!(c.usage["a"].mem, 2000.0);
}

#[test]
fn only_running_containers_are_sampled_and_only_while_shown() {
    let mut c = with_one("exited");
    let mut out = ctx();
    c.enter(&mut out);
    assert!(out.output.is_empty());
    let mut c = with_one("running");
    let mut out = ctx();
    c.enter(&mut out);
    c.tick(&mut out);
    c.tick(&mut out);
    assert_eq!(out.output.len(), 2, "on showing, then every other second: {:?}", out.output);
}

#[test]
fn the_engines_probes_and_build_workers_are_not_listed() {
    let mut c = Containers::new();
    c.on_event("lists", &json!({"containers": [{"Id": "a", "Names": ["/buildx_buildkit_piri0"]}, {"Id": "b", "Names": ["/p"], "Labels": {"io.kiri.probe": "1"}}]}), &mut ctx());
    assert_eq!(c.count(), Some(0));
}

#[test]
fn actions_apply_to_those_they_fit() {
    let mut c = with_one("running");
    let mut out = ctx();
    c.on_key(KeyEvent::from(KeyCode::Char('s')), &mut out);
    assert!(out.output.is_empty(), "already running");
    c.on_key(KeyEvent::from(KeyCode::Char('p')), &mut out);
    assert_eq!(out.output.len(), 1);
    let mut c = with_one("paused");
    let mut out = ctx();
    c.on_key(KeyEvent::from(KeyCode::Char('p')), &mut out);
    assert!(format!("{:?}", out.output).contains("unpause"));
}

#[test]
fn files_are_browsed_by_name_and_only_the_answer_asked_for_is_taken() {
    let mut c = with_one("running");
    let mut out = ctx();
    c.on_key(KeyEvent::from(KeyCode::Enter), &mut out);
    c.on_key(KeyEvent::from(KeyCode::Char('8')), &mut out);
    let asked = format!("{:?}", out.output.last().unwrap());
    assert!(asked.contains("files") && asked.contains("web"), "{asked}");
    let entries = json!([{"name": "etc", "dir": true}, {"name": "x", "size": 3}]);
    c.on_event("files", &json!({"name": "other", "path": "/", "entries": entries}), &mut ctx());
    assert!(c.detail.as_ref().unwrap().files.loading);
    c.on_event("files", &json!({"name": "web", "path": "/", "entries": entries}), &mut ctx());
    let mut out = ctx();
    c.on_key(KeyEvent::from(KeyCode::Enter), &mut out);
    assert!(format!("{:?}", out.output).contains("/etc"));
    let mut out = ctx();
    c.on_key(KeyEvent::from(KeyCode::Backspace), &mut out);
    assert!(format!("{:?}", out.output).contains(r#""path\":\"/\""#), "{:?}", out.output);
}

#[test]
fn a_shell_is_only_for_a_running_container() {
    let mut out = ctx();
    with_one("exited").on_key(KeyEvent::from(KeyCode::Char('e')), &mut out);
    assert!(out.output.is_empty());
    let mut out = ctx();
    with_one("running").on_key(KeyEvent::from(KeyCode::Char('e')), &mut out);
    assert_eq!(out.output, [crate::tui::ctx::Output::External(crate::tui::ctx::External::Shell { id: "a".into(), name: "web".into() })]);
}
