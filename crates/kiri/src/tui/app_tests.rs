use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use serde_json::{Value, json};

use super::*;
use crate::tui::screens;
use crate::tui::theme::Depth;

fn app() -> App {
    let mut app = App::new(Theme { depth: Depth::Ansi256, ascii: false }, screens::registry(), "server1".to_owned());
    app.start();
    app.take_output();
    app
}

fn lists() -> Value {
    let container = |id: &str, name: &str, image: &str, state: &str, status: &str, project: &str| {
        let mut labels = json!({});
        if !project.is_empty() {
            labels = json!({"com.docker.compose.project": project, "com.docker.compose.service": name});
        }
        json!({"Id": id, "Names": [format!("/{name}")], "Image": image, "State": state, "Status": status, "Labels": labels,
               "Command": "docker-entrypoint.sh", "Ports": [{"PrivatePort": 80, "PublicPort": 8080, "Type": "tcp", "IP": "0.0.0.0"}, {"PrivatePort": 80, "PublicPort": 8080, "Type": "tcp", "IP": "::"}]})
    };
    json!({"type": "lists", "containers": [
        container("aaa111", "web", "nginx:alpine", "running", "Up 3 hours", "shop"),
        container("bbb222", "db", "postgres:17", "running", "Up 3 hours (healthy)", "shop"),
        container("ccc333", "job", "alpine", "exited", "Exited (0) 2 days ago", ""),
    ], "images": [{}, {}], "volumes": [{}], "networks": [{}, {}, {}]})
}

/// An app as it is a moment after starting against a running engine.
fn loaded() -> App {
    let mut app = app();
    app.event(json!({"type": "state", "state": "running"}));
    app.event(json!({"type": "vm", "running": 2, "used_mib": 1200, "ceiling_mib": 8000}));
    app.event(json!({"type": "about", "engine": "0.6.5"}));
    app.event(lists());
    app.take_output();
    app
}

fn press(app: &mut App, code: KeyCode) -> Vec<Output> {
    app.key(KeyEvent::from(code));
    app.take_output()
}

fn chars(app: &mut App, text: &str) -> Vec<Output> {
    text.chars().flat_map(|c| press(app, KeyCode::Char(c))).collect()
}

/// The commands among the outputs.
fn sent(outputs: &[Output]) -> Vec<Value> {
    outputs
        .iter()
        .filter_map(|o| match o {
            Output::Send(s) => Some(serde_json::from_str(s).unwrap()),
            _ => None,
        })
        .collect()
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| app.render(frame.area(), frame.buffer_mut())).unwrap();
    let buffer = terminal.backend().buffer();
    buffer.content.chunks(width as usize).map(|row| row.iter().map(|c| c.symbol()).collect::<String>().trim_end().to_owned()).collect::<Vec<_>>().join("\n")
}

#[test]
fn starting_says_ready_as_the_page_does() {
    let mut app = App::new(Theme::default(), screens::registry(), String::new());
    app.start();
    assert_eq!(sent(&app.take_output()), [json!({"cmd": "ready"})]);
}

#[test]
fn events_reach_the_screens_and_the_frame() {
    let mut app = loaded();
    let text = screen(&mut app, 120, 30);
    for part in ["running", "0.6.5", "server1", "2 running", "Containers", "3", "Images", "web", "db", "job", "shop", "other"] {
        assert!(text.contains(part), "no {part}:\n{text}");
    }
    app.event(json!({"type": "notice", "kind": "error", "text": "port is already allocated"}));
    assert!(screen(&mut app, 120, 30).contains("port is already allocated"));
    app.tick(Instant::now() + Duration::from_secs(60));
    assert!(!screen(&mut app, 120, 30).contains("port is already allocated"), "toasts go away");
}

#[test]
fn an_engine_that_does_not_answer_opens_setup_unless_the_person_has_moved() {
    let mut app = app();
    app.event(json!({"type": "state", "state": "stopped", "error": "Piri's engine isn't running"}));
    assert_eq!(app.current_id(), "setup");
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("isn't running") && text.contains("systemctl enable --now kiri"), "{text}");

    let mut app = loaded();
    press(&mut app, KeyCode::Char(']'));
    app.event(json!({"type": "state", "state": "stopped", "error": "gone"}));
    assert_eq!(app.current_id(), "images");
}

#[test]
fn a_refused_socket_shows_the_checklist_and_its_fix_runs_only_after_yes() {
    let mut app = app();
    app.event(json!({"type": "onboarding", "ready": false, "checks": {"engine": "ok", "running": "ok", "access": "no", "docker": "off", "builds": "off"}}));
    assert_eq!(app.current_id(), "setup");
    assert!(screen(&mut app, 100, 30).contains("access"));
    let out = chars(&mut app, "g");
    assert!(out.is_empty(), "asks first: {out:?}");
    let out = press(&mut app, KeyCode::Char('y'));
    assert!(matches!(&out[..], [Output::External(External::Run { argv })] if argv[..3] == ["sudo", "usermod", "-aG"]), "{out:?}");
}

