use ratatui::crossterm::event::KeyCode;
use serde_json::{Value, json};

use super::*;
use crate::tui::screens::images::tests::{asked, drawn, event, lists, outputs, press, toasts, typed, whole};

fn events() -> Value {
    let mut all = lists();
    let net = |id: &str, name: &str, subnet: &str, internal: bool| {
        json!({"Id": id, "Name": name, "Driver": "bridge", "Internal": internal, "IPAM": {"Config": [{"Subnet": subnet, "Gateway": "10.0.0.1"}]}, "Labels": {}, "Containers": {}})
    };
    all["networks"] = json!([
        net("id-bridge", "bridge", "172.17.0.0/16", false),
        net("id-shop", "shop", "10.20.0.0/24", false),
        net("id-back\u{1b}", "back\u{1b}[31m", "10.30.0.0/24", true),
        {"Id": "id-none", "Name": "none", "Driver": "null", "IPAM": {"Config": []}},
    ]);
    all
}

fn networks() -> Networks {
    let mut s = Networks::default();
    event(&mut s, events());
    s
}

fn on(s: &mut Networks, id: &str) {
    press(s, KeyCode::Home);
    for _ in 0..8 {
        if s.table.current_id() == Some(id) {
            return;
        }
        press(s, KeyCode::Down);
    }
    panic!("no row {id}");
}

#[test]
fn subnets_and_containers_are_listed_clean() {
    let mut s = networks();
    let text = drawn(&mut s, 80, 24);
    for part in ["Networks 4", "shop", "10.20.0.0/24", "internal", "built in"] {
        assert!(text.contains(part), "{part}:\n{text}");
    }
    assert!(!text.contains('\u{1b}'));
    assert!(drawn(&mut s, 160, 35).contains("old-db, web"));
}

#[test]
fn the_engines_own_networks_are_never_removed() {
    let mut s = networks();
    on(&mut s, "id-bridge");
    let ctx = typed(&mut s, 'd');
    assert!(asked(&ctx).is_empty() && toasts(&ctx).contains("belong to the engine"), "{}", toasts(&ctx));
    typed(&mut s, 'a');
    let ctx = typed(&mut s, 'd');
    assert!(outputs(&ctx).is_empty());
    let question = asked(&ctx);
    assert!(question.contains("shop  (2 connected") && !question.contains("bridge") && !question.contains("none"), "{question}");
    let mut yes = Ctx::default();
    s.on_confirm("remove", &mut yes);
    let ids: Vec<Value> = outputs(&yes).iter().map(|o| o["id"].clone()).collect();
    assert_eq!(ids, [json!("id-back\u{1b}"), json!("id-shop")]);
    assert_eq!(outputs(&yes)[1], json!({"cmd": "rmnet", "id": "id-shop", "name": "shop"}));
    assert_eq!(toasts(&event(&mut s, json!({"type": "networkremoved", "id": "id-shop", "name": "shop"}))), "Removed network shop");
}

#[test]
fn prune_lists_the_unused() {
    let mut s = networks();
    let question = asked(&typed(&mut s, 'z'));
    assert!(question.contains("back") && !question.contains("shop"), "{question}");
    let mut yes = Ctx::default();
    s.on_confirm("prune", &mut yes);
    assert_eq!(outputs(&yes), [json!({"api": "POST /networks/prune", "body": null, "tag": "networks:prune"})]);
}

#[test]
fn create_sends_the_addresses() {
    let mut s = networks();
    assert!(asked(&typed(&mut s, 'c')).contains("Driver=bridge"));
    let values = |v: [&str; 5]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let mut ctx = Ctx::default();
    s.on_prompt("create", values(["front", "bridge", "10.40.0.0/24", "10.40.0.254", "yes"]), &mut ctx);
    assert_eq!(outputs(&ctx), [json!({"api": "POST /networks/create", "tag": "networks:create", "body": {"Name": "front", "Driver": "bridge", "Internal": true, "IPAM": {"Config": [{"Subnet": "10.40.0.0/24", "Gateway": "10.40.0.254"}]}}})]);
    for wrong in [["", "bridge", "", "", "no"], ["a", "bridge", "", "10.0.0.1", "no"]] {
        let mut ctx = Ctx::default();
        s.on_prompt("create", values(wrong), &mut ctx);
        assert!(outputs(&ctx).is_empty() && !toasts(&ctx).is_empty());
    }
}

#[test]
fn a_container_is_connected_by_name_and_disconnected_after_asking() {
    let mut s = networks();
    on(&mut s, "id-bridge");
    assert!(asked(&typed(&mut s, 'n')).contains("Container: web, old-db"), "{}", asked(&typed(&mut s, 'n')));
    let mut ctx = Ctx::default();
    s.on_prompt("connect", vec!["web".into()], &mut ctx);
    assert_eq!(outputs(&ctx), [json!({"api": "POST /networks/id-bridge/connect", "body": {"Container": "web1"}, "tag": "networks:connect"})]);
    on(&mut s, "id-shop");
    assert!(toasts(&typed(&mut s, 'x')).contains("pick a container"));
    press(&mut s, KeyCode::Enter);
    press(&mut s, KeyCode::Down);
    let ctx = typed(&mut s, 'x');
    assert!(outputs(&ctx).is_empty() && asked(&ctx).contains("Disconnect web from shop") && asked(&ctx).contains("running"), "{}", asked(&ctx));
    let mut yes = Ctx::default();
    s.on_confirm("disconnect", &mut yes);
    assert_eq!(outputs(&yes), [json!({"api": "POST /networks/id-shop/disconnect", "body": {"Container": "web1"}, "tag": "networks:disconnect"})]);
    let done = event(&mut s, json!({"type": "tui-api", "tag": "networks:disconnect", "ok": true}));
    assert_eq!(outputs(&done), [json!({"cmd": "refresh"})]);
    let text = drawn(&mut s, 80, 24);
    assert!(text.contains("10.20.0.2") && text.contains("stopped"), "{text}");
    let ask = typed(&mut s, '2');
    assert_eq!(outputs(&ask)[0]["api"], "GET /networks/id-shop");
    event(&mut s, json!({"type": "tui-api", "tag": "networks:inspect:id-shop", "ok": true, "body": {"Name": "shop", "Attachable": false}}));
    assert!(drawn(&mut s, 80, 24).contains("Attachable"));
}

#[test]
fn the_screen_holds_at_80x24_and_120x35() {
    for (w, h) in [(80, 24), (120, 35)] {
        let text = whole("networks", 3, &[events()], w, h);
        assert!(text.contains("shop") && text.contains("Networks 4"), "{text}");
        assert!(h < 35 || text.contains("Inspect"), "{text}");
    }
}

#[test]
fn a_stopped_engine_is_said() {
    let mut s = networks();
    event(&mut s, json!({"type": "state", "state": "stopped"}));
    assert!(drawn(&mut s, 80, 24).contains("engine stopped"));
    event(&mut s, json!({"type": "lists", "networks": []}));
    assert!(drawn(&mut s, 80, 24).contains("The engine is stopped."));
    event(&mut s, json!({"type": "state", "state": "running"}));
    assert!(!drawn(&mut s, 80, 24).contains("stopped"));
}
