//! The importer on a Linux host: which Docker engines are beside Piri, how
//! the docker CLI reaches them without the person's own docker settings being
//! touched, and `--move`: a container that runs in Docker is stopped there,
//! copied with its volumes, and started in Piri; when anything goes wrong it
//! is started in Docker again.

use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Filled, anonymous, cli, container_with, gnu_tar, has, helper, image, json_lines, json_lines_found, kiri_states, known, label, source_gnu_helper, users, volumes_of};
use crate::client;

/// How long a container has to go on running in Piri to count as moved.
const SETTLE: Duration = Duration::from_secs(3);
/// As long as one that falls over and is started again by its restart policy
/// has to find its feet: it may only be waiting for a neighbour.
const SETTLE_RESTARTS: Duration = Duration::from_secs(20);

/// What is known of an engine beside Piri.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Running,
    /// It runs, and this account may not use its socket.
    Denied,
    /// Installed, with containers of its own, and not running.
    Stopped,
    Absent,
}

/// Docker's own socket when it is not at its usual place, for the tests too.
fn docker_socket() -> Option<PathBuf> {
    std::env::var_os("PIRI_DOCKER_SOCKET").filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn socket_of(id: &str) -> Option<PathBuf> {
    match id {
        "default" => Some(docker_socket().unwrap_or_else(|| PathBuf::from("/var/run/docker.sock"))),
        // SAFETY: getuid only reads this process's credentials.
        "rootless" => Some(PathBuf::from(format!("/run/user/{}/docker.sock", unsafe { libc::getuid() }))),
        "desktop-linux" => std::env::var_os("HOME").map(|h| Path::new(&h).join(".docker/desktop/docker.sock")),
        _ => None,
    }
}

/// Docker Engine is installed, and has kept something.
fn installed() -> bool {
    ["/usr/bin/dockerd", "/usr/sbin/dockerd", "/usr/local/bin/dockerd"].iter().any(|p| Path::new(p).exists()) && Path::new("/var/lib/docker").exists()
}

/// Docker is stopped and systemd holds its socket: a connection would start
/// it, and with it every container it starts at boot. Looking must not.
fn asleep() -> bool {
    let out = Command::new("systemctl").args(["is-active", "docker.socket", "docker.service"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.is_ok_and(|o| holds_only_the_socket(&String::from_utf8_lossy(&o.stdout)))
}

fn holds_only_the_socket(said: &str) -> bool {
    let mut lines = said.lines();
    lines.next() == Some("active") && matches!(lines.next(), Some("inactive" | "failed"))
}

fn at_socket(sock: &Path) -> Found {
    match UnixStream::connect(sock) {
        // Piri serves Docker's own path where no Docker does.
        Ok(_) => match client::request_at(sock, "GET", "/version") {
            Ok(r) if r.ok() && r.json()["KiriVersion"].is_null() => Found::Running,
            _ => Found::Absent,
        },
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let real = |p: &Path| std::fs::canonicalize(p).ok();
            let ours = client::socket().ok().and_then(|s| real(&s));
            if ours.is_some() && ours == real(sock) { Found::Absent } else { Found::Denied }
        }
        Err(_) => Found::Absent,
    }
}

pub fn look(id: &str) -> Found {
    let usual = id == "default" && docker_socket().is_none();
    if usual && installed() && asleep() {
        return Found::Stopped;
    }
    match socket_of(id).map_or(Found::Absent, |s| at_socket(&s)) {
        Found::Absent if usual && installed() => Found::Stopped,
        found => found,
    }
}

/// Every engine that is here. Docker Engine is always listed, so there is
/// something to say; `absent` when it is not installed. One this account may
/// not read counts as running: its inventory then says why.
pub fn sources() -> Vec<Value> {
    super::SOURCES
        .iter()
        .filter_map(|(id, label)| {
            let found = look(id);
            (found != Found::Absent || *id == "default").then(|| {
                json!({
                    "id": id, "label": label, "running": matches!(found, Found::Running | Found::Denied),
                    "denied": found == Found::Denied, "stopped": found == Found::Stopped, "absent": found == Found::Absent,
                })
            })
        })
        .collect()
}

/// `id`, when it can be read from now; else what to do about it.
pub fn usable(id: &str) -> io::Result<&'static str> {
    let id = known(id)?;
    let who = label(id);
    match look(id) {
        Found::Running => Ok(id),
        Found::Denied => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("this account may not read {who}: run it with sudo (sudo piri tui, sudo piri import), or join Docker's group (sudo usermod -aG docker \"$USER\") and log in again"),
        )),
        Found::Stopped => Err(io::Error::other(format!("{who} is installed but not running: sudo systemctl start docker"))),
        Found::Absent => Err(io::Error::other(format!("{who} isn't installed or running here"))),
    }
}

/// A docker configuration of the importer's own, with a context for Piri and
/// for each source: `docker --context kiri` works for an account that has
/// none, and the person's contexts and logins are not written to.
fn config() -> io::Result<&'static Path> {
    static DIR: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    DIR.get_or_init(|| make_config().map_err(|e| format!("the importer's docker settings: {e}"))).as_deref().map_err(|e| io::Error::other(e.clone()))
}