#[test]
fn keys_move_between_the_sidebar_and_the_screens() {
    let mut app = loaded();
    assert_eq!((app.current_id(), app.focus), ("containers", Focus::Content));
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.focus, Focus::Sidebar);
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(app.current_id(), "images");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.focus, Focus::Content);
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.focus, Focus::Sidebar);
    press(&mut app, KeyCode::Char('k'));
    press(&mut app, KeyCode::Char('['));
    assert_eq!(app.current_id(), "setup", "wraps around");
    press(&mut app, KeyCode::Char(']'));
    assert_eq!(app.current_id(), "containers");
}

#[test]
fn q_closes_nothing_without_a_yes() {
    let mut app = loaded();
    assert!(press(&mut app, KeyCode::Char('q')).is_empty(), "asks first");
    let text = screen(&mut app, 80, 24);
    assert!(text.contains("Quit?") && text.contains("The containers are left as they are") && text.contains("y yes"), "{text}");
    assert!(press(&mut app, KeyCode::Char('q')).is_empty(), "a second q is no yes");
    assert!(press(&mut app, KeyCode::Enter).is_empty(), "nor is Enter");
    assert!(screen(&mut app, 80, 24).contains("Quit?"));
    assert!(press(&mut app, KeyCode::Char('n')).is_empty());
    assert!(!screen(&mut app, 80, 24).contains("Quit?"), "no goes back");
    press(&mut app, KeyCode::Char('q'));
    assert_eq!(press(&mut app, KeyCode::Char('y')), [Output::Quit]);
    // With the mouse, from the sidebar, and for who means it.
    let mut app = loaded();
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Char('q'));
    let (x, y) = place(&mut app, "y yes");
    assert_eq!(mouse(&mut app, LEFT, x, y), [Output::Quit]);
    let mut app = loaded();
    app.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(app.take_output(), [Output::Quit], "Ctrl-C asks nothing");
}

#[test]
fn the_quit_question_says_what_ends_with_this_ui() {
    let mut app = loaded();
    app.event(json!({"type": "mcp", "enabled": true, "running": true, "tools": []}));
    assert_eq!(press(&mut app, KeyCode::Char('q')), []);
    assert!(screen(&mut app, 80, 24).contains("The MCP server on HTTP stops"));
    assert_eq!(press(&mut app, KeyCode::Esc), []);
    press(&mut app, KeyCode::Char('q'));
    assert_eq!(press(&mut app, KeyCode::Char('y')), [Output::Quit]);
}

#[test]
fn the_palette_goes_to_a_screen_and_runs_an_action() {
    let mut app = loaded();
    press(&mut app, KeyCode::Char(':'));
    chars(&mut app, "go vol");
    assert!(screen(&mut app, 100, 30).contains("Go to Volumes"));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.current_id(), "volumes");
    press(&mut app, KeyCode::Char(':'));
    chars(&mut app, "import");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.current_id(), "import", "From Docker, by its command");
    press(&mut app, KeyCode::Char(':'));
    chars(&mut app, "quit");
    assert!(press(&mut app, KeyCode::Enter).is_empty(), "asks, as q does");
    assert_eq!(press(&mut app, KeyCode::Char('y')), [Output::Quit]);
    let mut app = loaded();
    press(&mut app, KeyCode::Char(':'));
    chars(&mut app, "restart");
    let out = press(&mut app, KeyCode::Enter);
    assert_eq!(sent(&out), [json!({"cmd": "container", "action": "restart", "id": "bbb222"})]);
}

#[test]
fn the_help_lists_the_screens_keys() {
    let mut app = loaded();
    press(&mut app, KeyCode::Char('?'));
    let text = screen(&mut app, 100, 40);
    assert!(text.contains("restart") && text.contains("command palette"), "{text}");
    press(&mut app, KeyCode::Char('q'));
    assert!(!screen(&mut app, 100, 40).contains("command palette"), "q closes the help, not the program");
}

#[test]
fn the_filter_narrows_the_list_and_esc_clears_it() {
    let mut app = loaded();
    press(&mut app, KeyCode::Char('/'));
    assert!(chars(&mut app, "nginx").is_empty(), "typed, not acted on");
    let text = screen(&mut app, 120, 30);
    assert!(text.contains("web") && !text.contains("postgres"), "{text}");
    press(&mut app, KeyCode::Enter);
    let out = press(&mut app, KeyCode::Char('S'));
    assert_eq!(sent(&out), [json!({"cmd": "container", "action": "stop", "id": "aaa111"})]);
    press(&mut app, KeyCode::Esc);
    assert!(screen(&mut app, 120, 30).contains("postgres"));
    assert_eq!(app.focus, Focus::Content);
}

