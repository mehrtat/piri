use ratatui::crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Value, json};

use super::*;
use crate::tui::app::App;
use crate::tui::ctx::{Output, Request};
use crate::tui::theme::Depth;

/// What a screen asked for, as comparable values. Shared with the volumes and
/// networks tests.
pub(in crate::tui::screens) fn outputs(ctx: &Ctx) -> Vec<Value> {
    ctx.output
        .iter()
        .map(|o| match o {
            Output::Send(command) => serde_json::from_str(command).unwrap(),
            Output::Api { method, path, body, tag } => json!({"api": format!("{method} {path}"), "body": body, "tag": tag}),
            Output::Stream { path, registry, tag } => json!({"stream": path, "registry": registry, "tag": tag}),
            Output::StreamStop(tag) => json!({"stop": tag}),
            Output::Save { path, file, tag } => json!({"save": path, "file": file, "tag": tag}),
            Output::Copy(text) => json!({"copy": text}),
            other => json!({"other": format!("{other:?}")}),
        })
        .collect()
}

pub(in crate::tui::screens) fn press(s: &mut dyn Screen, code: KeyCode) -> Ctx {
    let mut ctx = Ctx::default();
    s.on_key(KeyEvent::from(code), &mut ctx);
    ctx
}

pub(in crate::tui::screens) fn typed(s: &mut dyn Screen, c: char) -> Ctx {
    press(s, KeyCode::Char(c))
}

pub(in crate::tui::screens) fn event(s: &mut dyn Screen, value: Value) -> Ctx {
    let mut ctx = Ctx::default();
    s.on_event(value["type"].as_str().unwrap(), &value, &mut ctx);
    ctx
}

/// The dialog asked for: its title and every line.
pub(in crate::tui::screens) fn asked(ctx: &Ctx) -> String {
    ctx.requests
        .iter()
        .filter_map(|r| match r {
            Request::Confirm { title, body, .. } => Some(format!("{title}\n{}", body.join("\n"))),
            Request::Prompt { title, fields, .. } => Some(format!("{title}\n{}", fields.iter().map(|f| format!("{}={}", f.label, f.value)).collect::<Vec<_>>().join("\n"))),
            _ => None,
        })
        .collect()
}

pub(in crate::tui::screens) fn toasts(ctx: &Ctx) -> String {
    ctx.requests.iter().filter_map(|r| if let Request::Toast(_, text) = r { Some(text.as_str()) } else { None }).collect::<Vec<_>>().join("\n")
}

pub(in crate::tui::screens) fn drawn(s: &mut dyn Screen, w: u16, h: u16) -> String {
    let area = Rect::new(0, 0, w, h);
    let mut buf = Buffer::empty(area);
    s.render(area, &mut buf, &Theme { depth: Depth::Ansi256, ascii: false }, true);
    rows(&buf)
}

fn rows(buf: &Buffer) -> String {
    let area = buf.area;
    (0..area.height).map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_owned()).collect::<Vec<_>>().join("\n")
}

/// The whole terminal UI showing screen `at` after `events`; also written to
/// `$PIRI_TUI_RENDERS/<name>-<w>x<h>.txt` when that is set.
pub(in crate::tui::screens) fn whole(name: &str, at: usize, events: &[Value], w: u16, h: u16) -> String {
    let mut app = App::new(Theme { depth: Depth::Ansi256, ascii: false }, crate::tui::screens::registry(), "server".into());
    app.show(at);
    app.event(json!({"type": "state", "state": "running"}));
    for e in events {
        app.event(e.clone());
    }
    let area = Rect::new(0, 0, w, h);
    let mut buf = Buffer::empty(area);
    app.render(area, &mut buf);
    // The pane beside or under the list fills on the tick after the first draw.
    app.tick(std::time::Instant::now());
    for e in events {
        app.event(e.clone());
    }
    let mut buf = Buffer::empty(area);
    app.render(area, &mut buf);
    let text = rows(&buf);
    if let Some(dir) = std::env::var_os("PIRI_TUI_RENDERS") {
        let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{name}-{w}x{h}.txt")), &text);
    }
    text
}

const NGINX: &str = "sha256:aaaaaaaaaaaa1111";
const PG: &str = "sha256:bbbbbbbbbbbb2222";
const DANGLING: &str = "sha256:cccccccccccc3333";