fn make_config() -> io::Result<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let dir = crate::ui::xdg_config_dir(env("XDG_CONFIG_HOME").as_deref(), env("HOME").as_deref()).ok_or_else(|| io::Error::other("HOME is not set"))?.join("kiri/import-docker");
    let mut ends = vec![(crate::flavor::CONTEXT.get(), client::socket()?)];
    // "default" is docker's own word, for what DOCKER_HOST says (see `aim`).
    ends.extend(super::SOURCES.iter().filter(|(id, _)| *id != "default").filter_map(|(id, _)| Some((*id, socket_of(id)?))));
    for (name, socket) in ends {
        crate::dockerctx::write_context(&crate::dockerctx::context_meta(&dir, name), name, "", &format!("unix://{}", socket.display()))?;
    }
    Ok(dir)
}

/// Points a docker CLI at the importer's own settings. Piri's `docker`
/// wrapper would set DOCKER_HOST to Piri when nothing else does, and make
/// `--context default` Piri as well.
pub fn aim(cmd: &mut Command) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let docker = socket_of("default").unwrap_or_default();
    cmd.env("DOCKER_CONFIG", config()?).env("DOCKER_HOST", OsString::from(format!("unix://{}", docker.display())));
    if HELD.load(Ordering::SeqCst) {
        // Ctrl-C is for the move to hear, not for the docker that puts a
        // container back.
        cmd.process_group(0);
    }
    Ok(())
}

/// Adds to the inventory's containers what a move has to know.
pub fn enrich(ctx: &str, containers: &mut [Value]) -> io::Result<()> {
    let names: Vec<&str> = containers.iter().filter_map(|c| c["name"].as_str()).collect();
    if names.is_empty() {
        return Ok(());
    }
    let infos = json_lines_found(ctx, &[&["container", "inspect", "--format", "{{json .}}"][..], &names].concat())?;
    let more: Vec<(String, Value)> = infos.iter().map(|i| (name_of(i), facts(i, &infos))).collect();
    for c in containers {
        if let Some((_, facts)) = more.iter().find(|(n, _)| c["name"] == n.as_str())
            && let (Some(c), Some(facts)) = (c.as_object_mut(), facts.as_object())
        {
            c.extend(facts.clone());
        }
    }
    Ok(())
}

fn name_of(info: &Value) -> String {
    info["Name"].as_str().unwrap_or("").trim_start_matches('/').to_owned()
}

fn running(info: &Value) -> bool {
    ["Running", "Restarting", "Paused"].iter().any(|k| info["State"][k] == true)
}

/// The name of the container whose network `info` joins, among `all`.
fn joins(info: &Value, all: &[Value]) -> Option<String> {
    let target = info["HostConfig"]["NetworkMode"].as_str()?.strip_prefix("container:")?;
    Some(all.iter().find(|i| i["Id"].as_str().is_some_and(|id| id.starts_with(target)) || name_of(i) == target).map_or_else(|| target.to_owned(), name_of))
}

fn facts(info: &Value, all: &[Value]) -> Value {
    let networks: Vec<&String> = info["NetworkSettings"]["Networks"].as_object().into_iter().flatten().map(|(k, _)| k).filter(|k| !["bridge", "host", "none", "default"].contains(&k.as_str())).collect();
    let mut ports: Vec<&str> = info["HostConfig"]["PortBindings"]
        .as_object()
        .into_iter()
        .flatten()
        .flat_map(|(_, b)| b.as_array().into_iter().flatten())
        .filter_map(|b| b["HostPort"].as_str())
        .filter(|p| !p.is_empty())
        .collect();
    ports.sort_unstable();
    ports.dedup();
    json!({
        "running": running(info), "project": info["Config"]["Labels"]["com.docker.compose.project"], "volumes": volumes_of(info),
        "networks": networks, "ports": ports, "joins": joins(info, all), "fixed": stays(info), "note": lost(info),
    })
}

/// Why a container cannot be moved at all, when it cannot.
fn stays(info: &Value) -> Option<String> {
    let (labels, hc) = (&info["Config"]["Labels"], &info["HostConfig"]);
    if labels["com.docker.swarm.service.id"].is_string() {
        return Some("Docker Swarm runs it and would start another in its place: remove the service there first".into());
    }
    if labels["io.kubernetes.pod.name"].is_string() {
        return Some("Kubernetes runs it, through Docker".into());
    }
    if hc["VolumesFrom"].as_array().is_some_and(|v| !v.is_empty()) {
        return Some("it was made with --volumes-from, which Piri would not carry over: make it again in Piri".into());
    }
    if hc["AutoRemove"] == true && running(info) {
        return Some("it was started with --rm: Docker deletes it as soon as it stops, so there would be no way back. Copy it, or run it again in Piri".into());
    }
    if info["State"]["Paused"] == true {
        return Some("it is paused: unpause or stop it in Docker first".into());
    }
    None
}