#[test]
fn removing_needs_a_y_and_takes_every_marked_one() {
    let mut app = loaded();
    chars(&mut app, "  d");
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("Remove 2 containers") && text.contains("stopped by force"), "{text}");
    assert!(press(&mut app, KeyCode::Enter).is_empty(), "Enter removes nothing");
    let out = press(&mut app, KeyCode::Char('y'));
    assert_eq!(
        sent(&out),
        [json!({"cmd": "container", "action": "remove", "id": "bbb222"}), json!({"cmd": "container", "action": "remove", "id": "aaa111"})]
    );
    chars(&mut app, "d");
    assert!(chars(&mut app, "n").is_empty());
    assert!(sent(&press(&mut app, KeyCode::Char('y'))).is_empty(), "the dialog is gone");
}

#[test]
fn kill_asks_and_goes_to_the_engine_and_rename_takes_a_name() {
    let mut app = loaded();
    assert!(chars(&mut app, "K").is_empty());
    let out = press(&mut app, KeyCode::Char('y'));
    assert_eq!(out, [Output::Api { method: "POST", path: "/containers/bbb222/kill".into(), body: None, tag: "kill".into() }]);
    chars(&mut app, "n");
    app.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    chars(&mut app, "primary");
    assert_eq!(sent(&press(&mut app, KeyCode::Enter)), [json!({"cmd": "container", "action": "rename", "id": "bbb222", "name": "primary"})]);
    app.event(json!({"type": "tui-api", "ok": false, "error": "container is not running"}));
    assert!(screen(&mut app, 100, 30).contains("container is not running"));
}

#[test]
fn streams_run_only_while_their_tab_is_shown() {
    let mut app = loaded();
    // The menu's first line is the detail; l would go straight to the logs.
    assert!(press(&mut app, KeyCode::Enter).is_empty());
    assert_eq!(sent(&press(&mut app, KeyCode::Enter)), [json!({"cmd": "inspect", "id": "bbb222"})]);
    assert_eq!(sent(&press(&mut app, KeyCode::Char('2'))), [json!({"cmd": "logs", "id": "bbb222"})]);
    assert_eq!(sent(&press(&mut app, KeyCode::Tab)), [json!({"cmd": "logsstop"}), json!({"cmd": "stats", "id": "bbb222"})]);
    press(&mut app, KeyCode::Char(':'));
    chars(&mut app, "go images");
    assert_eq!(sent(&press(&mut app, KeyCode::Enter)), [json!({"cmd": "statsstop"})]);
    press(&mut app, KeyCode::Char('['));
    assert_eq!(app.current_id(), "containers");
}

#[test]
fn nothing_from_the_engine_drives_the_terminal() {
    let mut app = loaded();
    let mut evil = lists();
    evil["containers"][0]["Names"][0] = "/web\u{1b}]0;owned\u{7}\u{1b}[2J\u{202e}".into();
    evil["containers"][0]["Status"] = "Up\r\n\u{9b}31m".into();
    app.event(evil);
    press(&mut app, KeyCode::Char('j'));
    press(&mut app, KeyCode::Char('l'));
    app.event(json!({"type": "logs", "id": "aaa111", "parts": [{"e": false, "t": "\u{1b}[31mred\u{1b}[0m \u{1b}]52;c;cHdu\u{7}\u{1b}[?1049l done\n"}]}));
    app.event(json!({"type": "notice", "kind": "error", "text": "bad \u{1b}[2J thing"}));
    let text = screen(&mut app, 140, 40);
    assert!(text.contains("red  done"), "{text}");
    assert!(!text.chars().any(|c| c != '\n' && crate::tui::text::dangerous(c)), "{text:?}");
    assert!(!text.contains("cHdu") && !text.contains("1049"), "{text}");
}

#[test]
fn the_same_events_draw_the_same_frame() {
    let mut app = loaded();
    // The first frame finds the room for the detail; the tick fills it.
    screen(&mut app, 100, 30);
    app.tick(Instant::now());
    let before = screen(&mut app, 100, 30);
    // The engine thread repeats these every two seconds.
    app.event(json!({"type": "vm", "running": 2, "used_mib": 1200, "ceiling_mib": 8000}));
    app.event(json!({"type": "state", "state": "running"}));
    app.event(lists());
    app.tick(Instant::now());
    assert_eq!(screen(&mut app, 100, 30), before);
}