pub(in crate::tui::screens) fn lists() -> Value {
    json!({"type": "lists",
        "images": [
            {"Id": NGINX, "RepoTags": ["nginx:alpine", "nginx:1.29"], "RepoDigests": [], "Size": 52_428_800.0, "Created": 1_790_000_000},
            {"Id": PG, "RepoTags": ["postgres:17"], "Size": 157_286_400.0, "Created": 1_780_000_000},
            {"Id": DANGLING, "RepoTags": [], "RepoDigests": [], "Size": 1048576.0, "Created": 1_770_000_000},
        ],
        "containers": [
            {"Id": "web1", "Names": ["/web"], "State": "running", "ImageID": NGINX,
             "Mounts": [{"Type": "volume", "Name": "site", "Destination": "/usr/share/nginx/html", "RW": false}],
             "NetworkSettings": {"Networks": {"shop": {"IPAddress": "10.20.0.2"}}}},
            {"Id": "old1", "Names": ["/old-db"], "State": "exited", "ImageID": PG,
             "Mounts": [{"Type": "volume", "Name": "pgdata", "Destination": "/var/lib/postgresql/data", "RW": true}],
             "NetworkSettings": {"Networks": {"shop": {"IPAddress": ""}}}},
            {"Id": "p", "Names": ["/probe"], "State": "created", "ImageID": DANGLING, "Labels": {"io.kiri.probe": "1"}},
        ],
    })
}

fn images() -> Images {
    let mut s = Images::default();
    event(&mut s, lists());
    s
}

/// The cursor on the row of this name.
fn on(s: &mut Images, reference: &str) {
    press(s, KeyCode::Home);
    for _ in 0..8 {
        if s.table.current_id().is_some_and(|k| k.ends_with(&format!("\u{1}{reference}"))) {
            return;
        }
        press(s, KeyCode::Down);
    }
    panic!("no row {reference}");
}

#[test]
fn every_name_is_a_row_under_its_repository() {
    let mut s = images();
    assert_eq!(s.count(), Some(3));
    let text = drawn(&mut s, 80, 24);
    for part in ["Images 3, 201 MB", "nginx", "postgres", "<untagged>", "alpine", "1.29", "web", "old-db", "50.0 MB"] {
        assert!(text.contains(part), "{part}:\n{text}");
    }
    assert!(!text.contains("probe"), "{text}");
}

#[test]
fn another_name_of_an_image_only_untags() {
    let mut s = images();
    on(&mut s, "nginx:1.29");
    let ctx = typed(&mut s, 'd');
    assert!(outputs(&ctx).is_empty(), "asks first");
    let question = asked(&ctx);
    assert!(question.starts_with("Remove\n") && question.contains("only this name"), "{question}");
    assert!(!question.contains("web"), "{question}");
    let mut yes = Ctx::default();
    s.on_confirm("remove", &mut yes);
    assert_eq!(outputs(&yes), [json!({"cmd": "rmi", "name": "nginx:1.29", "value": []})]);
}

#[test]
fn a_stopped_containers_image_takes_the_container_with_it() {
    let mut s = images();
    on(&mut s, "postgres:17");
    let question = asked(&typed(&mut s, 'd'));
    assert!(question.contains("stopped containers") && question.contains("old-db"), "{question}");
    let mut yes = Ctx::default();
    s.on_confirm("remove", &mut yes);
    assert_eq!(outputs(&yes), [json!({"cmd": "rmi", "name": "postgres:17", "value": ["old1"]})]);
}

#[test]
fn in_use_by_a_running_container_the_container_goes_first() {
    let mut s = images();
    on(&mut s, "nginx:1.29");
    typed(&mut s, ' ');
    on(&mut s, "nginx:alpine");
    typed(&mut s, ' ');
    let question = asked(&typed(&mut s, 'd'));
    assert!(question.starts_with("Force remove\n") && question.contains("RUNNING") && question.contains("web"), "{question}");
    let mut yes = Ctx::default();
    s.on_confirm("remove", &mut yes);
    assert_eq!(outputs(&yes), [json!({"api": "DELETE /containers/web1?force=1&v=1", "body": null, "tag": "images:kill:web1"})]);
    let gone = event(&mut s, json!({"type": "tui-api", "tag": "images:kill:web1", "ok": true}));
    assert_eq!(outputs(&gone), [json!({"cmd": "rmi", "name": "nginx:1.29", "value": []}), json!({"cmd": "rmi", "name": "nginx:alpine", "value": []})]);
}