/// What a container had in Docker and does not have in Piri, if anything:
/// Piri picks a network's addresses itself, and does not pin CPUs.
fn lost(info: &Value) -> Option<String> {
    let address = info["NetworkSettings"]["Networks"]
        .as_object()
        .into_iter()
        .flatten()
        .find_map(|(n, e)| Some((n, e["IPAMConfig"]["IPv4Address"].as_str().filter(|a| !a.is_empty())?)))
        .map(|(net, ip)| format!("it had the fixed address {ip} on {net}; Piri gives it another"));
    let pinned = info["HostConfig"]["CpusetCpus"].as_str().filter(|c| !c.is_empty()).map(|c| format!("it was pinned to the CPUs {c}; in Piri it is not"));
    let lost: Vec<String> = address.into_iter().chain(pinned).collect();
    (!lost.is_empty()).then(|| lost.join("; "))
}

/// The GPUs a container was given, which the importer of the other systems
/// leaves out: here it is the same machine.
pub fn keep_options(host: &mut Value, was: &Value) {
    if was["DeviceRequests"].as_array().is_some_and(|d| !d.is_empty()) {
        host["DeviceRequests"] = was["DeviceRequests"].clone();
    }
}

/// The source's volume `name` is a mount of something (`o=bind`, NFS, …), not
/// files of its own: Piri gets a volume with the same options, and nothing is
/// copied. `false` for an ordinary one.
pub fn same_mount(ctx: &str, name: &str) -> io::Result<bool> {
    let v = volume_info(ctx, name)?;
    match v["Driver"].as_str() {
        Some("local" | "") | None => {}
        Some(d) => return Err(io::Error::other(format!("{name} is of the volume plugin {d}, and Piri has only local volumes"))),
    }
    let Some(options) = mount_options(&v) else { return Ok(false) };
    if has(crate::flavor::CONTEXT.get(), "volume", name) {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("Piri already has a volume {name}, and it is left as it is")));
    }
    create_volume(name, options, &v["Labels"])?;
    Ok(true)
}

/// An ordinary volume, made in Piri before its files arrive, so it keeps its
/// labels: Compose knows its volumes by them.
pub fn keep_labels(ctx: &str, name: &str) -> io::Result<()> {
    if anonymous(name) || has(crate::flavor::CONTEXT.get(), "volume", name) {
        return Ok(());
    }
    let labels = volume_info(ctx, name)?["Labels"].clone();
    if labels.as_object().is_some_and(|l| !l.is_empty()) { create_volume(name, Value::Null, &labels) } else { Ok(()) }
}

fn volume_info(ctx: &str, name: &str) -> io::Result<Value> {
    json_lines(ctx, &["volume", "inspect", "--format", "{{json .}}", name])?.into_iter().next().ok_or_else(|| io::Error::other(format!("{ctx}: no such volume: {name}")))
}

fn mount_options(volume: &Value) -> Option<Value> {
    let o = volume["Options"].as_object()?;
    let kept: serde_json::Map<String, Value> = o.iter().filter(|(k, _)| ["type", "device", "o"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    kept.contains_key("device").then_some(Value::Object(kept))
}

fn create_volume(name: &str, options: Value, labels: &Value) -> io::Result<()> {
    let r = client::request("POST", "/volumes/create", Some(&json!({"Name": name, "Driver": "local", "DriverOpts": options, "Labels": labels})))?;
    if r.ok() { Ok(()) } else { Err(io::Error::other(format!("Piri: {}", r.error()))) }
}

// ---- --move

const MOVE_USAGE: &str = "usage: piri import [default|rootless|desktop-linux] --move [-y|--yes] [CONTAINER...]";

/// Where the move of one container is, for who watches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Image,
    Stopping,
    Copying,
    Starting,
    /// Waiting to see that it goes on running.
    Settling,
    /// Going back to Docker.
    Back,
}

impl Step {
    fn word(self) -> &'static str {
        match self {
            Step::Image => "bringing its image",
            Step::Stopping => "stopping it in Docker",
            Step::Copying => "copying it and its volumes",
            Step::Starting => "starting it in Piri",
            Step::Settling => "watching that it stays up",
            Step::Back => "putting it back in Docker",
        }
    }
}

/// Says how the move goes: lines for a person, or the window's events.
/// Nobody may be left to read them (an SSH session that dropped), and the
/// move goes on all the same.
struct Say {
    events: bool,
}

impl Say {
    fn line(&self, text: &str) {
        let _ = writeln!(io::stdout(), "{text}").and_then(|()| io::stdout().flush());
    }

    fn event(&self, name: &str, state: &str, more: Value) {
        let mut e = json!({"type": "importstep", "kind": "containers", "name": name, "state": state});
        if let (Some(e), Some(more)) = (e.as_object_mut(), more.as_object()) {
            e.extend(more.clone());
        }
        self.line(&e.to_string());
    }

    fn step(&self, name: &str, step: Step) {
        if self.events { self.event(name, "running", json!({"step": step.word()})) } else { self.line(&format!("{name}: {}", step.word())) }
    }