#[test]
fn at_80x24_the_list_fits_and_the_detail_opens_over_it() {
    let mut app = loaded();
    let list = screen(&mut app, 80, 24);
    for part in ["Containers 2/3 running", "web", "db", "job", "Setup", "WORKLOADS", "help", "quit"] {
        assert!(list.contains(part), "no {part}:\n{list}");
    }
    assert!(!list.contains("Overview"), "{list}");
    press(&mut app, KeyCode::Right);
    app.event(json!({"type": "inspect", "id": "bbb222", "info": {"Created": "2026-12-01", "Config": {"Env": ["POSTGRES_PASSWORD=hunter2", "PGDATA=/var/lib"]}}}));
    let detail = screen(&mut app, 80, 24);
    assert!(detail.contains("Overview") && detail.contains("postgres:17") && !detail.contains("nginx"), "{detail}");
    press(&mut app, KeyCode::Char('5'));
    let env = screen(&mut app, 80, 24);
    assert!(env.contains("PGDATA=/var/lib") && env.contains("POSTGRES_PASSWORD=") && !env.contains("hunter2"), "{env}");
    press(&mut app, KeyCode::Char('4'));
    press(&mut app, KeyCode::Char('G'));
    assert!(!screen(&mut app, 80, 24).contains("hunter2"), "inspect masks them too");
    press(&mut app, KeyCode::Char('5'));
    press(&mut app, KeyCode::Char('x'));
    assert!(screen(&mut app, 80, 24).contains("hunter2"));
    press(&mut app, KeyCode::Esc);
    assert!(screen(&mut app, 80, 24).contains("nginx"), "back to the list");
}

#[test]
fn a_wide_terminal_shows_the_detail_beside_the_list() {
    let mut app = loaded();
    // The first frame finds the room; the tick fills the pane.
    screen(&mut app, 140, 40);
    app.tick(Instant::now());
    assert_eq!(sent(&app.take_output()), [json!({"cmd": "inspect", "id": "bbb222"})]);
    let text = screen(&mut app, 140, 40);
    // All eight tabs, their gaps closed to fit.
    for part in ["Overview Logs Stats Inspect Env Ports Mounts Files", "postgres:17", "nginx:alpine", "NAME", "IMAGE", "UPTIME", "3h", "exit 0"] {
        assert!(text.contains(part), "no {part}:\n{text}");
    }
    assert_eq!(sent(&press(&mut app, KeyCode::Char('j'))), [json!({"cmd": "inspect", "id": "aaa111"})], "the pane follows the cursor");
}

#[test]
fn a_tall_terminal_shows_the_detail_under_the_list() {
    let mut app = loaded();
    screen(&mut app, 120, 35);
    app.tick(Instant::now());
    assert_eq!(sent(&app.take_output()), [json!({"cmd": "inspect", "id": "bbb222"})]);
    let text = screen(&mut app, 120, 35);
    // Every column, whole, and every tab.
    for part in ["IMAGE", "UPTIME", "PORTS", "8080→80", "nginx:alpine", "Overview  Logs  Stats  Inspect  Env  Ports  Mounts  Files"] {
        assert!(text.contains(part), "no {part}:\n{text}");
    }
    let row = |what: &str| text.lines().position(|l| l.contains(what)).unwrap();
    assert!(row("Overview") > row("alpine "), "{text}");
}

#[test]
fn tabs_that_do_not_fit_scroll_and_say_so() {
    let mut app = loaded();
    press(&mut app, KeyCode::Right);
    let at_first = screen(&mut app, 60, 24);
    assert!(at_first.contains("Overview") && at_first.contains('›') && !at_first.contains("Files"), "{at_first}");
    press(&mut app, KeyCode::Char('8'));
    let at_last = screen(&mut app, 60, 24);
    assert!(at_last.contains("Files") && at_last.contains('‹') && !at_last.contains("Overview"), "{at_last}");
}

#[test]
fn ascii_mode_draws_nothing_above_ascii() {
    let mut app = App::new(Theme { depth: Depth::None, ascii: true }, screens::registry(), "پیری".to_owned());
    app.event(lists());
    for size in [(80, 24), (140, 40)] {
        let text = screen(&mut app, size.0, size.1);
        assert!(text.is_ascii(), "{text}");
    }
}

#[test]
fn a_tiny_terminal_is_told_so() {
    let mut app = loaded();
    assert!(screen(&mut app, 19, 5).contains("Terminal too small"));
    for (w, h) in [(20, 6), (40, 10), (60, 8), (200, 60)] {
        screen(&mut app, w, h);
        press(&mut app, KeyCode::Char('?'));
        screen(&mut app, w, h);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char(':'));
        screen(&mut app, w, h);
        press(&mut app, KeyCode::Esc);
    }
}