#[test]
fn a_container_that_stays_keeps_its_image() {
    let mut s = images();
    on(&mut s, "nginx:1.29");
    typed(&mut s, ' ');
    typed(&mut s, ' ');
    typed(&mut s, 'd');
    s.on_confirm("remove", &mut Ctx::default());
    let failed = event(&mut s, json!({"type": "tui-api", "tag": "images:kill:web1", "ok": false, "error": "no"}));
    assert!(outputs(&failed).is_empty());
}

#[test]
fn prune_says_what_goes_and_sends_the_filter() {
    let mut s = images();
    let question = asked(&typed(&mut s, 'z'));
    assert!(question.contains("cccccccccccc") && !question.contains("nginx"), "{question}");
    let mut yes = Ctx::default();
    s.on_confirm("prune-dangling", &mut yes);
    assert_eq!(outputs(&yes)[0]["api"], "POST /images/prune?filters=%7B%22dangling%22:%5B%22true%22%5D%7D");
    let mut yes = Ctx::default();
    s.on_confirm("prune-all", &mut yes);
    assert_eq!(outputs(&yes)[0]["api"], "POST /images/prune?filters=%7B%22dangling%22:%5B%22false%22%5D%7D");
    let done = event(&mut s, json!({"type": "tui-api", "tag": "images:prune", "ok": true, "body": {"ImagesDeleted": [{"Untagged": "a"}, {"Deleted": "b"}], "SpaceReclaimed": 1048576}}));
    assert_eq!(toasts(&done), "Removed 1 image name, freed 1.0 MB");
    assert_eq!(outputs(&done), [json!({"cmd": "refresh"})]);
}

#[test]
fn force_remove_asks_and_goes_to_the_engine() {
    let mut s = images();
    on(&mut s, "postgres:17");
    assert!(asked(&typed(&mut s, 'X')).contains("postgres:17"));
    let mut yes = Ctx::default();
    s.on_confirm("force", &mut yes);
    assert_eq!(outputs(&yes), [json!({"api": "DELETE /images/postgres:17?force=1", "body": null, "tag": "images:force:postgres:17"})]);
}

#[test]
fn a_stopped_engine_is_said() {
    let mut s = images();
    event(&mut s, json!({"type": "state", "state": "stopped"}));
    assert!(drawn(&mut s, 80, 24).contains("engine stopped"));
    event(&mut s, json!({"type": "lists", "images": []}));
    assert!(drawn(&mut s, 80, 24).contains("The engine is stopped."));
    event(&mut s, json!({"type": "state", "state": "running"}));
    assert!(!drawn(&mut s, 80, 24).contains("stopped"));
}

#[test]
fn tag_and_push() {
    let mut s = images();
    on(&mut s, "postgres:17");
    assert!(asked(&typed(&mut s, 't')).contains("New name"));
    let mut sent = Ctx::default();
    s.on_prompt("tag", vec!["ghcr.io/me/pg:17".into()], &mut sent);
    assert_eq!(outputs(&sent)[0]["api"], "POST /images/postgres:17/tag?repo=ghcr.io/me/pg&tag=17");
    let ask = typed(&mut s, 'u');
    assert!(outputs(&ask).is_empty() && asked(&ask).contains("Upload postgres:17 to docker.io"), "{}", asked(&ask));
    let mut yes = Ctx::default();
    s.on_confirm("push", &mut yes);
    assert_eq!(outputs(&yes), [json!({"stream": "/images/postgres/push?tag=17", "registry": "postgres", "tag": "images:push:1"})]);
    // Back from the transfers to the list.
    press(&mut s, KeyCode::Esc);
    on(&mut s, DANGLING);
    assert!(toasts(&typed(&mut s, 'u')).contains("Tag it"));
}