    fn done(&self, name: &str, note: Option<&str>) {
        if self.events {
            self.event(name, "done", json!({"note": note}));
        } else {
            self.line(&format!("{name}: moved{}", note.map(|n| format!(" ({n})")).unwrap_or_default()));
        }
    }

    fn failed(&self, name: &str, why: &str) {
        if self.events { self.event(name, "error", json!({"error": why})) } else { self.line(&format!("{name}: not moved: {why}")) }
    }
}

/// A container of the source, to be moved.
#[derive(Debug, Clone)]
struct Job {
    name: String,
    info: Value,
    running: bool,
    /// The volumes it has there.
    volumes: Vec<String>,
    joins: Option<String>,
    project: String,
}

fn job(info: &Value, all: &[Value]) -> Job {
    Job {
        name: name_of(info),
        running: running(info),
        volumes: volumes_of(info),
        joins: joins(info, all),
        project: info["Config"]["Labels"]["com.docker.compose.project"].as_str().unwrap_or("").to_owned(),
        info: info.clone(),
    }
}

/// The jobs that go together, all or none: one Compose project, containers
/// that share a volume, and one that joins another's network. Each group, and
/// the groups, in the order their containers were made.
fn groups(jobs: Vec<Job>) -> Vec<Vec<Job>> {
    let tied = |a: &Job, b: &Job| {
        (!a.project.is_empty() && a.project == b.project) || a.volumes.iter().any(|v| b.volumes.contains(v)) || a.joins.as_ref() == Some(&b.name) || b.joins.as_ref() == Some(&a.name)
    };
    let mut out: Vec<Vec<(usize, Job)>> = Vec::new();
    for (i, job) in jobs.into_iter().enumerate() {
        let (with, mut apart): (Vec<_>, Vec<_>) = out.into_iter().partition(|g| g.iter().any(|(_, j)| tied(j, &job)));
        let mut group: Vec<(usize, Job)> = with.into_iter().flatten().collect();
        group.push((i, job));
        group.sort_by_key(|(i, _)| *i);
        apart.push(group);
        apart.sort_by_key(|g| g[0].0);
        out = apart;
    }
    out.into_iter().map(|g| g.into_iter().map(|(_, j)| j).collect()).collect()
}

/// Set by Ctrl-C and `kill`: the group at hand is finished or put back, and
/// no other is begun.
static STOP: AtomicBool = AtomicBool::new(false);

/// The move holds its signals: see [`hold_signals`].
static HELD: AtomicBool = AtomicBool::new(false);

extern "C" fn stop_soon(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
    let text = b"\nStopping after this step. What was stopped in Docker is started there again.\n";
    // SAFETY: write is async-signal-safe, and the buffer is static.
    unsafe { libc::write(2, text.as_ptr().cast(), text.len()) };
}

/// From here a dropped SSH session or an impatient Ctrl-C does not end the
/// move half-way, with a container stopped in Docker and not yet in Piri.
fn hold_signals() {
    let handler: extern "C" fn(libc::c_int) = stop_soon;
    // SAFETY: the handler only stores to an atomic and writes a static text.
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGINT, handler as libc::sighandler_t);
        libc::signal(libc::SIGTERM, handler as libc::sighandler_t);
    }
    HELD.store(true, Ordering::SeqCst);
}

/// One move at a time for this account: two would stop and start the same
/// containers. Held until the file is dropped.
fn lock() -> io::Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(config()?.join("move.lock"))?;
    // SAFETY: flock on a descriptor this function owns.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::other("another move is under way: let it finish first"));
    }
    Ok(file)
}

#[derive(Debug, Default, PartialEq)]
struct MoveArgs<'a> {
    source: Option<&'a str>,
    names: Vec<&'a str>,
    yes: bool,
    events: bool,
}

fn parse_move<'a>(args: &[&'a str]) -> io::Result<MoveArgs<'a>> {
    let mut out = MoveArgs::default();
    for (i, a) in args.iter().enumerate() {
        match *a {
            "--move" => {}
            "-y" | "--yes" => out.yes = true,
            "--events" => out.events = true,
            f if f.starts_with('-') => return Err(io::Error::other(MOVE_USAGE)),
            s if i == 0 && known(s).is_ok() => out.source = Some(s),
            n => out.names.push(n),
        }
    }
    Ok(out)
}

/// `piri import [SOURCE] --move [CONTAINER...]`: those named, or every one
/// Piri does not have.
pub fn run_move(args: &[&str]) -> io::Result<()> {
    let args = parse_move(args)?;
    let say = Say { events: args.events };
    let result = start_move(&args, &say);
    if !args.events {
        return match result? {
            (_, 0) => Ok(()),
            (_, failed) => Err(io::Error::other(format!("{failed} not moved: {} in Docker as before", if failed == 1 { "it is" } else { "they are" }))),
        };
    }
    let (done, failed, error) = match result {
        Ok((done, failed)) => (done, failed, None),
        Err(e) => (0, 0, Some(e.to_string())),
    };
    say.line(&done_event(done, failed, error.as_deref()));
    Ok(())
}