/// Writes the containers screen as text to `PIRI_TUI_SNAPSHOT`, to look at.
#[test]
fn snapshot() {
    let Some(path) = std::env::var_os("PIRI_TUI_SNAPSHOT") else { return };
    let mut app = loaded();
    screen(&mut app, 120, 35);
    app.tick(Instant::now());
    app.event(json!({"type": "inspect", "id": "bbb222", "info": {"Created": "2026-12-26T08:00:00Z", "HostConfig": {"RestartPolicy": {"Name": "unless-stopped"}}, "State": {"Health": {"Status": "healthy"}}}}));
    for i in 0..10u64 {
        for (id, share) in [("aaa111", 3 + i * i), ("bbb222", 40 - i * 3)] {
            app.event(json!({"type": "tui-stats", "id": id, "stats": {
                "cpu_stats": {"cpu_usage": {"total_usage": i * share}, "system_cpu_usage": i * 100},
                "memory_stats": {"usage": (80 + i) << 20, "stats": {"inactive_file": 0}}}}));
        }
    }
    std::fs::write(path, screen(&mut app, 120, 35) + "\n").unwrap();
}

fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) -> Vec<Output> {
    app.mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE });
    app.take_output()
}

/// Where `what` is on a 100x30 screen.
fn place(app: &mut App, what: &str) -> (u16, u16) {
    let text = screen(app, 100, 30);
    let (y, line) = text.lines().enumerate().find(|(_, l)| l.contains(what)).unwrap_or_else(|| panic!("no {what}:\n{text}"));
    (line[..line.find(what).unwrap()].chars().count() as u16, y as u16)
}

const RIGHT: MouseEventKind = MouseEventKind::Down(MouseButton::Right);
const LEFT: MouseEventKind = MouseEventKind::Down(MouseButton::Left);

fn image_lists() -> Value {
    let mut lists = lists();
    lists["images"] = json!([{"Id": "sha256:aaa", "RepoTags": ["nginx:alpine"], "Size": 1000, "Created": 1}, {"Id": "sha256:bbb", "RepoTags": ["redis:7"], "Size": 1000, "Created": 2}]);
    lists
}

#[test]
fn enter_opens_a_menu_whose_remove_asks_before_it_removes() {
    let mut app = loaded();
    assert!(press(&mut app, KeyCode::Enter).is_empty());
    let text = screen(&mut app, 80, 24);
    for part in ["─ db ─", "Details", "Logs", "Shell", "Stop", "Restart", "Pause", "Rename", "Copy ID", "Kill", "Remove"] {
        assert!(text.contains(part), "no {part}:\n{text}");
    }
    assert!(!text.contains("Start "), "it runs already:\n{text}");
    press(&mut app, KeyCode::Up);
    assert!(press(&mut app, KeyCode::Enter).is_empty(), "asks first");
    assert!(screen(&mut app, 80, 24).contains("Remove 1 container and its"));
    assert!(press(&mut app, KeyCode::Enter).is_empty(), "Enter removes nothing");
    assert_eq!(sent(&press(&mut app, KeyCode::Char('y'))), [json!({"cmd": "container", "action": "remove", "id": "bbb222"})]);
    // Esc closes it, and a key beside a line works in it.
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Esc);
    assert!(!screen(&mut app, 80, 24).contains("Copy ID"));
    assert_eq!(app.focus, Focus::Content);
    press(&mut app, KeyCode::Enter);
    assert_eq!(sent(&press(&mut app, KeyCode::Char('S'))), [json!({"cmd": "container", "action": "stop", "id": "bbb222"})]);
}

#[test]
fn a_right_click_opens_the_menu_of_its_row_and_the_mouse_can_answer_it_all() {
    let mut app = loaded();
    let (x, y) = place(&mut app, "nginx:alpine");
    // The pane under the list follows the cursor, no more than that.
    assert_eq!(sent(&mouse(&mut app, RIGHT, x, y)), [json!({"cmd": "inspect", "id": "aaa111"})]);
    assert!(screen(&mut app, 100, 30).contains("─ web ─"));
    let (x, y) = place(&mut app, "Remove");
    mouse(&mut app, MouseEventKind::Moved, x, y);
    assert!(mouse(&mut app, LEFT, x, y).is_empty(), "asks first");
    let (no_x, no_y) = place(&mut app, "Esc no");
    assert!(mouse(&mut app, LEFT, no_x, no_y).is_empty());
    assert!(!screen(&mut app, 100, 30).contains("y yes"), "no closes it");

    let (x, y) = place(&mut app, "nginx:alpine");
    mouse(&mut app, RIGHT, x, y);
    let (x, y) = place(&mut app, "Remove");
    mouse(&mut app, LEFT, x, y);
    let (x, y) = place(&mut app, "y yes");
    assert_eq!(sent(&mouse(&mut app, LEFT, x, y)), [json!({"cmd": "container", "action": "remove", "id": "aaa111"})]);

    // Beside the menu closes it; where there is no row there is none.
    let (x, y) = place(&mut app, "nginx:alpine");
    mouse(&mut app, RIGHT, x, y);
    mouse(&mut app, LEFT, 0, 29);
    mouse(&mut app, RIGHT, x, 27);
    assert!(!screen(&mut app, 100, 30).contains("Copy ID"));
}