#[test]
fn a_pull_shows_every_layer_and_the_mirror_and_can_be_cancelled() {
    let mut s = images();
    let mut ctx = Ctx::default();
    assert!(s.start_pull("alpine", &mut ctx));
    assert_eq!(outputs(&ctx), [json!({"stream": "/images/create?fromImage=alpine&tag=latest", "registry": "alpine", "tag": "images:pull:1"})]);
    let line = |s: &mut Images, line: Value| event(s, json!({"type": "tui-stream", "tag": "images:pull:1", "line": line}));
    line(&mut s, json!({"status": "Pulling from library/alpine", "id": "latest"}));
    line(&mut s, json!({"status": "Pulling fs layer", "progressDetail": {}, "id": "0123456789ab", "size": 4194304}));
    line(&mut s, json!({"status": "Downloading", "progressDetail": {"current": 1048576, "total": 4194304}, "id": "0123456789ab"}));
    line(&mut s, json!({"status": "mirror.example: 404; trying the next registry\u{1b}]0;x\u{7}"}));
    let text = drawn(&mut s, 120, 35);
    for part in ["pull alpine:latest from docker.io", "25%", "0123456789ab", "Downloading", "1.0 MB of 4.0 MB", "trying the next registry"] {
        assert!(text.contains(part), "{part}:\n{text}");
    }
    assert!(!text.contains('\u{1b}'));
    line(&mut s, json!({"status": "Pulled from the mirror docker.arvancloud.ir"}));
    assert!(drawn(&mut s, 120, 35).contains("from the mirror docker.arvancloud.ir (for docker.io)"));
    // Back on the list it stays in view, and c cancels it after a yes.
    press(&mut s, KeyCode::Esc);
    assert!(drawn(&mut s, 80, 24).contains("pull alpine:latest"));
    let ask = typed(&mut s, 'c');
    assert!(outputs(&ask).is_empty() && asked(&ask).contains("Stop the pull of alpine:latest?"), "{}", asked(&ask));
    let mut cancel = Ctx::default();
    s.on_confirm("cancel", &mut cancel);
    assert_eq!(outputs(&cancel), [json!({"stop": "images:pull:1"})]);
    assert_eq!(s.on_quit().unwrap(), "The pull of alpine:latest is not finished: it stops.");
    let done = event(&mut s, json!({"type": "tui-stream", "tag": "images:pull:1", "done": true, "cancelled": true}));
    assert_eq!(s.on_quit(), None);
    assert!(toasts(&done).contains("cancelled"));
    assert_eq!(outputs(&done), [json!({"cmd": "refresh"})]);
}

#[test]
fn a_failed_pull_shows_the_engines_words_in_full() {
    let mut s = images();
    s.start_pull("ghcr.io/o/app:2", &mut Ctx::default());
    let why = "manifest for ghcr.io/o/app:2 not found: manifest unknown; this sentence is long enough to need a second line on a narrow screen END";
    event(&mut s, json!({"type": "tui-stream", "tag": "images:pull:1", "done": true, "error": why}));
    assert!(drawn(&mut s, 80, 24).contains("END"));
}

#[test]
fn the_hub_is_searched_once_typing_stops_and_a_tag_is_picked() {
    let mut s = images();
    typed(&mut s, 'p');
    for c in "ngi".chars() {
        assert!(outputs(&typed(&mut s, c)).is_empty());
    }
    let mut ctx = Ctx::default();
    s.tick(&mut ctx);
    assert!(outputs(&ctx).is_empty(), "still being typed");
    s.tick(&mut ctx);
    assert_eq!(outputs(&ctx), [json!({"cmd": "hubsearch", "name": "ngi"})]);
    // q and / are letters here, not the app's keys.
    assert!(s.on_key(KeyEvent::from(KeyCode::Char('q')), &mut Ctx::default()));
    press(&mut s, KeyCode::Backspace);
    event(&mut s, json!({"type": "hub", "kind": "search", "key": "ngi", "error": null, "items": [
        {"name": "nginx", "description": "Official\u{1b}[31m build", "stars": 20000, "official": true},
        {"name": "bad name", "description": "", "stars": 1, "official": false},
    ]}));
    let text = drawn(&mut s, 120, 35);
    assert!(text.contains("Pull exactly: ngi") && text.contains("nginx") && text.contains("20000") && !text.contains("bad name"), "{text}");
    assert!(!text.contains('\u{1b}'));
    press(&mut s, KeyCode::Down);
    let pick = press(&mut s, KeyCode::Enter);
    assert_eq!(outputs(&pick), [json!({"cmd": "hubtags", "name": "nginx"})]);
    event(&mut s, json!({"type": "hub", "kind": "tags", "key": "nginx", "items": ["latest", "1.29-alpine", "1.28"]}));
    typed(&mut s, 'a');
    typed(&mut s, 'l');
    let pull = press(&mut s, KeyCode::Enter);
    assert_eq!(outputs(&pull)[0]["stream"], "/images/create?fromImage=nginx&tag=1.29-alpine", "the filter left one");
}

