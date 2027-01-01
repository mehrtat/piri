use ratatui::crossterm::event::KeyCode;
use serde_json::{Value, json};

use super::*;
use crate::tui::screens::images::tests::toasts;
use crate::tui::screens::page::testing::{asked, confirmed, entered, event, key, render, sent};

fn sources(extra: Value) -> Value {
    let mut docker = json!({"id": "default", "label": "Docker Engine", "running": true});
    docker.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    json!({"type": "importsources", "sources": [docker]})
}

fn container(name: &str, more: Value) -> Value {
    let mut c = json!({"name": name, "image": "nginx:alpine", "state": "running", "running": true, "have": false, "project": null, "volumes": [], "networks": [], "ports": [], "joins": null, "fixed": null, "note": null});
    c.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    c
}

fn inventory() -> Value {
    json!({"type": "inventory", "source": "default",
        "images": [{"name": "nginx:alpine", "size": "50MB", "have": false}, {"name": "postgres:17", "size": "450MB", "have": false}, {"name": "alpine:latest", "size": "8MB", "have": true}],
        "volumes": [{"name": "pgdata", "anonymous": false, "have": false}, {"name": "0123456789abcdef", "anonymous": true, "have": false}],
        "containers": [
            container("db", json!({"image": "postgres:17", "project": "shop", "volumes": ["pgdata"], "networks": ["shop_default"]})),
            container("web", json!({"project": "shop", "networks": ["shop_default", "edge"], "ports": ["8080"]})),
            container("proxy", json!({"networks": ["edge"]})),
            container("once", json!({"fixed": "it was started with --rm"})),
            container("old", json!({"state": "exited", "running": false, "note": "it had the fixed address 10.0.0.5 on edge; Piri gives it another"})),
            container("here", json!({"have": true})),
        ]})
}

/// The screen on a server with Docker Engine, as it is when opened.
fn opened() -> FromDocker {
    let mut s = FromDocker::default();
    event(&mut s, json!({"type": "prefs", "prefs": {}}));
    event(&mut s, json!({"type": "status", "context": "default", "ours": "kiri", "pinned": null}));
    entered(&mut s);
    event(&mut s, sources(json!({})));
    event(&mut s, inventory());
    s
}

fn on(s: &mut FromDocker, name: &str) {
    key(s, 'g');
    for _ in 0..12 {
        if s.tables[s.tab.at].current_id() == Some(name) {
            return;
        }
        key(s, 'j');
    }
    panic!("no row {name}");
}

#[test]
fn docker_is_looked_at_when_piri_answers_and_not_before() {
    let mut s = FromDocker::default();
    assert!(sent(&event(&mut s, json!({"type": "state", "state": "stopped", "error": "no"}))).is_empty());
    assert_eq!(sent(&event(&mut s, json!({"type": "state", "state": "running"}))), [json!({"cmd": "importsources"})]);
    assert!(sent(&event(&mut s, json!({"type": "state", "state": "running"}))).is_empty(), "once");
    // Unseen, nothing is run to look into volumes; on the screen it is.
    assert_eq!(sent(&event(&mut s, sources(json!({})))), [json!({"cmd": "inventory", "name": "default", "value": {"quick": true}})]);
    assert_eq!(sent(&entered(&mut s)), [json!({"cmd": "importsources"})]);
    assert_eq!(sent(&event(&mut s, sources(json!({})))), [json!({"cmd": "inventory", "name": "default", "value": {"quick": false}})]);
}

#[test]
fn the_list_says_what_is_where() {
    let mut s = opened();
    let text = render(&mut s, 120, 35);
    for part in ["From Docker Engine, 5 not in Piri", "Containers 6", "Images 3", "Volumes 2", "db", "8080", "running in Docker", "in Piri", "running, cannot move"] {
        assert!(text.contains(part), "{part}:\n{text}");
    }
    assert_eq!(s.count(), Some(5));
    on(&mut s, "once");
    assert!(render(&mut s, 120, 35).contains("Cannot be moved: it was started with --rm"));
    on(&mut s, "db");
    let text = render(&mut s, 80, 24);
    assert!(text.contains("Goes with") && text.contains("web") && text.contains("pgdata"), "{text}");
    key(&mut s, '3');
    let text = render(&mut s, 80, 24);
    assert!(text.contains("pgdata") && text.contains("(anonymous)") && text.contains("only in Docker"), "{text}");
}