fn done_event(done: usize, failed: usize, error: Option<&str>) -> String {
    json!({"type": "importdone", "moved": true, "done": done, "failed": failed, "error": error}).to_string()
}

fn start_move(args: &MoveArgs, say: &Say) -> io::Result<(usize, usize)> {
    client::check_alive()?;
    let source = match args.source {
        Some(s) => usable(s)?,
        None => super::choose(None)?,
    };
    let _lock = lock()?;
    let kiri = crate::flavor::CONTEXT.get();
    let names: Vec<String> = if args.names.is_empty() {
        json_lines(source, &["ps", "-a", "--format", "{{json .Names}}"])?
            .iter()
            .filter_map(Value::as_str)
            .filter(|n| !n.starts_with("kiri-import-") && !has(kiri, "container", n))
            .map(str::to_owned)
            .collect()
    } else {
        args.names.iter().map(|n| (*n).to_owned()).collect()
    };
    if names.is_empty() {
        if !say.events {
            say.line("Nothing to move: Piri has every container already.");
        }
        return Ok((0, 0));
    }
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut infos = json_lines_found(source, &[&["container", "inspect", "--format", "{{json .}}"][..], &refs].concat())?;
    infos.sort_by(|a, b| a["Created"].as_str().cmp(&b["Created"].as_str()));
    infos.dedup_by(|a, b| a["Id"] == b["Id"]);
    let missing: Vec<&String> = names.iter().filter(|n| !infos.iter().any(|i| name_of(i) == **n || i["Id"].as_str().is_some_and(|id| id.starts_with(n.as_str())))).collect();
    for name in &missing {
        say.failed(name, &format!("{} has no such container", label(source)));
    }
    let all = every(source)?;
    let groups = groups(infos.iter().map(|i| job(i, &all)).collect());
    if groups.is_empty() {
        return Ok((0, missing.len()));
    }
    if !args.yes && !agreed(source, &groups)? {
        say.line("Nothing was changed.");
        return Ok((0, 0));
    }
    hold_signals();
    let (mut done, mut failed) = (0, missing.len());
    for group in &groups {
        if STOP.load(Ordering::SeqCst) {
            for j in group {
                say.failed(&j.name, "stopped before its turn");
            }
            failed += group.len();
        } else if move_group(source, group, say) {
            done += group.len();
        } else {
            failed += group.len();
        }
    }
    Ok((done, failed))
}