#[test]
fn a_full_reference_is_pulled_as_typed_and_a_bad_one_is_refused() {
    let mut s = images();
    typed(&mut s, 'p');
    s.on_paste("ghcr.io/owner/app:1.2", &mut Ctx::default());
    let pull = press(&mut s, KeyCode::Enter);
    assert_eq!(outputs(&pull), [json!({"stream": "/images/create?fromImage=ghcr.io/owner/app&tag=1.2", "registry": "ghcr.io/owner/app", "tag": "images:pull:1"})]);
    let mut ctx = Ctx::default();
    assert!(!s.start_pull("Not A Name", &mut ctx));
    assert!(outputs(&ctx).is_empty());
}

#[test]
fn details_are_asked_of_the_engine_and_secrets_stay_hidden() {
    let mut s = images();
    on(&mut s, "postgres:17");
    let open = press(&mut s, KeyCode::Right);
    assert_eq!(outputs(&open), [json!({"api": "GET /images/postgres:17/json", "body": null, "tag": "images:inspect:postgres:17"})]);
    event(&mut s, json!({"type": "tui-api", "tag": "images:inspect:postgres:17", "ok": true, "body": {
        "Os": "linux", "Architecture": "amd64", "Created": "2026-12-01T00:00:00Z",
        "Config": {"Env": ["POSTGRES_PASSWORD=hunter2", "LANG=C\u{1b}[2J"], "Cmd": ["postgres"], "ExposedPorts": {"5432/tcp": {}}},
    }}));
    let text = drawn(&mut s, 80, 24);
    assert!(text.contains("5432/tcp") && text.contains("linux/amd64") && text.contains("old-db"), "{text}");
    assert!(!text.contains("hunter2") && !text.contains('\u{1b}'), "{text}");
    typed(&mut s, '4');
    assert!(!drawn(&mut s, 80, 24).contains("hunter2"));
    assert!(!format!("{:?}", typed(&mut s, 'y').output).contains("hunter2"));
    typed(&mut s, 'x');
    assert!(drawn(&mut s, 80, 24).contains("hunter2"));
    typed(&mut s, 'x');
    let layers = typed(&mut s, '2');
    assert_eq!(outputs(&layers)[0]["api"], "GET /kiri/images/layers?name=postgres:17");
    event(&mut s, json!({"type": "tui-api", "tag": "images:layers:postgres:17", "ok": true, "body": {"images": [{"platform": "linux/amd64", "size": 100, "layers": [
        {"by": "ENV API_TOKEN=two words", "size": 0, "empty": true},
        {"by": "RUN apk add curl", "size": 2048, "empty": false, "base": true},
    ]}]}}));
    let text = drawn(&mut s, 80, 24);
    assert!(text.contains("RUN apk add curl") && text.contains("2.0 KB") && !text.contains("words"), "{text}");
}