#[test]
fn a_move_takes_what_belongs_together_and_says_so_first() {
    let mut s = opened();
    on(&mut s, "web");
    let ctx = key(&mut s, 'm');
    assert!(sent(&ctx).is_empty(), "nothing before the yes");
    let (tag, question) = asked(&ctx);
    assert_eq!(tag, "move");
    for part in ["2 containers go from Docker Engine to Piri", "2 running", "Nothing is deleted in Docker", "Images to copy: 500MB", "belong together (a Compose project, a volume or a network they share): db.", "staying there, so they will not reach each other: proxy."] {
        assert!(question.contains(part), "{part}:\n{question}");
    }
    let yes = confirmed(&mut s, "move");
    let all = sent(&yes);
    assert_eq!(all[0]["cmd"], "import");
    assert_eq!((&all[0]["name"], &all[0]["value"]["move"]), (&json!("default"), &json!(true)));
    let mut names = strings(&all[0]["value"]["containers"]);
    names.sort();
    assert_eq!(names, ["db", "web"]);
    // One thing at a time, and a yes counts once.
    assert!(sent(&confirmed(&mut s, "move")).is_empty());
    assert!(toasts(&key(&mut s, 'A')).contains("already"));
}

#[test]
fn what_cannot_move_is_named_and_left() {
    let mut s = opened();
    on(&mut s, "once");
    let ctx = key(&mut s, 'm');
    assert!(asked(&ctx).0.is_empty() && toasts(&ctx).contains("Stays in Docker: once. it was started with --rm"), "{}", toasts(&ctx));
    let (_, question) = asked(&key(&mut s, 'A'));
    assert!(question.contains("4 containers go") && question.contains("Stays in Docker: once") && question.contains("old: it had the fixed address"), "{question}");
}

#[test]
fn a_move_is_followed_step_by_step_to_its_end() {
    let mut s = opened();
    key(&mut s, 'A');
    confirmed(&mut s, "move");
    event(&mut s, json!({"type": "importstep", "kind": "containers", "name": "db", "state": "running", "step": "stopping it in Docker"}));
    let text = render(&mut s, 120, 35);
    assert!(text.contains("stopping it in Docker 0s") && text.contains("waiting") && text.contains("Moving 1 of 4"), "{text}");
    assert!(s.banner().unwrap().contains("Moving from Docker Engine: 0 of 4 done"));
    assert!(s.on_quit().unwrap().contains("goes on by itself"));
    for name in ["db", "web", "proxy", "old"] {
        event(&mut s, json!({"type": "importstep", "kind": "containers", "name": name, "state": "done", "note": null}));
    }
    let end = event(&mut s, json!({"type": "importdone", "moved": true, "done": 4, "failed": 0, "error": null}));
    assert!(toasts(&end).contains("4 moved to Piri"));
    assert!(sent(&end).iter().any(|c| c["cmd"] == "inventory"));
    assert!(s.on_quit().is_none());
    // `once` is still there, so docker goes on meaning Docker.
    assert!(asked(&end).0.is_empty());
}

#[test]
fn when_docker_has_nothing_left_docker_is_offered_to_piri() {
    let mut s = opened();
    let mut last = inventory();
    last["containers"] = json!([container("web", json!({}))]);
    event(&mut s, last);
    on(&mut s, "web");
    key(&mut s, 'm');
    confirmed(&mut s, "move");
    event(&mut s, json!({"type": "importstep", "kind": "containers", "name": "web", "state": "done"}));
    let end = event(&mut s, json!({"type": "importdone", "moved": true, "done": 1, "failed": 0}));
    let (tag, question) = asked(&end);
    assert!(tag == "switch" && question.contains("docker context use default"), "{question}");
    assert_eq!(sent(&confirmed(&mut s, "switch")), [json!({"cmd": "usecontext", "name": "kiri"})]);
    let text = render(&mut s, 120, 35);
    assert!(text.contains("Piri has every container of Docker Engine") && text.contains("u lets the docker command"), "{text}");
    event(&mut s, json!({"type": "status", "context": "kiri", "ours": "kiri"}));
    assert!(render(&mut s, 120, 35).contains("systemctl disable --now docker.socket docker.service"));
}

