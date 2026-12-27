use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Value, json};

use super::*;
use crate::tui::app::App;
use crate::tui::ctx::{External, Output, Request};
use crate::tui::theme::Depth;

const THEME: Theme = Theme { depth: Depth::Ansi256, ascii: false };

const YAML: &str = "services:\n  web:\n    image: nginx:alpine # front\n    ports:\n      - \"8080:80\"\n  db:\n    image: postgres:17\n    environment:\n      POSTGRES_PASSWORD: hunter2\n      POSTGRES_USER: ${DB_USER}\n      - API_TOKEN=abc123\n      DATABASE_URL: postgres://app:s3cret@db:5432/app\n      TLS_PRIVATE_KEY: |\n        line-one-of-the-key\n        line-two\n      PGDATA: /data\n";

fn projects() -> Value {
    let service = |name: &str, image: &str, ports: Value, depends: Value| json!({"name": name, "image": image, "build": "", "ports": ports, "volumes": [], "depends": depends, "networks": [], "kinds": []});
    let member = |svc: &str, id: &str, state: &str| json!({"service": svc, "id": id, "name": format!("shop-{svc}-1"), "image": "x", "state": state, "status": "", "created": 1});
    json!({"type": "composeprojects", "logos": {}, "projects": [
        {"name": "shop", "dir": "/srv/shop", "files": ["/srv/shop/compose.yaml"],
         "services": [service("db", "postgres:17", json!([]), json!([])), service("web", "nginx:alpine", json!(["8080:80"]), json!(["db"]))],
         "containers": [member("db", "d1", "running"), member("web", "w1", "exited")],
         "warn": null, "namewarn": null, "namefolder": null, "networks": ["shop_default"], "readable": true, "error": null, "byname": null, "fresh": false},
        {"name": "old\u{1b}[2J", "dir": "/srv/old", "files": ["/srv/old/compose.yaml"], "services": [], "containers": [],
         "warn": null, "namewarn": null, "readable": false, "error": "line 3: mapping key \"image\" already defined", "errkey": null, "fresh": true},
    ]})
}

fn file(text: &str, hash: &str) -> Value {
    json!({"type": "composefile", "name": "shop", "path": "/srv/shop/compose.yaml", "text": text, "hash": hash, "mtime": 5, "restore": false, "back": false})
}

fn vars(values: Value) -> Value {
    json!({"type": "composevars", "name": "shop", "vars": values, "names": [{"name": "DB_USER", "required": false, "default": true}, {"name": "DB_PASSWORD", "required": true, "default": false}], "text": null})
}

fn screen() -> Compose {
    let mut c = Compose { has_cli: || true, ..Compose::default() };
    c.enter(&mut Ctx::default());
    c.on_event("composeprojects", &projects(), &mut Ctx::default());
    c
}

/// The open project with its file and variables read.
fn opened() -> Compose {
    let mut c = screen();
    press(&mut c, KeyCode::Enter);
    c.on_event("composefile", &file(YAML, "h1"), &mut Ctx::default());
    c.on_event("composevars", &vars(json!({})), &mut Ctx::default());
    c
}

fn press(c: &mut Compose, code: KeyCode) -> Ctx {
    let mut ctx = Ctx::default();
    c.on_key(KeyEvent::from(code), &mut ctx);
    ctx
}

fn key(c: &mut Compose, ch: char) -> Ctx {
    press(c, KeyCode::Char(ch))
}