#[test]
fn a_scan_is_started_read_filtered_and_its_sbom_saved() {
    let mut s = images();
    on(&mut s, "postgres:17");
    let open = typed(&mut s, 'v');
    assert_eq!(outputs(&open)[1], json!({"api": "GET /kiri/images/scans?name=postgres:17", "body": null, "tag": "images:scans:postgres:17"}));
    assert!(toasts(&typed(&mut s, 'S')).contains("Scan the image first"));
    event(&mut s, json!({"type": "tui-api", "tag": "images:scans:postgres:17", "ok": true, "body": {"scans": []}}));
    assert!(drawn(&mut s, 120, 35).contains("Not scanned yet"));
    assert_eq!(outputs(&typed(&mut s, 's')), [json!({"cmd": "scan", "name": "postgres:17"})]);
    event(&mut s, json!({"type": "scanprogress", "name": "postgres:17", "phase": "Downloading the database", "pct": 40}));
    assert!(drawn(&mut s, 120, 35).contains("Downloading the database"));
    let done = event(&mut s, json!({"type": "scanresult", "name": "postgres:17", "result": {"scanned": 1_790_000_000u64, "packages": 150, "vulns": [
        {"id": "CVE-2026-1", "severity": "Critical", "package": "openssl", "version": "3.0.1", "fixed": ["3.0.2"], "url": "https://nvd.example/CVE-2026-1", "description": "Bad\u{1b}[2J thing", "by": "RUN apk add openssl"},
        {"id": "CVE-2026-2", "severity": "Low", "package": "zlib", "version": "1.3", "fixed": [], "url": "", "description": ""},
    ]}}));
    assert_eq!(outputs(&done)[0]["api"], "GET /kiri/images/scans?name=postgres:17");
    let text = drawn(&mut s, 120, 35);
    for part in ["Critical 1", "Low 1", "150 packages", "CVE-2026-1", "openssl 3.0.1"] {
        assert!(text.contains(part), "{part}:\n{text}");
    }
    press(&mut s, KeyCode::Enter);
    let advisory = drawn(&mut s, 120, 35);
    assert!(advisory.contains("https://nvd.example/CVE-2026-1") && advisory.contains("3.0.2") && !advisory.contains('\u{1b}'), "{advisory}");
    assert_eq!(outputs(&typed(&mut s, 'y')), [json!({"copy": "https://nvd.example/CVE-2026-1"})]);
    press(&mut s, KeyCode::Esc);
    // f: Critical only; F: only with a fix.
    typed(&mut s, 'f');
    assert!(!drawn(&mut s, 120, 35).contains("CVE-2026-2"));
    assert!(asked(&typed(&mut s, 'S')).contains("~/postgres-17.cdx.json"));
    let mut save = Ctx::default();
    s.on_prompt("sbom", vec!["~/pg.json".into()], &mut save);
    assert_eq!(outputs(&save), [json!({"save": "/kiri/images/sbom?name=postgres:17&at=1790000000", "file": "~/pg.json", "tag": "images:sbom"})]);
    let saved = event(&mut s, json!({"type": "tui-saved", "tag": "images:sbom", "file": "/home/u/pg.json", "error": null}));
    assert!(toasts(&saved).contains("/home/u/pg.json"));
    typed(&mut s, 'h');
    event(&mut s, json!({"type": "tui-api", "tag": "images:scans:postgres:17", "ok": true, "body": {"scans": [
        {"scanned": 1_790_000_000u64, "vulns": 2, "fixable": 1, "counts": {"Critical": 1}},
        {"scanned": 1_780_000_000u64, "vulns": 9, "fixable": 3, "counts": {"High": 4}},
    ]}}));
    assert!(drawn(&mut s, 120, 35).contains("9 found"));
    press(&mut s, KeyCode::Down);
    assert_eq!(outputs(&press(&mut s, KeyCode::Enter))[0]["api"], "GET /kiri/images/scan?name=postgres:17&at=1780000000");
}

#[test]
fn a_failed_scan_says_why_and_does_not_wait() {
    let mut s = images();
    on(&mut s, "postgres:17");
    typed(&mut s, 'v');
    event(&mut s, json!({"type": "tui-api", "tag": "images:scans:postgres:17", "ok": true, "body": {"scans": [{"scanned": 5u64}]}}));
    typed(&mut s, 's');
    let failed = event(&mut s, json!({"type": "scanresult", "name": "postgres:17", "error": "grype could not be downloaded"}));
    assert!(toasts(&failed).contains("grype could not be downloaded"));
    let text = drawn(&mut s, 120, 35);
    assert!(text.contains("grype could not be downloaded") && !text.contains("Loading"), "{text}");
}

#[test]
fn run_asks_what_the_image_needs_and_holds_to_it() {
    let mut s = images();
    on(&mut s, "postgres:17");
    let start = typed(&mut s, 'R');
    assert_eq!(outputs(&start), [json!({"cmd": "needs", "name": "postgres:17"})]);
    let needs = json!({"type": "needs", "image": "postgres:17", "vars": [{"name": "POSTGRES_PASSWORD", "alts": [], "instead": ["POSTGRES_HOST_AUTH_METHOD"], "why": "the database needs a superuser password"}]});
    let form = event(&mut s, needs.clone());
    assert!(asked(&form).contains("POSTGRES_PASSWORD (or POSTGRES_HOST_AUTH_METHOD): the database needs"), "{}", asked(&form));
    let values = |v: [&str; 7]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let mut ctx = Ctx::default();
    s.on_prompt("run", values(["", "", "", "", "", "", "no"]), &mut ctx);
    assert!(outputs(&ctx).is_empty() && toasts(&ctx).contains("POSTGRES_PASSWORD is needed"), "{}", toasts(&ctx));
    // Variables alone: the window's own Run.
    let mut ctx = Ctx::default();
    s.on_prompt("run", values(["", "", "", "pw word", "TZ=UTC", "", "no"]), &mut ctx);
    assert_eq!(outputs(&ctx), [json!({"cmd": "run", "name": "postgres:17", "value": ["TZ=UTC", "POSTGRES_PASSWORD=pw word"]})]);
}