#[test]
fn a_failure_is_told_in_full() {
    let mut s = opened();
    on(&mut s, "proxy");
    key(&mut s, 'm');
    confirmed(&mut s, "move");
    let why = "it did not stay up in Piri (exit code 1). Its last words: nginx: [emerg] host not found in upstream \"web\" in /etc/nginx/conf.d/default.conf:3";
    event(&mut s, json!({"type": "importstep", "kind": "containers", "name": "proxy", "state": "error", "error": why}));
    let end = event(&mut s, json!({"type": "importdone", "moved": true, "done": 0, "failed": 1}));
    assert!(toasts(&end).contains("0 moved to Piri, 1 not"));
    let text = render(&mut s, 80, 24);
    let flat = text.replace(['│', '\n'], " ").split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(text.contains("failed, see below") && flat.contains("conf.d/default.conf:3"), "{text}");
    // It can be tried again.
    assert_eq!(asked(&key(&mut s, 'm')).0, "move");
}

#[test]
fn a_move_that_was_cut_off_is_said_first_and_put_right() {
    let cut = |back: bool| {
        let mut e = sources(json!({}));
        e["unfinished"] = json!({"text": "A move from Docker was cut off. Stopped there, and not in Piri: db.", "back": back});
        e
    };
    let mut s = opened();
    assert!(toasts(&key(&mut s, 'R')).contains("No move was cut off"));
    event(&mut s, cut(true));
    assert!(s.banner().unwrap().contains("cut off"), "before what Docker has");
    assert!(render(&mut s, 120, 35).contains("R puts it right"));
    let (tag, question) = asked(&key(&mut s, 'R'));
    assert!(tag == "recover" && question.contains("not in Piri: db") && question.contains("run in Docker again as before"), "{question}");
    let yes = confirmed(&mut s, "recover");
    assert_eq!(sent(&yes), [json!({"cmd": "import", "name": "default", "value": {"recover": true}})]);
    assert!(sent(&confirmed(&mut s, "recover")).is_empty(), "once");
    assert!(s.banner().unwrap().starts_with("Putting right") && render(&mut s, 120, 35).contains("Putting right what was cut off"));
    let end = event(&mut s, json!({"type": "importdone", "moved": true, "done": 0, "failed": 0, "note": "An earlier move was cut off: in Docker again as before: db.", "error": null}));
    assert!(toasts(&end).contains("in Docker again") && !toasts(&end).contains("0 moved"), "{}", toasts(&end));
    assert_eq!(sent(&end), [json!({"cmd": "importsources"})]);
    event(&mut s, sources(json!({})));
    assert!(s.banner().unwrap().contains("They can move here"));
    // Those that had started in Piri stay there.
    event(&mut s, cut(false));
    assert!(asked(&key(&mut s, 'R')).1.contains("They stay in Piri"));
    // With Docker stopped it is still said.
    let mut stopped = cut(true);
    stopped["sources"][0]["running"] = json!(false);
    event(&mut s, stopped);
    let text = render(&mut s, 100, 24);
    assert!(text.contains("cut off") && text.contains("sudo systemctl start docker"), "{text}");
    assert!(s.banner().is_some());
}

#[test]
fn a_move_that_failed_is_looked_at_again_from_the_start() {
    let mut s = opened();
    key(&mut s, 'A');
    confirmed(&mut s, "move");
    let end = event(&mut s, json!({"type": "importdone", "moved": true, "done": 0, "failed": 0, "error": "another move is under way: let it finish first"}));
    assert!(toasts(&end).contains("under way"));
    assert_eq!(sent(&end), [json!({"cmd": "importsources"})]);
}

#[test]
fn a_copy_asks_nothing_and_stops_nothing() {
    let mut s = opened();
    key(&mut s, '2');
    key(&mut s, 'a');
    let ctx = key(&mut s, 'c');
    assert_eq!(sent(&ctx), [json!({"cmd": "import", "name": "default", "value": {"images": ["nginx:alpine", "postgres:17"]}})]);
    assert!(s.on_quit().unwrap().contains("can be started again"));
}