#[test]
fn a_double_click_on_a_menu_line_does_not_say_yes() {
    let mut app = loaded();
    press(&mut app, KeyCode::Enter);
    screen(&mut app, 100, 30);
    let (x, y) = place(&mut app, "Remove");
    mouse(&mut app, LEFT, x, y);
    screen(&mut app, 100, 30);
    // As if the yes had been drawn under the pointer.
    app.modal_spots = vec![(Rect::new(x, y, 1, 1), 0)];
    assert!(mouse(&mut app, LEFT, x, y).is_empty(), "the second half of the double click");
    assert_eq!(sent(&mouse(&mut app, LEFT, x, y)), [json!({"cmd": "container", "action": "remove", "id": "bbb222"})]);
    // Answered with a key, that click is over: the line works again at once.
    for _ in 0..2 {
        press(&mut app, KeyCode::Enter);
        let (x, y) = place(&mut app, "Remove");
        mouse(&mut app, LEFT, x, y);
        assert!(screen(&mut app, 100, 30).contains("y yes"));
        press(&mut app, KeyCode::Char('n'));
    }
}

#[test]
fn a_click_before_the_question_is_drawn_does_not_answer_it() {
    let mut app = loaded();
    press(&mut app, KeyCode::Enter);
    let (x, first) = place(&mut app, "Details");
    let (_, y) = place(&mut app, "Remove");
    mouse(&mut app, LEFT, x, y);
    // Both came at once over a slow line: the second was meant for the menu.
    assert!(mouse(&mut app, LEFT, x, first).is_empty());
    assert!(screen(&mut app, 100, 30).contains("y yes"), "still asked");
}

#[test]
fn a_menu_names_its_row_in_full() {
    let mut app = loaded();
    let mut long = lists();
    for (i, name) in ["shop-staging-worker-1", "shop-staging-worker-2"].into_iter().enumerate() {
        long["containers"][i]["Names"] = json!([format!("/{name}")]);
    }
    app.event(long);
    screen(&mut app, 80, 24);
    press(&mut app, KeyCode::Enter);
    let text = screen(&mut app, 80, 24);
    assert!(text.contains("─ shop-staging-worker-2 ─"), "{text}");
}

#[test]
fn a_click_on_a_row_ends_the_typing_of_a_filter() {
    let mut app = loaded();
    let (x, y) = place(&mut app, "nginx:alpine");
    press(&mut app, KeyCode::Char('/'));
    mouse(&mut app, RIGHT, x, y);
    assert_eq!(sent(&press(&mut app, KeyCode::Char('S'))), [json!({"cmd": "container", "action": "stop", "id": "aaa111"})]);
    assert_eq!(sent(&press(&mut app, KeyCode::Char('r'))), [json!({"cmd": "container", "action": "restart", "id": "aaa111"})], "a key, not a letter of the filter");
}

#[test]
fn a_menu_is_of_the_marked_rows_only_when_opened_on_one_of_them() {
    let mut app = loaded();
    // db and web are marked.
    chars(&mut app, "  ");
    let (x, y) = place(&mut app, "nginx:alpine");
    mouse(&mut app, RIGHT, x, y);
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("2 containers") && !text.contains("Rename") && !text.contains("Shell"), "{text}");
    // Enter pressed twice stops nothing: the first line only copies.
    assert_eq!(press(&mut app, KeyCode::Enter), [Output::Copy("bbb222 aaa111".into())]);
    let (x, y) = place(&mut app, "job");
    mouse(&mut app, RIGHT, x, y);
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("─ job ─") && text.contains("Start") && !text.contains("Kill"), "{text}");
    assert_eq!(sent(&press(&mut app, KeyCode::Char('s'))), [json!({"cmd": "container", "action": "start", "id": "ccc333"})]);
}

#[test]
fn letting_go_of_the_button_undoes_nothing() {
    let mut app = loaded();
    let (x, y) = place(&mut app, "nginx:alpine");
    mouse(&mut app, RIGHT, x, y);
    mouse(&mut app, MouseEventKind::Up(MouseButton::Right), x, y);
    let (x, y) = place(&mut app, "Logs   ");
    mouse(&mut app, LEFT, x, y);
    for after in [MouseEventKind::Up(MouseButton::Left), MouseEventKind::Drag(MouseButton::Left), MouseEventKind::Moved] {
        mouse(&mut app, after, x, y);
    }
    assert!(screen(&mut app, 100, 30).contains("Esc back"), "still in the logs");
}