fn event(c: &mut Compose, value: Value) -> Ctx {
    let mut ctx = Ctx::default();
    let kind = value["type"].as_str().unwrap().to_owned();
    c.on_event(&kind, &value, &mut ctx);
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

/// The dialog asked for, and says yes to it.
fn yes(c: &mut Compose, asked: &Ctx) -> Ctx {
    let tag = asked.requests.iter().find_map(|r| match r {
        Request::Confirm { tag, .. } => Some(tag.clone()),
        _ => None,
    });
    let mut ctx = Ctx::default();
    c.on_confirm(&tag.expect("a question first"), &mut ctx);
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

fn draw(c: &mut Compose, width: u16, height: u16) -> String {
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    c.render(area, &mut buf, &THEME, true);
    buf.content.chunks(width as usize).map(|row| row.iter().map(|c| c.symbol()).collect::<String>().trim_end().to_owned()).collect::<Vec<_>>().join("\n")
}

/// Answers the plan asked for last.
fn planned(c: &mut Compose, steps: Value) {
    let seq = c.open.as_ref().unwrap().seq;
    event(c, json!({"type": "composeplan", "name": "shop", "seq": seq, "steps": steps, "services": [], "runs": false, "warn": null, "namewarn": null}));
}

fn changed() -> Value {
    json!([{"n": "web", "act": "chg", "what": ["image"], "from": "nginx:alpine", "to": "nginx:1.29"}, {"n": "cache", "act": "add", "what": [], "from": "", "to": "redis:8"},
           {"n": "old", "act": "rm", "what": [], "from": "alpine", "to": ""}, {"n": "db", "act": "same", "what": [], "from": "postgres:17", "to": "postgres:17"}])
}

#[test]
fn projects_are_listed_with_their_state() {
    let mut c = screen();
    assert_eq!(c.count(), Some(2));
    let text = draw(&mut c, 103, 33);
    assert!(text.contains("shop") && text.contains("1/2 running") && text.contains("not created"), "{text}");
    assert!(!text.contains('\u{1b}') && text.contains("old?[2J"), "{text}");
}

#[test]
fn a_failed_reading_keeps_the_list_and_says_why() {
    let mut c = screen();
    event(&mut c, json!({"type": "composeprojects", "error": "No engine answers", "projects": []}));
    assert_eq!(c.count(), Some(2));
    assert!(draw(&mut c, 80, 24).contains("No engine answers"));
}

#[test]
fn loading_empty_and_stopped_are_shown() {
    let mut c = Compose { has_cli: || true, ..Compose::default() };
    assert!(draw(&mut c, 63, 22).contains("Reading Compose projects"));
    event(&mut c, json!({"type": "composeprojects", "projects": []}));
    assert!(draw(&mut c, 63, 22).contains("n opens a compose file"));
    event(&mut c, json!({"type": "state", "state": "stopped", "error": "connection refused"}));
    assert!(draw(&mut c, 63, 22).contains("The engine is stopped. connection refused"));
}

#[test]
fn a_file_is_opened_by_its_typed_path() {
    let mut c = screen();
    let ctx = key(&mut c, 'n');
    assert!(matches!(&ctx.requests[0], Request::Prompt { tag, .. } if tag == "compose-open"));
    let mut ctx = Ctx::default();
    c.on_prompt("compose-open", vec![" ~/blog/compose.yaml ".into()], &mut ctx);
    assert_eq!(sent(&ctx), [json!({"cmd": "composeopen", "path": "~/blog/compose.yaml"})]);
    let ctx = event(&mut c, json!({"type": "composeopened", "error": "pick a .yaml or .yml compose file"}));
    assert!(toasts(&ctx).contains("pick a .yaml"));
    let ctx = event(&mut c, json!({"type": "composeopened", "name": "shop"}));
    assert_eq!(sent(&ctx), [json!({"cmd": "composeprojects"})]);
    let ctx = event(&mut c, projects());
    assert!(sent(&ctx).contains(&json!({"cmd": "composefile", "name": "shop"})));
    assert!(c.inside && c.open.as_ref().unwrap().name == "shop");
}

#[test]
fn the_project_is_stopped_through_compose_and_a_service_on_its_containers() {
    let mut c = screen();
    assert_eq!(sent(&key(&mut c, 'S')), [json!({"cmd": "composeaction", "name": "shop", "value": {"action": "stop"}})]);
    assert!(draw(&mut c, 103, 33).contains("stopping"));
    event(&mut c, json!({"type": "composeaction", "name": "shop", "done": true}));
    assert!(!draw(&mut c, 103, 33).contains("stopping"));
    let mut c = opened();
    key(&mut c, 'j');
    assert_eq!(sent(&key(&mut c, 'S')), [json!({"cmd": "container", "action": "stop", "id": "d1"})]);
    key(&mut c, 'j');
    assert_eq!(sent(&key(&mut c, 's')), [json!({"cmd": "container", "action": "start", "id": "w1"})]);
    assert_eq!(sent(&key(&mut c, 'r')), [json!({"cmd": "container", "action": "restart", "id": "w1"})]);
}

#[test]
fn an_action_that_fails_is_shown_in_full() {
    let mut c = opened();
    let ctx = event(&mut c, json!({"type": "composeaction", "name": "shop", "error": "port is already allocated"}));
    assert!(toasts(&ctx).contains("port is already allocated"));
    assert!(draw(&mut c, 103, 33).contains("port is already allocated"));
}

#[test]
fn down_asks_first_and_says_what_is_lost() {
    let mut c = screen();
    let asked = key(&mut c, 'd');
    assert!(sent(&asked).is_empty());
    let q = question(&asked);
    assert!(q.contains("2 container(s)") && q.contains("Volumes and the compose file stay") && q.contains("variables saved for it are deleted"), "{q}");
    assert_eq!(sent(&yes(&mut c, &asked)), [json!({"cmd": "composeaction", "name": "shop", "value": {"action": "remove"}})]);
    // A service: only its containers.
    let mut c = opened();
    key(&mut c, 'j');
    let asked = key(&mut c, 'd');
    assert!(sent(&asked).is_empty());
    assert_eq!(sent(&yes(&mut c, &asked)), [json!({"cmd": "container", "action": "remove", "id": "d1"})]);
    // An edit goes with the project.
    let mut c = opened();
    c.on_edited("file:shop", "services: {}\n".into(), &mut Ctx::default());
    press(&mut c, KeyCode::Esc);
    assert!(question(&key(&mut c, 'd')).contains("The edit not applied yet is lost."));
}

#[test]
fn a_yes_to_another_question_does_nothing() {
    let mut c = screen();
    let first = key(&mut c, 'd');
    let _second = key(&mut c, 'd');
    assert!(sent(&yes(&mut c, &first)).is_empty());
}

#[test]
fn only_a_project_without_containers_is_forgotten() {
    let mut c = screen();
    let ctx = key(&mut c, 'F');
    assert!(ctx.requests.iter().all(|r| !matches!(r, Request::Confirm { .. })));
    key(&mut c, 'j');
    let asked = key(&mut c, 'F');
    assert!(question(&asked).contains("The file stays: /srv/old/compose.yaml"));
    assert_eq!(sent(&yes(&mut c, &asked)), [json!({"cmd": "composeforget", "name": "old\u{1b}[2J"})]);
}

#[test]
fn pull_asks_the_engine_for_each_image_and_follows_it() {
    let mut c = screen();
    assert_eq!(sent(&key(&mut c, 'p')), [json!({"cmd": "pull", "name": "nginx:alpine"}), json!({"cmd": "pull", "name": "postgres:17"})]);
    press(&mut c, KeyCode::Enter);
    event(&mut c, json!({"type": "pull", "state": "progress", "name": "postgres:17", "got": 45, "total": 100}));
    assert!(draw(&mut c, 103, 33).contains("pulling 45%"));
    assert_eq!(c.on_quit().unwrap(), "The pull of nginx:alpine, postgres:17 is not finished: it stops.");
    let asked = key(&mut c, 'c');
    assert!(sent(&asked).is_empty() && question(&asked).contains("postgres:17"));
    event(&mut c, json!({"type": "pull", "state": "done", "name": "nginx:alpine"}));
    assert_eq!(sent(&yes(&mut c, &asked)), [json!({"cmd": "cancelpull", "name": "postgres:17"})], "the other is done by now");
    let ctx = event(&mut c, json!({"type": "pull", "state": "done", "name": "postgres:17", "error": "not found"}));
    assert!(toasts(&ctx).contains("not found"));
    assert!(!draw(&mut c, 103, 33).contains("pulling 45%"));
}

#[test]
fn one_service_is_brought_up_by_compose_only_without_piri_variables() {
    let mut c = opened();
    event(&mut c, json!({"type": "lists", "containers": [{"Id": "d1", "State": "running", "Labels": {"com.docker.compose.project": "shop", "com.docker.compose.project.environment_file": "/srv/shop/prod.env"}}]}));
    key(&mut c, 'j');
    key(&mut c, 'j');
    let asked = key(&mut c, 'u');
    assert!(asked.output.is_empty());
    let ctx = yes(&mut c, &asked);
    let Output::External(External::Run { argv }) = &ctx.output[0] else { panic!("{:?}", ctx.output) };
    assert_eq!(&argv[1..], ["compose", "-p", "shop", "--project-directory", "/srv/shop", "-f", "/srv/shop/compose.yaml", "--env-file", "/srv/shop/prod.env", "up", "-d", "web"]);
    event(&mut c, vars(json!({"DB_USER": "x"})));
    let ctx = key(&mut c, 'u');
    assert!(ctx.output.is_empty() && toasts(&ctx).contains("use u on all services"), "{}", toasts(&ctx));
}

#[test]
fn up_shows_the_plan_and_applies_only_after_a_yes() {
    let mut c = opened();
    let ctx = key(&mut c, 'u');
    assert_eq!(sent(&ctx), [json!({"cmd": "composeplan", "name": "shop", "value": {"text": YAML, "seq": 1}})]);
    assert!(toasts(&key(&mut c, 'a')).contains("Wait for the plan"));
    planned(&mut c, json!([{"n": "db", "act": "same", "what": [], "from": "a", "to": "a"}]));
    let asked = key(&mut c, 'a');
    assert!(sent(&asked).is_empty());
    let q = question(&asked);
    assert!(q.contains("The file is not changed.") && q.contains("No change is expected."), "{q}");
    assert_eq!(sent(&yes(&mut c, &asked)), [json!({"cmd": "composeapply", "name": "shop", "value": {"text": YAML, "base": "h1", "mtime": 5}})]);
}

#[test]
fn an_edit_is_planned_shown_and_applied() {
    let mut c = opened();
    let ctx = key(&mut c, 'e');
    assert!(matches!(&ctx.output[0], Output::External(External::Edit { tag, text, suffix: ".yaml", .. }) if tag == "file:shop" && text == YAML));
    let edited = YAML.replace("nginx:alpine", "nginx:1.29");
    let mut ctx = Ctx::default();
    c.on_edited("file:shop", edited.clone(), &mut ctx);
    assert_eq!(sent(&ctx), [json!({"cmd": "composeplan", "name": "shop", "value": {"text": edited, "seq": 1}})]);
    // An answer to an older question is not this draft's plan.
    event(&mut c, json!({"type": "composeplan", "name": "shop", "seq": 99, "steps": []}));
    assert!(c.open.as_ref().unwrap().plan.is_none());
    planned(&mut c, changed());
    let text = draw(&mut c, 103, 33);
    for line in ["~ web changes: image, nginx:alpine to nginx:1.29", "+ cache new: redis:8", "- old removed", "= db unchanged", "Nothing is written yet"] {
        assert!(text.contains(line), "{line}: {text}");
    }
    let asked = key(&mut c, 'a');
    let q = question(&asked);
    assert!(q.contains("Writes /srv/shop/compose.yaml") && q.contains("Add: cache") && q.contains("Recreate: web") && q.contains("Remove: old") && q.contains("is lost"), "{q}");
    assert_eq!(sent(&yes(&mut c, &asked)), [json!({"cmd": "composeapply", "name": "shop", "value": {"text": edited, "base": "h1", "mtime": 5}})]);
    event(&mut c, json!({"type": "composeapply", "name": "shop", "svc": ["web"], "state": "recreating"}));
    event(&mut c, json!({"type": "composeapply", "name": "shop", "line": " Container shop-web-1 \u{1b}[1mRecreate"}));
    let text = draw(&mut c, 103, 33);
    assert!(text.contains("Applying") && text.contains("recreating") && !text.contains('\u{1b}'), "{text}");
    assert_eq!(c.on_quit().unwrap(), "The Apply of shop is not finished: it may stop half-way.");
    let asked = key(&mut c, 'c');
    assert!(sent(&asked).is_empty() && question(&asked).contains("stays changed"));
    assert_eq!(sent(&yes(&mut c, &asked)), [json!({"cmd": "composecancel", "name": "shop"})]);
    let ctx = event(&mut c, json!({"type": "composeapply", "name": "shop", "done": true, "ok": true, "failed": [], "hash": "h2"}));
    assert!(toasts(&ctx).contains("Applied shop"));
    assert!(sent(&ctx).contains(&json!({"cmd": "composefile", "name": "shop"})));
    let o = c.open.as_ref().unwrap();
    assert!(o.draft.is_none() && o.file.as_ref().unwrap().text == edited && o.file.as_ref().unwrap().hash == "h2");
}

#[test]
fn how_an_apply_ended_is_told() {
    let run = |done: Value| {
        let mut c = opened();
        c.on_edited("file:shop", format!("{YAML}# x\n"), &mut Ctx::default());
        planned(&mut c, changed());
        let asked = key(&mut c, 'a');
        yes(&mut c, &asked);
        let ctx = event(&mut c, done);
        let kept = c.open.as_ref().unwrap().draft.is_some();
        (toasts(&ctx), draw(&mut c, 103, 33), kept)
    };
    let base = |extra: Value| {
        let mut all = json!({"type": "composeapply", "name": "shop", "done": true, "ok": false});
        all.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        all
    };
    let (_, text, kept) = run(base(json!({"saved": true, "error": "port is already allocated", "hash": "h2"})));
    assert!(text.contains("saved, but not applied") && text.contains("port is already allocated") && !kept, "{text}");
    let (_, text, kept) = run(base(json!({"conflict": true, "error": "The file changed outside Piri", "hash": "h9"})));
    assert!(text.contains("Nothing written: the file changed") && kept, "{text}");
    let (toast, _, kept) = run(base(json!({"cancelled": true, "changed": ["web"], "saved": true, "hash": "h2", "error": "Apply cancelled"})));
    assert!(toast.contains("Already changed: web") && !kept, "{toast}");
    let (toast, text, _) = run(base(json!({"ok": true, "failed": [{"svc": "db", "status": "Exited (1)", "id": "d9"}], "hash": "h2"})));
    assert!(toast.contains("db: Exited (1)") && text.contains("stopped right after"), "{toast}");
    let (_, text, kept) = run(base(json!({"busy": true, "error": "shop is already being applied"})));
    assert!(text.contains("already being applied") && kept, "{text}");
}

#[test]
fn a_file_changed_underneath_is_not_written_over_unasked() {
    let mut c = opened();
    c.on_edited("file:shop", format!("{YAML}# x\n"), &mut Ctx::default());
    planned(&mut c, changed());
    event(&mut c, file("services: {}\n", "h9"));
    planned(&mut c, changed());
    let ctx = key(&mut c, 'a');
    assert!(ctx.requests.iter().all(|r| !matches!(r, Request::Confirm { .. })), "{:?}", ctx.requests);
    assert!(toasts(&ctx).contains("changed outside"));
    let ctx = key(&mut c, 'K');
    assert_eq!(sent(&ctx)[0]["cmd"], "composeplan");
    planned(&mut c, changed());
    let asked = key(&mut c, 'a');
    assert_eq!(sent(&yes(&mut c, &asked))[0]["value"]["base"], "h9");
}

#[test]
fn a_plan_that_went_stale_before_the_yes_applies_nothing() {
    let mut c = opened();
    key(&mut c, 'u');
    planned(&mut c, changed());
    let asked = key(&mut c, 'a');
    event(&mut c, file("services: {}\n", "h9"));
    assert!(sent(&yes(&mut c, &asked)).iter().all(|v| v["cmd"] != "composeapply"));
}

#[test]
fn an_edit_outlives_opening_another_project() {
    let mut c = opened();
    c.on_edited("file:shop", "services: {}\n".into(), &mut Ctx::default());
    press(&mut c, KeyCode::Esc);
    key(&mut c, 'j');
    press(&mut c, KeyCode::Enter);
    assert!(c.open.as_ref().unwrap().name != "shop" && c.open.as_ref().unwrap().draft.is_none());
    assert_eq!(c.on_quit().unwrap(), "The edit of shop is not applied: it is lost.");
    press(&mut c, KeyCode::Esc);
    key(&mut c, 'k');
    press(&mut c, KeyCode::Enter);
    assert_eq!(c.open.as_ref().unwrap().draft.as_ref().unwrap().text, "services: {}\n");
    let asked = key(&mut c, 'X');
    assert!(question(&asked).contains("lost"));
    yes(&mut c, &asked);
    assert!(c.open.as_ref().unwrap().draft.is_none());
    assert_eq!(c.on_quit(), None);
}

#[test]
fn an_error_points_at_its_line() {
    let mut c = opened();
    c.on_edited("file:shop", YAML.to_owned() + "  bad\n", &mut Ctx::default());
    let seq = c.open.as_ref().unwrap().seq;
    event(&mut c, json!({"type": "composeplan", "name": "shop", "seq": seq, "error": {"line": 9, "text": "could not find expected ':'"}}));
    let text = draw(&mut c, 103, 33);
    assert!(text.contains("Line 9: could not find expected ':'") && text.contains("9>      POSTGRES_PASSWORD"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    assert!(toasts(&key(&mut c, 'a')).contains("Fix the error"));
    key(&mut c, '3');
    let text = draw(&mut c, 63, 22);
    assert!(text.contains("Line 9:") && text.contains("9>      POSTGRES_PASSWORD"), "scrolled to it: {text}");
}

#[test]
fn secrets_in_the_file_are_covered_until_asked_for() {
    let mut c = opened();
    key(&mut c, '3');
    let text = draw(&mut c, 103, 40);
    for hidden in ["hunter2", "abc123", "s3cret", "line-one-of-the-key", "line-two"] {
        assert!(!text.contains(hidden), "{hidden}: {text}");
    }
    for shown in ["nginx:alpine", "# front", "\"8080:80\"", "${DB_USER}", "PGDATA: /data", "POSTGRES_PASSWORD: ••••••••"] {
        assert!(text.contains(shown), "{shown}: {text}");
    }
    let ctx = key(&mut c, 'y');
    let Output::Copy(copied) = &ctx.output[0] else { panic!() };
    assert!(!copied.contains("hunter2"), "what is copied is what is shown");
    key(&mut c, 'x');
    assert!(draw(&mut c, 103, 40).contains("hunter2"));
    assert!(matches!(&key(&mut c, 'y').output[0], Output::Copy(t) if t == YAML));
}

#[test]
fn variables_are_masked_edited_and_saved_after_a_yes() {
    let mut c = opened();
    event(&mut c, vars(json!({"DB_PASSWORD": "pw1", "REGION": "eu"})));
    key(&mut c, '5');
    let text = draw(&mut c, 103, 33);
    assert!(!text.contains("pw1") && text.contains("••••••••") && text.contains("eu") && text.contains("has a default"), "{text}");
    let ctx = key(&mut c, 'e');
    assert!(matches!(&ctx.output[0], Output::External(External::Edit { tag, suffix: ".env", .. }) if tag == "vars:shop"));
    let edited = "# mine\nexport DB_PASSWORD=\"pw 2\"\n";
    let mut asked = Ctx::default();
    c.on_edited("vars:shop", edited.into(), &mut asked);
    assert!(sent(&asked).is_empty());
    let q = question(&asked);
    assert!(q.contains("plain text") && q.contains("Deleted: REGION"), "{q}");
    // Not saved after all: the editor opens on what was typed.
    assert!(matches!(&key(&mut c, 'e').output[0], Output::External(External::Edit { text, .. }) if text == edited));
    let mut asked = Ctx::default();
    c.on_edited("vars:shop", edited.into(), &mut asked);
    assert_eq!(sent(&yes(&mut c, &asked)), [json!({"cmd": "composevars", "name": "shop", "value": {"vars": {"DB_PASSWORD": "pw 2"}, "text": edited}})]);
    let ctx = event(&mut c, vars(json!({"DB_PASSWORD": "pw 2"})));
    assert!(toasts(&ctx).contains("Variables saved"));
    assert!(c.open.as_ref().unwrap().typed_vars.is_none());
}

#[test]
fn an_editor_closed_without_a_word_saves_nothing() {
    let mut c = opened();
    let mut ctx = Ctx::default();
    c.on_edited("vars:shop", "# One NAME=value per line.\n".into(), &mut ctx);
    assert!(ctx.output.is_empty() && toasts(&ctx) == "No changes");
}

#[test]
fn restore_asks_first() {
    let mut c = opened();
    assert!(toasts(&key(&mut c, 'z')).contains("Nothing to put back"));
    let mut with = file(YAML, "h1");
    with["restore"] = true.into();
    event(&mut c, with);
    let asked = key(&mut c, 'z');
    assert!(sent(&asked).is_empty() && question(&asked).contains("Writes /srv/shop/compose.yaml"));
    assert_eq!(sent(&yes(&mut c, &asked)), [json!({"cmd": "composerestore", "name": "shop"})]);
}

#[test]
fn logs_are_combined_coloured_filtered_and_grow() {
    let mut c = opened();
    let ctx = key(&mut c, '2');
    assert_eq!(sent(&ctx), [json!({"cmd": "composelogs", "name": "shop"})]);
    let line = |svc: &str, n: u8, text: &str| json!({"svc": svc, "t": format!("2026-12-26T08:00:0{n}.0Z"), "text": text});
    event(&mut c, json!({"type": "composelogs", "name": "shop", "lines": [line("db", 1, "ready"), line("web", 2, "GET /\u{1b}]0;title\u{7} \u{1b}[2Jdone")]}));
    let text = draw(&mut c, 103, 33);
    assert!(text.contains("db  08:00:01 ready") && text.contains("web 08:00:02 GET / done"), "{text}");
    // The next reading repeats what was there: only the new line is added.
    for _ in 0..LOG_EVERY {
        c.tick(&mut Ctx::default());
    }
    assert_eq!(c.open.as_ref().unwrap().logs_wait, 1);
    event(&mut c, json!({"type": "composelogs", "name": "shop", "lines": [line("web", 2, "GET /\u{1b}]0;title\u{7} \u{1b}[2Jdone"), line("db", 3, "checkpoint")]}));
    assert_eq!(c.open.as_ref().unwrap().logs.len(), 3);
    key(&mut c, 'v');
    let text = draw(&mut c, 103, 33);
    assert!(text.contains("checkpoint") && !text.contains("GET /"), "{text}");
    key(&mut c, 'v');
    assert!(draw(&mut c, 103, 33).contains("GET /"));
}

#[test]
fn without_a_docker_cli_it_says_so_and_still_stops_containers() {
    let mut c = Compose { has_cli: || false, ..Compose::default() };
    c.enter(&mut Ctx::default());
    c.on_event("composeprojects", &projects(), &mut Ctx::default());
    assert!(draw(&mut c, 80, 24).contains("No docker CLI"));
    assert_eq!(sent(&key(&mut c, 'S')), [json!({"cmd": "container", "action": "stop", "id": "d1"})]);
    for k in ['d', 'u'] {
        let ctx = key(&mut c, k);
        assert!(ctx.output.is_empty() && toasts(&ctx).contains("No docker CLI"), "{k}");
    }
}

#[test]
fn every_tab_draws_at_both_sizes() {
    let mut c = opened();
    key(&mut c, 'u');
    planned(&mut c, changed());
    for tab in '1'..='5' {
        key(&mut c, tab);
        for (w, h) in [(63, 22), (103, 33), (140, 40), (30, 8)] {
            draw(&mut c, w, h);
        }
    }
    let narrow = draw(&mut c, 63, 22);
    assert!(narrow.contains("shop") && narrow.contains("Variables"), "{narrow}");
}

/// Writes the screen as text to `PIRI_TUI_SNAPSHOT_COMPOSE`, to look at.
#[test]
fn snapshot() {
    let Some(path) = std::env::var_os("PIRI_TUI_SNAPSHOT_COMPOSE") else { return };
    let mut app = App::new(THEME, super::super::registry(), "server1".to_owned());
    app.start();
    app.event(json!({"type": "state", "state": "running"}));
    app.event(json!({"type": "about", "engine": "0.6.5"}));
    for _ in 0..4 {
        app.key(KeyEvent::from(KeyCode::Char(']')));
    }
    let mut terminal = Terminal::new(TestBackend::new(120, 35)).unwrap();
    let mut frame = |app: &mut App| {
        terminal.draw(|f| app.render(f.area(), f.buffer_mut())).unwrap();
        terminal.backend().buffer().content.chunks(120).map(|row| row.iter().map(|c| c.symbol()).collect::<String>().trim_end().to_owned()).collect::<Vec<_>>().join("\n")
    };
    app.event(projects());
    frame(&mut app);
    app.key(KeyEvent::from(KeyCode::Enter));
    app.event(file(YAML, "h1"));
    app.event(vars(json!({})));
    std::fs::write(path, frame(&mut app) + "\n").unwrap();
}