#[test]
fn the_message_goes_when_told_and_comes_back_with_something_new() {
    let mut s = opened();
    assert_eq!(s.banner().unwrap(), "Docker Engine has 5 containers (4 running) not in Piri yet. They can move here.");
    let hidden = sent(&key(&mut s, 'n'));
    assert_eq!(hidden[0], json!({"cmd": "setpref", "name": "importSeen", "value": {"default": 8}}));
    assert_eq!(hidden[1]["name"], "ctxSnooze");
    assert_eq!(s.banner(), None);
    let mut more = inventory();
    more["containers"].as_array_mut().unwrap().push(container("new", json!({})));
    event(&mut s, more);
    assert!(s.banner().is_some());
    // Everything is over, and only the docker command is left.
    let mut s = opened();
    event(&mut s, json!({"type": "inventory", "source": "default", "images": [], "volumes": [], "containers": []}));
    assert_eq!(s.banner().unwrap(), "The docker command still goes to Docker Engine, not to Piri.");
    event(&mut s, json!({"type": "status", "context": "kiri", "ours": "kiri"}));
    assert_eq!(s.banner(), None);
}

#[test]
fn a_docker_that_cannot_be_read_says_what_to_do() {
    let mut s = opened();
    let ctx = event(&mut s, sources(json!({"denied": true})));
    assert!(sent(&ctx).is_empty(), "no use asking");
    assert!(s.banner().unwrap().contains("may not read"));
    assert!(render(&mut s, 80, 24).contains("sudo piri tui"));
    key(&mut s, 'n');
    assert_eq!(s.banner(), None);

    let mut s = opened();
    event(&mut s, sources(json!({"running": false, "stopped": true})));
    assert_eq!(s.banner(), None, "a stopped Docker is no news");
    assert!(render(&mut s, 80, 24).contains("sudo systemctl start docker"));
    let (tag, question) = asked(&key(&mut s, 'D'));
    assert!(tag == "start" && question.contains("containers Docker starts at boot"), "{question}");

    let mut s = opened();
    event(&mut s, json!({"type": "inventory", "source": "default", "error": "docker: \u{1b}[31mbroken"}));
    let text = render(&mut s, 80, 24);
    assert!(text.contains("could not be read") && text.contains("broken") && !text.contains('\u{1b}'), "{text}");
}

#[test]
fn a_docker_that_piri_fails_to_read_is_not_passed_over_in_silence() {
    let mut s = FromDocker::default();
    event(&mut s, json!({"type": "prefs", "prefs": {}}));
    event(&mut s, sources(json!({})));
    assert_eq!(s.banner(), None, "still reading");
    event(&mut s, json!({"type": "inventory", "source": "default", "error": "no docker CLI found"}));
    assert_eq!(s.banner().unwrap(), "Docker Engine runs here too, and Piri could not read what it has.");
    key(&mut s, 'n');
    assert_eq!(s.banner(), None);
}

#[test]
fn the_menu_offers_only_what_can_be_done() {
    let mut s = opened();
    render(&mut s, 100, 30);
    on(&mut s, "web");
    let menu = s.menu(None).unwrap();
    assert_eq!((menu.title.as_str(), menu.items.iter().map(|i| i.keys).collect::<Vec<_>>()), ("web", vec!["m", "c", "y"]));
    on(&mut s, "here");
    assert_eq!(s.menu(None).unwrap().items.iter().map(|i| i.keys).collect::<Vec<_>>(), ["y"]);
    key(&mut s, '1');
    assert!(!s.on_key(KeyEvent::from(KeyCode::Left), &mut Ctx::default()), "left goes to the sidebar");
}

#[test]
fn sizes_are_read_as_docker_writes_them() {
    for (text, size) in [("187MB", 187e6), ("1.2GB", 1.2e9), ("5.5kB", 5500.0), ("0B", 0.0), ("", 0.0), ("N/A", 0.0)] {
        assert_eq!(size_of(text), size, "{text}");
    }
    assert_eq!([1.2e9, 187e6, 5500.0].map(size_text), ["1.2GB", "187MB", "1MB"]);
}