/// Every container of the source, for the names behind ids.
fn every(source: &str) -> io::Result<Vec<Value>> {
    let ids = json_lines(source, &["ps", "-a", "--no-trunc", "--format", "{{json .ID}}"])?;
    let ids: Vec<&str> = ids.iter().filter_map(Value::as_str).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    json_lines_found(source, &[&["container", "inspect", "--format", r#"{"Id":{{json .Id}},"Name":{{json .Name}}}"#][..], &ids].concat())
}

fn agreed(source: &str, groups: &[Vec<Job>]) -> io::Result<bool> {
    if !io::stdin().is_terminal() {
        return Err(io::Error::other("--move stops containers in Docker and asks first: answer in a terminal, or add --yes"));
    }
    println!("From {} to Piri, each line at once:", label(source));
    for g in groups {
        println!("  {}", g.iter().map(|j| format!("{}{}", j.name, if j.running { "" } else { " (stopped)" })).collect::<Vec<_>>().join(", "));
    }
    println!("Each is stopped in Docker, copied with its image and volumes, and started in Piri. It is down meanwhile.");
    println!("Nothing is deleted in Docker: it stays there, stopped. What does not start in Piri is started in Docker again.");
    print!("Go on? [y/N] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

/// Moves one group: all of it, or none. True when it is in Piri.
fn move_group(source: &str, group: &[Job], say: &Say) -> bool {
    let tell = |bad: &str, why: &str, others: &str| {
        for j in group {
            if j.name == bad { say.failed(&j.name, why) } else { say.failed(&j.name, &format!("{others}, with {bad}, which could not be moved")) }
        }
        false
    };
    // Nothing is stopped before all that can be known is.
    let mut made: Vec<String> = Vec::new();
    for j in group {
        match ready(source, j, group, say) {
            Ok(volumes) => made.extend(volumes),
            Err(e) => return tell(&j.name, &e.to_string(), "left in Docker"),
        }
    }
    made.sort();
    made.dedup();
    let Err((bad, mut why)) = carry(source, group, say) else {
        for j in group {
            // Else Docker starts it again at boot, beside Piri's, on the same ports.
            let on = quiet_in_docker(source, j).err().map(|e| format!("its restart policy is still on in Docker: {e}"));
            let notes: Vec<String> = on.into_iter().chain(lost(&j.info)).collect();
            say.done(&j.name, (!notes.is_empty()).then(|| notes.join("; ")).as_deref());
        }
        return true;
    };
    // Back as it was: what was made in Piri goes, and the volumes copied for
    // it, or the next try would take those old files for its own.
    for j in group {
        say.step(&j.name, Step::Back);
        let _ = client::request("DELETE", &format!("/containers/{}?force=1", j.name), None);
    }
    for v in made {
        let _ = client::request("DELETE", &format!("/volumes/{v}"), None);
    }
    for j in group.iter().filter(|j| j.running) {
        if let Err(e) = docker(source, &["start", &j.name]) {
            why.push_str(&format!(". And {} did not start {} again ({e}): start it by hand", label(source), j.name));
        }
    }
    tell(&bad, &why, "back in Docker")
}

/// Whether `j` can be moved, and brings what can be brought while it runs.
/// The volumes the move makes in Piri, or fills there, for the way back.
fn ready(source: &str, j: &Job, group: &[Job], say: &Say) -> io::Result<Vec<String>> {
    let kiri = crate::flavor::CONTEXT.get();
    if let Some(why) = stays(&j.info) {
        return Err(io::Error::other(why));
    }
    if has(kiri, "container", &j.name) {
        return Err(io::Error::other("Piri already has a container of this name"));
    }
    let with = |name: &String| group.iter().any(|g| g.name == *name);
    if let Some(target) = &j.joins
        && !with(target)
        && !client::get(&format!("/containers/{target}/json")).is_ok_and(|c| running(&c))
    {
        return Err(io::Error::other(format!("it uses the network of {target}, which does not run in Piri: move both together")));
    }
    say.step(&j.name, Step::Image);
    let (mut made, mut copied, mut there) = (Vec::new(), false, Vec::new());
    for v in &j.volumes {
        let in_piri = has(kiri, "volume", v);
        if mount_options(&volume_info(source, v)?).is_some() {
            if !in_piri {
                made.push(v.clone());
            }
            continue;
        }
        if let Some(other) = users(source, v)?.iter().find(|u| !with(u)) {
            return Err(io::Error::other(format!("{other} runs in {} on the same volume {v}: move both together", label(source))));
        }
        copied = true;
        made.push(v.clone());
        if in_piri {
            there.push(v.clone());
        }
    }
    if copied {
        let img = helper()?;
        let states = if there.is_empty() { Vec::new() } else { kiri_states(&there, &img)? };
        if let Some((v, _)) = states.iter().find(|(_, s)| *s == Filled::Yes) {
            return Err(io::Error::other(format!("Piri already has files in a volume {v}, from before, and it would start on those and not on Docker's: remove that volume in Piri and move it again")));
        }
        if gnu_tar(&img) {
            source_gnu_helper(source)?;
        }
    }
    let wanted = j.info["Config"]["Image"].as_str().unwrap_or("");
    if !has(kiri, "image", wanted) {
        image(source, wanted).map_err(|e| io::Error::other(format!("image {wanted}: {e}")))?;
    }
    Ok(made)
}

/// Stops the group in Docker and starts it in Piri; which container failed,
/// and why.
fn carry(source: &str, group: &[Job], say: &Say) -> Result<(), (String, String)> {
    let kiri = crate::flavor::CONTEXT.get();
    let fail = |j: &Job, e: io::Error| (j.name.clone(), e.to_string());
    let go_on = |j: &Job| if STOP.load(Ordering::SeqCst) { Err((j.name.clone(), "interrupted".to_owned())) } else { Ok(()) };
    for j in group.iter().rev().filter(|j| j.running) {
        go_on(j)?;
        say.step(&j.name, Step::Stopping);
        docker(source, &["stop", &j.name]).map_err(|e| fail(j, e))?;
    }
    for j in group {
        go_on(j)?;
        say.step(&j.name, Step::Copying);
        // One that joins another's network may have brought it already.
        if !has(kiri, "container", &j.name) {
            container_with(source, &j.name, false, &[]).map_err(|e| fail(j, e))?;
        }
    }
    for j in started_in_order(group) {
        go_on(j)?;
        say.step(&j.name, Step::Starting);
        let r = client::request("POST", &format!("/containers/{}/start", j.name), None).map_err(|e| fail(j, e))?;
        if !r.ok() && r.status != 304 {
            return Err((j.name.clone(), format!("Piri could not start it: {}", r.error())));
        }
    }
    for j in group.iter().filter(|j| j.running) {
        say.step(&j.name, Step::Settling);
    }
    let began = Instant::now();
    // Since when each runs without a break.
    let mut up: Vec<(&Job, String, Instant)> = group.iter().filter(|j| j.running).map(|j| (j, String::new(), began)).collect();
    loop {
        let mut steady = true;
        for (j, started, since) in &mut up {
            go_on(j)?;
            let now = client::get(&format!("/containers/{}/json", j.name)).map_err(|e| fail(j, e))?;
            let state = &now["State"];
            let fallen = fell(state);
            if fallen.is_none() && state["StartedAt"] == started.as_str() && since.elapsed() >= SETTLE {
                continue;
            }
            steady = false;
            if began.elapsed() > SETTLE_RESTARTS || (fallen.is_some() && !starts_again(&j.info)) {
                let why = fallen.unwrap_or_else(|| "it starts over and over in Piri".to_owned());
                let last = last_words(kiri, &j.name);
                return Err((j.name.clone(), if last.is_empty() { why } else { format!("{why}. Its last words: {last}") }));
            }
            let start = state["StartedAt"].as_str().unwrap_or("");
            if fallen.is_some() || start != started.as_str() {
                (*started, *since) = (start.to_owned(), Instant::now());
            }
        }
        if steady {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Its restart policy brings a container back when it falls over.
fn starts_again(info: &Value) -> bool {
    matches!(info["HostConfig"]["RestartPolicy"]["Name"].as_str(), Some("always" | "unless-stopped" | "on-failure"))
}

/// Those that ran, one whose network another joins before the other.
fn started_in_order(group: &[Job]) -> Vec<&Job> {
    let (joining, mut first): (Vec<&Job>, Vec<&Job>) = group.iter().filter(|j| j.running).partition(|j| j.joins.is_some());
    first.extend(joining);
    first
}

fn last_words(ctx: &str, name: &str) -> String {
    let Ok(out) = cli().and_then(|mut c| c.args(["--context", ctx, "logs", "--tail", "3", name]).stdin(Stdio::null()).output()) else { return String::new() };
    String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" / ")
}

/// Why a container started a moment ago does not count as running.
fn fell(state: &Value) -> Option<String> {
    let up = state["Running"] == true && state["Restarting"] != true;
    (!up).then(|| format!("it did not stay up in Piri (exit code {})", state["ExitCode"].as_i64().unwrap_or(-1)))
}

fn quiet_in_docker(source: &str, j: &Job) -> io::Result<()> {
    match j.info["HostConfig"]["RestartPolicy"]["Name"].as_str() {
        None | Some("" | "no") => Ok(()),
        Some(_) => docker(source, &["update", "--restart", "no", &j.name]),
    }
}

fn docker(ctx: &str, args: &[&str]) -> io::Result<()> {
    let out = cli()?.arg("--context").arg(ctx).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output()?;
    if out.status.success() { Ok(()) } else { Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_owned())) }
}

/// The move a front end asked for, as a program of its own that outlives it:
/// closing the terminal half-way must not leave a container down. What it
/// says comes to `emit`, line by line.
pub fn move_detached(source: &str, names: &[String], mut emit: impl FnMut(String)) {
    use std::io::BufRead;
    use std::os::unix::process::CommandExt;
    let mut ended = false;
    let run = (|| -> io::Result<()> {
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.args(["import", source, "--move", "--yes", "--events"]).args(names).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        // SAFETY: setsid is async-signal-safe and touches no memory.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;
        let out = child.stdout.take().ok_or_else(|| io::Error::other("no output"))?;
        for line in io::BufReader::new(out).lines() {
            let line = line?;
            let kind = serde_json::from_str::<Value>(&line).ok().and_then(|v| v["type"].as_str().map(str::to_owned));
            if let Some(kind) = kind {
                ended |= kind == "importdone";
                emit(line);
            }
        }
        child.wait()?;
        Ok(())
    })();
    if !ended {
        let why = run.err().map_or_else(|| "the move ended without a word: look at the containers in Docker".to_owned(), |e| e.to_string());
        emit(done_event(0, 0, Some(&why)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, project: &str, volumes: &[&str], mode: &str) -> Value {
        let mounts: Vec<Value> = volumes.iter().map(|v| json!({"Type": "volume", "Name": v, "Destination": "/d"})).collect();
        let labels = if project.is_empty() { json!({}) } else { json!({"com.docker.compose.project": project}) };
        json!({"Id": format!("id-{name}"), "Name": format!("/{name}"), "State": {"Running": true}, "Config": {"Image": "i", "Labels": labels}, "Mounts": mounts, "HostConfig": {"NetworkMode": mode}})
    }

    fn jobs(infos: &[Value]) -> Vec<Job> {
        infos.iter().map(|i| job(i, infos)).collect()
    }

    fn grouped(infos: &[Value]) -> Vec<Vec<String>> {
        groups(jobs(infos)).into_iter().map(|g| g.into_iter().map(|j| j.name).collect()).collect()
    }

    #[test]
    fn what_belongs_together_moves_together() {
        let all = [
            info("db", "shop", &["pg"], "shop_default"),
            info("lone", "", &["x"], "bridge"),
            info("web", "shop", &[], "shop_default"),
            info("backup", "", &["pg"], "bridge"),
            info("sidecar", "", &[], "container:id-lone"),
            info("other", "blog", &["blog"], "blog_default"),
        ];
        assert_eq!(grouped(&all), [vec!["db", "web", "backup"], vec!["lone", "sidecar"], vec!["other"]]);
        // One that ties two groups makes them one, still in the order made.
        let all = [info("a", "", &["1"], ""), info("b", "", &["2"], ""), info("c", "", &["2", "1"], "")];
        assert_eq!(grouped(&all), [vec!["a", "b", "c"]]);
    }

    #[test]
    fn a_network_is_up_before_who_joins_it() {
        let all = [info("sidecar", "", &[], "container:id-vpn"), info("vpn", "", &[], "bridge")];
        assert_eq!(started_in_order(&jobs(&all)).iter().map(|j| j.name.as_str()).collect::<Vec<_>>(), ["vpn", "sidecar"]);
    }

    #[test]
    fn what_cannot_come_back_is_not_moved() {
        let with = |path: &[&str], v: Value| {
            let mut i = info("x", "", &[], "bridge");
            let at = path.iter().fold(&mut i, |at, k| &mut at[*k]);
            *at = v;
            stays(&i).unwrap_or_default()
        };
        assert_eq!(stays(&info("x", "shop", &["v"], "bridge")), None);
        assert!(with(&["HostConfig", "AutoRemove"], json!(true)).contains("--rm"));
        assert!(with(&["HostConfig", "VolumesFrom"], json!(["y"])).contains("--volumes-from"));
        assert!(with(&["State", "Paused"], json!(true)).contains("paused"));
        assert!(with(&["Config", "Labels", "com.docker.swarm.service.id"], json!("s")).contains("Swarm"));
        // A stopped --rm container was only created: nothing to lose.
        let mut i = info("x", "", &[], "bridge");
        i["HostConfig"]["AutoRemove"] = json!(true);
        i["State"]["Running"] = json!(false);
        assert_eq!(stays(&i), None);
    }

    #[test]
    fn a_volume_that_mounts_something_else_is_not_copied() {
        assert_eq!(mount_options(&json!({"Options": null})), None);
        assert_eq!(mount_options(&json!({"Options": {}})), None);
        // A quota is Docker's own: the files are copied.
        assert_eq!(mount_options(&json!({"Options": {"size": "1g"}})), None);
        let bind = json!({"type": "none", "o": "bind", "device": "/srv/data"});
        assert_eq!(mount_options(&json!({"Options": bind})), Some(bind));
    }

    #[test]
    fn a_container_that_falls_over_did_not_move() {
        assert_eq!(fell(&json!({"Running": true, "Restarting": false, "ExitCode": 0})), None);
        assert!(fell(&json!({"Running": false, "ExitCode": 1})).unwrap().contains("exit code 1"));
        // A restart policy that starts it over and over looks like running.
        assert!(fell(&json!({"Running": true, "Restarting": true, "ExitCode": 137})).is_some());
    }

    #[test]
    fn reads_what_to_move() {
        let a = parse_move(&["default", "--move", "--yes", "web", "db"]).unwrap();
        assert_eq!(a, MoveArgs { source: Some("default"), names: vec!["web", "db"], yes: true, events: false });
        assert_eq!(parse_move(&["--move"]).unwrap(), MoveArgs::default());
        assert!(parse_move(&["--move", "--force"]).unwrap_err().to_string().starts_with("usage:"));
        // Only the first word is a source: a container may be called "default".
        assert_eq!(parse_move(&["--move", "default"]).unwrap().names, ["default"]);
    }

    #[test]
    fn says_what_a_move_has_to_know() {
        let mut web = info("web", "shop", &["v"], "shop_default");
        web["NetworkSettings"] = json!({"Networks": {"shop_default": {"IPAMConfig": {"IPv4Address": "172.20.0.5"}}, "bridge": {}}});
        web["HostConfig"]["PortBindings"] = json!({"80/tcp": [{"HostIp": "", "HostPort": "8080"}, {"HostIp": "::", "HostPort": "8080"}]});
        let f = facts(&web, std::slice::from_ref(&web));
        assert_eq!((&f["running"], &f["project"], &f["networks"], &f["ports"], &f["volumes"]), (&json!(true), &json!("shop"), &json!(["shop_default"]), &json!(["8080"]), &json!(["v"])));
        assert!(f["note"].as_str().unwrap().contains("172.20.0.5"), "{f}");
        web["HostConfig"]["CpusetCpus"] = json!("0-1");
        assert!(lost(&web).unwrap().ends_with("it was pinned to the CPUs 0-1; in Piri it is not"));
        assert_eq!(lost(&info("x", "", &[], "bridge")), None);
    }

    #[test]
    fn a_docker_that_is_only_a_waiting_socket_is_not_woken() {
        assert!(holds_only_the_socket("active\ninactive\n"));
        assert!(holds_only_the_socket("active\nfailed\n"));
        assert!(!holds_only_the_socket("active\nactive\n"));
        assert!(!holds_only_the_socket("inactive\ninactive\n"));
        assert!(!holds_only_the_socket("active\nactivating\n"));
        assert!(!holds_only_the_socket(""));
    }

    #[test]
    fn gpus_come_along() {
        let mut host = json!({"Memory": 0});
        keep_options(&mut host, &json!({"DeviceRequests": null}));
        assert_eq!(host, json!({"Memory": 0}));
        keep_options(&mut host, &json!({"DeviceRequests": [{"Driver": "nvidia", "Count": -1}]}));
        assert_eq!(host, json!({"Memory": 0, "DeviceRequests": [{"Driver": "nvidia", "Count": -1}]}));
    }
}