#[test]
fn run_with_settings_creates_then_starts_and_cleans_up_a_failure() {
    let mut s = images();
    on(&mut s, "nginx:alpine");
    typed(&mut s, 'R');
    event(&mut s, json!({"type": "needs", "image": "nginx:alpine", "vars": []}));
    let mut ctx = Ctx::default();
    let values = ["web2", "127.0.0.1:8081:80, 53:53/udp", "site:/srv:ro", "GREETING='hello world'", "nginx -g 'daemon off;'", "on-failure:3"];
    s.on_prompt("run", values.iter().map(|v| (*v).to_owned()).collect(), &mut ctx);
    assert_eq!(outputs(&ctx), [json!({"api": "POST /containers/create?name=web2", "tag": "images:create:nginx:alpine", "body": {
        "Image": "nginx:alpine", "Env": ["GREETING=hello world"], "Tty": true, "OpenStdin": true,
        "Cmd": ["nginx", "-g", "daemon off;"],
        "ExposedPorts": {"80/tcp": {}, "53/udp": {}},
        "HostConfig": {"Binds": ["site:/srv:ro"], "RestartPolicy": {"Name": "on-failure", "MaximumRetryCount": 3}, "PublishAllPorts": false,
            "PortBindings": {"80/tcp": [{"HostIp": "127.0.0.1", "HostPort": "8081"}], "53/udp": [{"HostIp": "", "HostPort": "53"}]}},
    }})]);
    let created = event(&mut s, json!({"type": "tui-api", "tag": "images:create:nginx:alpine", "ok": true, "body": {"Id": "new1"}}));
    assert_eq!(outputs(&created)[0]["api"], "POST /containers/new1/start");
    let failed = event(&mut s, json!({"type": "tui-api", "tag": "images:start:new1", "ok": false, "error": "port is already allocated"}));
    assert_eq!(outputs(&failed)[0]["api"], "DELETE /containers/new1?force=1");
    // The form comes back as it was filled.
    typed(&mut s, 'R');
    assert!(asked(&event(&mut s, json!({"type": "needs", "image": "nginx:alpine", "vars": []}))).contains("web2"));
}

#[test]
fn a_wrong_port_volume_name_or_restart_is_said() {
    let mut s = images();
    on(&mut s, "nginx:alpine");
    for values in [["", "eighty", "", "", "", "no"], ["", "", "nodest", "", "", "no"], ["-x", "", "", "", "", "no"], ["", "", "", "noequals", "", "no"], ["", "", "", "", "'open", "no"], ["", "", "", "", "", "sometimes"]] {
        typed(&mut s, 'R');
        event(&mut s, json!({"type": "needs", "image": "nginx:alpine", "vars": []}));
        let mut ctx = Ctx::default();
        s.on_prompt("run", values.iter().map(|v| (*v).to_owned()).collect(), &mut ctx);
        assert!(outputs(&ctx).is_empty() && !toasts(&ctx).is_empty(), "{values:?}");
    }
}

#[test]
fn the_screen_holds_at_80x24_and_120x35() {
    let inspect = json!({"type": "tui-api", "tag": "images:inspect:nginx:1.29", "ok": true, "body": {"Created": "2026-09-01T10:00:00Z", "Os": "linux", "Architecture": "amd64", "Config": {"Cmd": ["nginx", "-g", "daemon off;"], "ExposedPorts": {"80/tcp": {}}, "Env": ["NGINX_VERSION=1.29"]}}});
    let events = [lists(), inspect];
    for (w, h) in [(80, 24), (120, 35)] {
        let text = whole("images", 1, &events, w, h);
        assert!(text.contains("nginx") && text.contains("Images 3"), "{text}");
        assert!(h < 35 || text.contains("linux/amd64"), "{text}");
    }
}