#[test]
fn a_form_typed_in_is_left_by_a_second_esc() {
    let mut app = loaded();
    let ask = |app: &mut App, labels: &[&str]| {
        let mut ctx = Ctx::default();
        ctx.prompt("x", "New network", labels.iter().map(|l| Field::new(*l, "")).collect());
        app.apply(0, ctx);
    };
    ask(&mut app, &["Name", "Subnet"]);
    press(&mut app, KeyCode::Esc);
    assert!(!screen(&mut app, 80, 24).contains("New network"), "nothing typed, nothing lost");
    ask(&mut app, &["Name", "Subnet"]);
    chars(&mut app, "ab");
    press(&mut app, KeyCode::Esc);
    assert!(screen(&mut app, 80, 24).contains("Esc again: what you typed is lost"));
    // Any other key goes on with the form.
    press(&mut app, KeyCode::Tab);
    let text = screen(&mut app, 80, 24);
    assert!(text.contains("New network") && !text.contains("Esc again"), "{text}");
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Esc);
    assert!(!screen(&mut app, 80, 24).contains("New network"));
    ask(&mut app, &["Name"]);
    chars(&mut app, "ab");
    press(&mut app, KeyCode::Esc);
    assert!(!screen(&mut app, 80, 24).contains("New network"), "one line is soon typed again");
}

#[test]
fn a_question_that_comes_over_another_is_told() {
    let mut app = loaded();
    press(&mut app, KeyCode::Enter);
    let mut ctx = Ctx::default();
    ctx.prompt("run", "Run nginx", vec![Field::new("Name", "")]);
    app.apply(1, ctx);
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("Copy ID") && text.contains("Run nginx: another dialog was open. Ask again."), "{text}");
}

#[test]
fn a_menu_whose_row_is_gone_does_nothing_to_another() {
    let mut app = loaded();
    press(&mut app, KeyCode::Enter);
    let mut now = lists();
    now["containers"].as_array_mut().unwrap().remove(1);
    app.event(now);
    app.take_output();
    assert!(sent(&press(&mut app, KeyCode::Char('S'))).is_empty());
    assert!(screen(&mut app, 100, 30).contains("nothing was done"));
}

#[test]
fn a_menu_line_that_no_longer_holds_does_nothing() {
    let state = |state: &str, status: &str| {
        let mut lists = lists();
        lists["containers"][1]["State"] = json!(state);
        lists["containers"][1]["Status"] = json!(status);
        lists
    };
    // Unpause must not pause what somebody else has unpaused meanwhile.
    let mut app = loaded();
    app.event(state("paused", "Up 3 hours (Paused)"));
    press(&mut app, KeyCode::Enter);
    assert!(screen(&mut app, 100, 30).contains("Unpause"));
    app.event(lists());
    app.take_output();
    assert!(sent(&press(&mut app, KeyCode::Char('p'))).is_empty());
    assert!(screen(&mut app, 100, 30).contains("nothing was done"));

    // db is marked and under the cursor; when it exits the filter hides it and
    // the cursor is on web, which no line of db's menu may reach.
    for line in ['e', 'l', 'y'] {
        let mut app = loaded();
        chars(&mut app, "/running");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Enter);
        let text = screen(&mut app, 100, 30);
        assert!(text.contains("─ db ─") && text.contains("Shell"), "{text}");
        app.event(state("exited", "Exited (0) 1 second ago"));
        app.take_output();
        assert!(press(&mut app, KeyCode::Char(line)).is_empty(), "{line} acted on web");
    }
}

#[test]
fn an_image_has_a_menu_too() {
    let mut app = loaded();
    app.event(image_lists());
    press(&mut app, KeyCode::Char(']'));
    app.take_output();
    // The heading of a group is no image and has no menu.
    let (x, y) = place(&mut app, "redis");
    mouse(&mut app, RIGHT, x, y);
    assert!(!screen(&mut app, 100, 30).contains("Copy name"));
    let (x, y) = place(&mut app, "bbb");
    mouse(&mut app, RIGHT, x, y);
    let text = screen(&mut app, 100, 30);
    for part in ["─ redis:7 ─", "Details", "Run", "Vulnerability scan", "Inspect", "Tag", "Push", "Copy name", "Remove", "Force remove"] {
        assert!(text.contains(part), "no {part}:\n{text}");
    }
    let (x, y) = place(&mut app, "Remove");
    assert!(sent(&mouse(&mut app, LEFT, x, y)).is_empty(), "asks first");
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("Remove 1 image name") && text.contains("redis:7"), "{text}");
    let out = sent(&press(&mut app, KeyCode::Char('y')));
    assert!(out.iter().any(|c| c["cmd"] == "rmi" && c["name"] == "redis:7"), "{out:?}");
    // Known by its digest alone: there is no name to push it to.
    let mut lists = lists();
    lists["images"] = json!([{"Id": "sha256:ccc", "RepoTags": [], "RepoDigests": [format!("redis@sha256:{}", "c".repeat(64))], "Size": 1000, "Created": 2}]);
    app.event(lists);
    app.take_output();
    press(&mut app, KeyCode::Enter);
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("Copy name") && !text.contains("Push"), "{text}");
}

