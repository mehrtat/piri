use serde_json::json;

use super::super::page::testing::*;
use super::*;

fn state(more: Value) -> Value {
    let mut e = json!({"type": "mcp", "enabled": false, "read_only": true, "port": 8765, "network": false, "running": false,
        "tools": [{"name": "containers_list", "writes": false, "destructive": false, "enabled": true},
                  {"name": "container_rm", "writes": true, "destructive": true, "enabled": true}],
        "url": "http://127.0.0.1:8765/mcp", "token": "s3cr3t-token", "token_file": "/home/u/.config/kiri/mcp-token", "error": null});
    for (k, v) in more.as_object().into_iter().flatten() {
        e[k] = v.clone();
    }
    e
}

fn clients() -> Value {
    json!({"type": "mcpclients", "clients": [
        {"id": "cursor", "name": "Cursor", "installed": true, "connected": false},
        {"id": "gemini", "name": "Gemini CLI", "installed": false, "connected": false}]})
}

fn loaded(more: Value) -> Mcp {
    let mut m = Mcp { user: "ops".into(), host: "server".into(), ..Mcp::default() };
    event(&mut m, state(more));
    event(&mut m, clients());
    m
}

#[test]
fn entering_asks_for_the_server_and_the_agents() {
    let ctx = entered(&mut Mcp::default());
    assert_eq!(sent(&ctx), [json!({"cmd": "mcp"}), json!({"cmd": "mcpclients"})]);
}

#[test]
fn the_token_is_masked_until_asked_for_and_copied_whole() {
    let mut m = loaded(json!({}));
    for size in [(63, 22), (103, 33)] {
        let text = render(&mut m, size.0, size.1);
        assert!(!text.contains("s3cr3t") && text.contains("ssh ops@server piri mcp --settings"), "{text}");
    }
    assert_eq!(key(&mut m, 'y').output, [crate::tui::ctx::Output::Copy("s3cr3t-token".into())]);
    key(&mut m, 'x');
    assert!(render(&mut m, 80, 24).contains("s3cr3t-token"));
    let out = key(&mut m, 'c');
    assert_eq!(out.output, [crate::tui::ctx::Output::Copy("ssh ops@server piri mcp --settings".into())]);
}

#[test]
fn what_opens_the_server_up_is_confirmed_first() {
    let mut m = loaded(json!({}));
    assert_eq!(sent(&key(&mut m, 't')), [json!({"cmd": "setmcp", "value": {"enabled": true}})]);
    let ctx = key(&mut m, 'o');
    assert!(sent(&ctx).is_empty() && asked(&ctx).0 == "writable");
    assert_eq!(sent(&confirmed(&mut m, "writable")), [json!({"cmd": "setmcp", "value": {"read_only": false}})]);
    let mut m = loaded(json!({"network": true}));
    let ctx = key(&mut m, 't');
    assert!(sent(&ctx).is_empty() && asked(&ctx).1.contains("no TLS"), "{ctx:?}");
    assert_eq!(sent(&confirmed(&mut m, "expose")), [json!({"cmd": "setmcp", "value": {"enabled": true}})]);
    let ctx = key(&mut m, 'R');
    assert!(sent(&ctx).is_empty());
    assert_eq!(sent(&confirmed(&mut m, &asked(&ctx).0)), [json!({"cmd": "resetmcptoken"})]);
}

#[test]
fn an_enabled_server_nobody_serves_says_so_and_can_be_served() {
    let mut m = loaded(json!({"enabled": true}));
    assert!(render(&mut m, 103, 33).contains("not served yet"));
    assert_eq!(sent(&key(&mut m, 's')), [json!({"cmd": "setmcp", "value": {}})]);
}

#[test]
fn a_port_is_checked() {
    let mut m = loaded(json!({}));
    assert_eq!(sent(&answered(&mut m, "port", &["9000"])), [json!({"cmd": "setmcp", "value": {"port": 9000}})]);
    for bad in ["80", "70000", "abc"] {
        assert!(sent(&answered(&mut m, "port", &[bad])).is_empty(), "{bad}");
    }
}

#[test]
fn tools_are_switched_one_by_one_and_read_only_shows() {
    let mut m = loaded(json!({}));
    key(&mut m, '2');
    let text = render(&mut m, 80, 24);
    assert!(text.contains("off: read-only") && text.contains("destroys"), "{text}");
    assert_eq!(sent(&key(&mut m, ' ')), [json!({"cmd": "setmcp", "value": {"tool": "containers_list", "on": false}})]);
}

#[test]
fn connecting_an_agent_names_the_file_it_changes() {
    let mut m = loaded(json!({}));
    key(&mut m, '3');
    let ctx = press(&mut m, KeyCode::Enter);
    let (tag, text) = asked(&ctx);
    assert!(sent(&ctx).is_empty() && text.contains("~/.cursor/mcp.json"), "{text}");
    assert_eq!(sent(&confirmed(&mut m, &tag)), [json!({"cmd": "mcpconnect", "value": {"id": "cursor", "on": true}})]);
    press(&mut m, KeyCode::Down);
    assert!(press(&mut m, KeyCode::Enter).output.is_empty(), "not installed");
    event(&mut m, json!({"type": "mcpclients", "id": "cursor", "clients": [], "error": "the file\u{1b}[2J is not JSON"}));
    let text = render(&mut m, 120, 35);
    assert!(text.contains("is not JSON") && !text.contains('\u{1b}'), "{text}");
}

#[test]
fn snapshot() {
    let events = [state(json!({"enabled": true, "running": true})), clients()];
    window_snapshot("mcp", "mcp", &events, &[]);
}