#[test]
fn a_menu_fits_a_small_screen_in_ascii() {
    let mut app = App::new(Theme { depth: Depth::None, ascii: true }, screens::registry(), String::new());
    app.event(lists());
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::End);
    let text = screen(&mut app, 40, 10);
    assert!(text.is_ascii() && text.contains("Remove"), "scrolled to the line chosen:\n{text}");
    press(&mut app, KeyCode::Esc);
    let details = |text: String| text.lines().find(|l| l.contains("details")).unwrap_or_default().to_owned();
    press(&mut app, KeyCode::Char('?'));
    let help = details(screen(&mut app, 80, 40));
    assert!(help.contains("Right") && !help.contains('?'), "{help}");
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char(':'));
    chars(&mut app, "details");
    let palette = details(screen(&mut app, 80, 40));
    assert!(palette.contains("details") && screen(&mut app, 80, 40).contains("Right"), "{palette}");
}

/// A server whose Docker Engine has containers, as the backend tells it.
fn beside_docker(app: &mut App) {
    app.event(json!({"type": "prefs", "prefs": {}}));
    app.event(json!({"type": "status", "context": "default", "ours": "kiri", "pinned": null}));
    app.event(json!({"type": "importsources", "sources": [{"id": "default", "label": "Docker Engine", "running": true}]}));
    app.event(json!({"type": "inventory", "source": "default", "images": [{"name": "nginx:alpine", "size": "50MB", "have": false}], "volumes": [], "containers": [
        {"name": "shop-web", "image": "nginx:alpine", "state": "running", "running": true, "have": false},
        {"name": "old", "image": "nginx:alpine", "state": "exited", "running": false, "have": false}]}));
}

#[test]
fn who_arrives_is_asked_once_about_what_docker_has() {
    let mut app = loaded();
    beside_docker(&mut app);
    let text = screen(&mut app, 100, 30);
    for part in ["Docker Engine runs here too", "2 containers (1 running)", "shop-web,", "y yes"] {
        assert!(text.contains(part), "{part}:\n{text}");
    }
    assert!(sent(&app.take_output()).contains(&json!({"cmd": "setpref", "name": "importAsked", "value": true})));
    press(&mut app, KeyCode::Char('y'));
    assert_eq!(app.current_id(), "import");
    // No, and the next start does not ask again; the message stays.
    let mut app = loaded();
    beside_docker(&mut app);
    press(&mut app, KeyCode::Esc);
    beside_docker(&mut app);
    assert!(app.modal.is_none() && app.current_id() == "containers");
    let mut app = loaded();
    app.event(json!({"type": "prefs", "prefs": {"importAsked": true}}));
    app.event(json!({"type": "importsources", "sources": [{"id": "default", "label": "Docker Engine", "running": true}]}));
    app.event(json!({"type": "inventory", "source": "default", "images": [], "volumes": [], "containers": [{"name": "a", "have": false}]}));
    assert!(app.modal.is_none());
    assert!(screen(&mut app, 100, 30).contains("Docker Engine has 1 container not in Piri yet"));
}

#[test]
fn a_person_at_work_is_not_asked_but_told() {
    let mut app = loaded();
    press(&mut app, KeyCode::Char('j'));
    beside_docker(&mut app);
    assert!(app.modal.is_none());
    for (w, h) in [(80, 24), (120, 35), (60, 20)] {
        let text = screen(&mut app, w, h);
        assert!(text.contains("2 containers") && text.contains("running) not in Piri yet") && text.contains("M opens it"), "{w}x{h}:\n{text}");
        assert!(text.contains("● web") && text.contains("Containers"), "the list is there still, {w}x{h}:\n{text}");
    }
    // On every screen but its own and Setup, by key or by mouse.
    press(&mut app, KeyCode::Char(']'));
    assert!(screen(&mut app, 100, 30).contains("M opens it"));
    press(&mut app, KeyCode::Char('M'));
    assert_eq!(app.current_id(), "import");
    assert!(!screen(&mut app, 100, 30).contains("M opens it"));
    press(&mut app, KeyCode::Char('['));
    let (x, y) = {
        screen(&mut app, 100, 30);
        place(&mut app, "M opens it")
    };
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    assert_eq!(app.current_id(), "import");
}

#[test]
fn a_server_without_docker_hears_nothing_of_it() {
    let mut app = loaded();
    app.event(json!({"type": "prefs", "prefs": {}}));
    app.event(json!({"type": "status", "context": "kiri", "ours": "kiri"}));
    app.event(json!({"type": "importsources", "sources": [{"id": "default", "label": "Docker Engine", "running": false, "absent": true}]}));
    let text = screen(&mut app, 120, 30);
    assert!(!text.contains("M opens it") && !text.contains("docker uses"), "{text}");
    assert!(app.modal.is_none());
}
