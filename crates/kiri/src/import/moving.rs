//! `piri import --move`: containers of Docker are stopped there, copied with
//! their images and volumes, and started in Piri; when anything goes wrong
//! they are started in Docker again.
//!
//! What it holds to, whatever happens beside it:
//! - a container does not run in both engines: one that Docker started again
//!   is not started in Piri, and one that Piri still has is not started in
//!   Docker;
//! - what the move did not make in Piri is neither used nor deleted;
//! - where it stands is on disk before each step ([`Journal`]), so a power cut
//!   or a `kill -9` leaves something to put right, not to guess.

use std::collections::HashMap;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::os::unix::net::{SocketAddr, UnixListener};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::linux::{config, create_volume, joins, lost, mount_options, name_of, running, stays, usable, volume_info};
use super::{HELPER, anonymous, cli, drop_reader, gnu_tar, helper, image, image_as, json_lines, json_lines_found, known, label, make, source_gnu_helper, volume_with, volumes_of};
use crate::client;
use crate::daemon::time::rfc3339;

/// How long a container has to go on running in Piri to count as moved.
const SETTLE: Duration = Duration::from_secs(3);
/// As long as one that falls over and is started again by its restart policy
/// has to find its feet: it may only be waiting for a neighbour.
const SETTLE_RESTARTS: Duration = Duration::from_secs(20);
/// On the way back Piri may be restarting: how long it is waited for.
const PATIENCE: Duration = Duration::from_secs(60);

const USAGE: &str = "usage: piri import [default|rootless|desktop-linux] --move [-y|--yes] [CONTAINER...]
       piri import --recover";

/// Which container failed, and why.
type Fail = (String, String);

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

// ---- what goes together

/// A container of the source, to be moved.
#[derive(Debug, Clone)]
struct Job {
    name: String,
    id: String,
    /// As Docker had it before the move touched it.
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
        id: info["Id"].as_str().unwrap_or("").to_owned(),
        running: running(info),
        volumes: volumes_of(info),
        joins: joins(info, all),
        project: project_of(info).to_owned(),
        info: info.clone(),
    }
}

fn project_of(info: &Value) -> &str {
    info["Config"]["Labels"]["com.docker.compose.project"].as_str().unwrap_or("")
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

/// The group with a container whose network another joins before the other.
fn in_order(group: &[Job]) -> Vec<&Job> {
    let mut left: Vec<&Job> = group.iter().collect();
    let mut out = Vec::new();
    while !left.is_empty() {
        let next = left.iter().position(|j| j.joins.as_ref().is_none_or(|t| !left.iter().any(|o| o.name == *t))).unwrap_or(0);
        out.push(left.remove(next));
    }
    out
}

/// A container that runs in Docker, is not in the group, and cannot be left
/// behind without `j`: why. `copied`: the volumes whose files are copied.
fn left_behind(j: &Job, group: &[Job], all: &[Value], copied: &[String], who: &str) -> Option<String> {
    all.iter().filter(|o| running(o) && !is_helper(o) && !group.iter().any(|g| o["Id"] == g.id.as_str())).find_map(|o| {
        let name = name_of(o);
        if let Some(v) = volumes_of(o).iter().find(|v| copied.contains(v)) {
            return Some(format!("{name} runs in {who} on the same volume {v}: move both together"));
        }
        if joins(o, all).as_ref() == Some(&j.name) {
            return Some(format!("{name} runs in {who} on its network: move both together"));
        }
        (!j.project.is_empty() && project_of(o) == j.project).then(|| format!("{name} runs in {who} and is of the same Compose project, {}: move both together", j.project))
    })
}

// ---- where it stands, on disk

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    /// Nothing of it ran in Piri yet: it can all be undone.
    Copying,
    /// Piri's containers may have written since: they are not deleted unseen.
    Started,
    /// On the way back to Docker.
    Back,
}

/// A container as Docker had it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Was {
    name: String,
    id: String,
    running: bool,
    restart: Option<String>,
}

/// A container or a volume the move made in Piri.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Made {
    name: String,
    /// What tells it from another one of its name, made since: a container's
    /// id, or when the volume was created. None while it is being made; it is
    /// not deleted then, for nothing says whose it is.
    id: Option<String>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Journal {
    source: String,
    phase: Phase,
    /// When it was last written: what runs in Piri since then is in use.
    at: String,
    was: Vec<Was>,
    containers: Vec<Made>,
    volumes: Vec<Made>,
}

fn journal() -> io::Result<PathBuf> {
    Ok(config()?.join("move.json"))
}

impl Journal {
    fn begin(source: &str, group: &[Job]) -> Journal {
        let was = in_order(group).into_iter().map(|j| Was { name: j.name.clone(), id: j.id.clone(), running: j.running, restart: policy(&j.info) }).collect();
        Journal { source: source.to_owned(), phase: Phase::Copying, at: String::new(), was, containers: Vec::new(), volumes: Vec::new() }
    }

    fn read() -> io::Result<Option<Journal>> {
        let path = journal()?;
        match std::fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text).map(Some).map_err(|e| io::Error::other(format!("{}, which says where a move was cut off, cannot be read: {e}", path.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn save(&mut self) -> io::Result<()> {
        self.at = rfc3339(SystemTime::now());
        let path = journal()?;
        let new = path.with_extension("new");
        let mut file = std::fs::File::create(&new)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.sync_all()?;
        std::fs::rename(&new, &path)?;
        std::fs::File::open(path.parent().unwrap_or(&path))?.sync_all()
    }

    fn clear() {
        if let Ok(path) = journal() {
            let _ = std::fs::remove_file(path);
        }
    }

    fn names(&self) -> String {
        self.was.iter().map(|w| w.name.as_str()).collect::<Vec<_>>().join(", ")
    }
}

/// A container's restart policy as `docker update` takes it, if it has one.
fn policy(info: &Value) -> Option<String> {
    let p = &info["HostConfig"]["RestartPolicy"];
    match p["Name"].as_str() {
        None | Some("" | "no") => None,
        Some("on-failure") if p["MaximumRetryCount"].as_u64().unwrap_or(0) > 0 => Some(format!("on-failure:{}", p["MaximumRetryCount"])),
        Some(name) => Some(name.to_owned()),
    }
}

/// A name in the kernel, not a file: one for the machine, whichever account
/// moves, and gone with the process.
const LOCK: &str = "piri-import-move";

fn lock() -> io::Result<UnixListener> {
    use std::os::linux::net::SocketAddrExt;
    UnixListener::bind_addr(&SocketAddr::from_abstract_name(LOCK)?).map_err(|e| if e.kind() == io::ErrorKind::AddrInUse { io::Error::other("another move is under way: let it finish first") } else { e })
}

fn under_way() -> bool {
    std::fs::read_to_string("/proc/net/unix").is_ok_and(|t| t.lines().any(|l| l.ends_with(&format!("@{LOCK}"))))
}

/// What a move that was cut off left, for the inventory: what to say, and
/// whether `--recover` puts containers back in Docker.
pub fn unfinished() -> Value {
    match Journal::read() {
        Ok(Some(log)) if !under_way() => match log.phase {
            Phase::Started => json!({"text": format!("A move from Docker was cut off when {} had started in Piri.", log.names()), "back": false}),
            _ => json!({"text": format!("A move from Docker was cut off. Stopped there, and not in Piri: {}.", log.names()), "back": true}),
        },
        _ => Value::Null,
    }
}

// ---- signals

/// Set by Ctrl-C and `kill`: the group at hand is finished or put back, and
/// no other is begun.
static STOP: AtomicBool = AtomicBool::new(false);

/// The move holds its signals: see [`hold_signals`].
static HELD: AtomicBool = AtomicBool::new(false);

/// Ctrl-C is for the move to hear, not for the docker that puts a container
/// back.
pub fn signals_held() -> bool {
    HELD.load(Ordering::SeqCst)
}

extern "C" fn stop_soon(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
    let text = b"\nStopping after this step. What was stopped in Docker is started there again.\n";
    // SAFETY: write is async-signal-safe, and the buffer is static.
    unsafe { libc::write(2, text.as_ptr().cast(), text.len()) };
}

/// What is copied out of Docker: cut short by Ctrl-C, or a big image or
/// volume would be copied to its end for nothing.
pub struct Stoppable<'a>(pub &'a mut dyn Read);

impl Read for Stoppable<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if STOP.load(Ordering::SeqCst) { Err(io::Error::other("interrupted")) } else { self.0.read(buf) }
    }
}

/// From here a dropped SSH session or an impatient Ctrl-C does not end the
/// move half-way, with a container stopped in Docker and not yet in Piri.
fn hold_signals(hold: bool) {
    let handler: extern "C" fn(libc::c_int) = stop_soon;
    let (hang, stop) = if hold { (libc::SIG_IGN, handler as libc::sighandler_t) } else { (libc::SIG_DFL, libc::SIG_DFL) };
    // SAFETY: the handler only stores to an atomic and writes a static text.
    unsafe {
        libc::signal(libc::SIGHUP, hang);
        libc::signal(libc::SIGINT, stop);
        libc::signal(libc::SIGTERM, stop);
    }
    HELD.store(hold, Ordering::SeqCst);
}

// ---- the command

#[derive(Debug, Default, PartialEq)]
struct Args<'a> {
    source: Option<&'a str>,
    names: Vec<&'a str>,
    yes: bool,
    events: bool,
    recover: bool,
}

fn parse<'a>(args: &[&'a str]) -> io::Result<Args<'a>> {
    let mut out = Args::default();
    for (i, a) in args.iter().enumerate() {
        match *a {
            "--move" => {}
            "--recover" => out.recover = true,
            "-y" | "--yes" => out.yes = true,
            "--events" => out.events = true,
            f if f.starts_with('-') => return Err(io::Error::other(USAGE)),
            s if i == 0 && known(s).is_ok() => out.source = Some(s),
            n => out.names.push(n),
        }
    }
    if out.recover && !out.names.is_empty() { Err(io::Error::other(USAGE)) } else { Ok(out) }
}

#[derive(Debug, Default)]
struct Outcome {
    done: usize,
    failed: usize,
    /// What became of a move that was cut off earlier.
    note: Option<String>,
}

/// `piri import [SOURCE] --move [CONTAINER...]`: those named, or every one
/// Piri does not have. `piri import --recover`: only puts right what a move
/// that was cut off left.
pub fn run(args: &[&str]) -> io::Result<()> {
    let args = parse(args)?;
    let say = Say { events: args.events };
    let result = start(&args, &say);
    if args.events {
        say.line(&match result {
            Ok(o) => done_event(&o, None),
            Err(e) => done_event(&Outcome::default(), Some(&e.to_string())),
        });
        return Ok(());
    }
    match result? {
        Outcome { failed: 0, .. } => Ok(()),
        Outcome { failed, .. } => Err(io::Error::other(format!("{failed} not moved"))),
    }
}

fn done_event(o: &Outcome, error: Option<&str>) -> String {
    json!({"type": "importdone", "moved": true, "done": o.done, "failed": o.failed, "note": o.note, "error": error}).to_string()
}

fn start(args: &Args, say: &Say) -> io::Result<Outcome> {
    client::check_alive()?;
    let _lock = lock()?;
    hold_signals(true);
    let note = recover();
    hold_signals(false);
    let mut out = Outcome { note: note?, ..Outcome::default() };
    if STOP.load(Ordering::SeqCst) {
        return Err(io::Error::other("interrupted"));
    }
    if !say.events
        && let Some(note) = &out.note
    {
        say.line(note);
    }
    if args.recover {
        if out.note.is_none() && !say.events {
            say.line("No move was cut off.");
        }
        return Ok(out);
    }
    let source = match args.source {
        Some(s) => usable(s)?,
        None => super::choose(None)?,
    };
    let mut all = every(source)?;
    all.sort_by(|a, b| a["Created"].as_str().cmp(&b["Created"].as_str()));
    let mut chosen: Vec<Value> = Vec::new();
    if args.names.is_empty() {
        for i in &all {
            if !is_helper(i) && piri_container(&name_of(i))?.is_none() {
                chosen.push(i.clone());
            }
        }
        if chosen.is_empty() {
            if !say.events {
                say.line("Nothing to move: Piri has every container already.");
            }
            return Ok(out);
        }
    } else {
        for n in &args.names {
            if !all.iter().any(|i| is_called(i, n)) {
                say.failed(n, &format!("{} has no such container", label(source)));
                out.failed += 1;
            }
        }
        chosen.extend(all.iter().filter(|i| args.names.iter().any(|n| is_called(i, n))).cloned());
    }
    let groups = groups(chosen.iter().map(|i| job(i, &all)).collect());
    if groups.is_empty() {
        return Ok(out);
    }
    if !args.yes && !agreed(source, &groups)? {
        say.line("Nothing was changed.");
        return Ok(Outcome::default());
    }
    hold_signals(true);
    for group in &groups {
        if STOP.load(Ordering::SeqCst) {
            for j in group {
                say.failed(&j.name, "stopped before its turn");
            }
            out.failed += group.len();
        } else if move_group(source, group, say) {
            out.done += group.len();
        } else {
            out.failed += group.len();
        }
    }
    Ok(out)
}

/// By its name, or an id as docker shortens it.
fn is_called(info: &Value, name: &str) -> bool {
    name_of(info) == name || (name.len() >= 12 && info["Id"].as_str().is_some_and(|id| id.starts_with(name)))
}

/// A reader of an import's own.
fn is_helper(info: &Value) -> bool {
    let (key, value) = HELPER.split_once('=').unwrap_or((HELPER, ""));
    info["Config"]["Labels"][key] == value
}

/// Every container of the source, in full.
fn every(source: &str) -> io::Result<Vec<Value>> {
    let ids = json_lines(source, &["ps", "-a", "--no-trunc", "--format", "{{json .ID}}"])?;
    let ids: Vec<&str> = ids.iter().filter_map(Value::as_str).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    json_lines_found(source, &[&["container", "inspect", "--format", "{{json .}}"][..], &ids].concat())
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

// ---- one group

/// Moves one group: all of it, or none. True when it is in Piri.
fn move_group(source: &str, group: &[Job], say: &Say) -> bool {
    // Nothing is stopped before all that can be known is, and the images may
    // have taken minutes: what was true before them is asked again.
    let ready = again(source, group).and_then(|group| {
        prepare(source, &group, say)?;
        again(source, &group)
    });
    let group = match ready {
        Ok(now) => now,
        Err((bad, why)) => {
            for j in group {
                if j.name == bad { say.failed(&j.name, &why) } else { say.failed(&j.name, &format!("left in Docker, with {bad}, which could not be moved")) }
            }
            return false;
        }
    };
    let mut log = Journal::begin(source, &group);
    let (bad, why) = match log.save().map_err(|e| (group[0].name.clone(), format!("where the move stands cannot be kept on disk: {e}"))).and_then(|()| carry(source, &group, &mut log, say)) {
        Ok(()) => {
            Journal::clear();
            for j in &group {
                say.done(&j.name, lost(&j.info).as_deref());
            }
            return true;
        }
        Err(fail) => fail,
    };
    for j in &group {
        say.step(&j.name, Step::Back);
    }
    let undone = undo(source, &mut log);
    for j in &group {
        let mut text = if j.name == bad { why.clone() } else { format!("back in Docker, with {bad}, which could not be moved") };
        if let Some((_, trouble)) = undone.stuck.iter().find(|(n, _)| *n == j.name) {
            text = if j.name == bad { format!("{why}. And {trouble}") } else { trouble.clone() };
        }
        if j.name == bad {
            undone.notes.iter().for_each(|n| text.push_str(&format!(". {n}")));
        }
        say.failed(&j.name, &text);
    }
    false
}

/// The group as Docker has it now, when it can be moved.
fn again(source: &str, group: &[Job]) -> Result<Vec<Job>, Fail> {
    let all = every(source).map_err(|e| (group[0].name.clone(), e.to_string()))?;
    let mut now = Vec::new();
    for j in group {
        let info = all.iter().find(|i| i["Id"] == j.id.as_str()).ok_or_else(|| (j.name.clone(), "it was removed or made again in Docker meanwhile".to_owned()))?;
        now.push(job(info, &all));
    }
    for j in &now {
        movable(source, j, &now, &all).map_err(|e| (j.name.clone(), e.to_string()))?;
    }
    Ok(now)
}

/// Whether `j` can be moved, by all that can be seen without changing
/// anything.
fn movable(source: &str, j: &Job, group: &[Job], all: &[Value]) -> io::Result<()> {
    let no = |why: String| Err(io::Error::other(why));
    if let Some(why) = stays(&j.info) {
        return no(why);
    }
    if piri_container(&j.name)?.is_some() {
        return no("Piri already has a container of this name".to_owned());
    }
    if let Some(target) = &j.joins
        && !group.iter().any(|g| g.name == *target)
        && !piri_container(target)?.is_some_and(|c| running(&c))
    {
        return no(format!("it uses the network of {target}, which does not run in Piri: move both together"));
    }
    let mut copied = Vec::new();
    for v in &j.volumes {
        let theirs = volume_info(source, v)?;
        if let Some(driver) = theirs["Driver"].as_str().filter(|d| !["", "local"].contains(d)) {
            return no(format!("its volume {v} is of the volume plugin {driver}, and Piri has only local volumes"));
        }
        let mount = mount_options(&theirs);
        if mount.is_none() {
            copied.push(v.clone());
        }
        // The same mount is the same files. Any other volume of this name is
        // someone's, and a move would have to choose between the two.
        if let Some(ours) = piri_volume(v)?
            && (mount.is_none() || mount_options(&ours) != mount)
        {
            return no(format!("Piri already has a volume {v} of its own, and it would run on that one. If nothing in it is needed: docker --context {} volume rm {v}", crate::flavor::CONTEXT.get()));
        }
    }
    left_behind(j, group, all, &copied, label(source)).map_or(Ok(()), no)
}

/// Brings what can be brought while the group runs.
fn prepare(source: &str, group: &[Job], say: &Say) -> Result<(), Fail> {
    for j in group {
        go_on(j)?;
        say.step(&j.name, Step::Image);
        bring_image(source, j).map_err(|e| (j.name.clone(), e.to_string()))?;
    }
    // What reads and writes the volumes, before anything waits for it.
    if let Some(j) = group.iter().find(|j| !j.volumes.is_empty()) {
        helper().and_then(|img| if gnu_tar(&img) { source_gnu_helper(source).map(|_| ()) } else { Ok(()) }).map_err(|e| (j.name.clone(), e.to_string()))?;
    }
    Ok(())
}

/// The layers of an image, which are the same in every store, as its id is
/// not.
fn layers(ctx: &str, image: &str) -> Option<Value> {
    let out = cli().ok()?.args(["--context", ctx, "image", "inspect", "--format", "{{json .RootFS.Layers}}", image]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    serde_json::from_slice::<Value>(&out.stdout).ok().filter(|l| out.status.success() && l.as_array().is_some_and(|l| !l.is_empty()))
}

/// Piri gets the image `j` runs on, under the name it has for it: a tag that
/// was pulled again since it was made names another one in Docker by now.
fn bring_image(source: &str, j: &Job) -> io::Result<()> {
    let kiri = crate::flavor::CONTEXT.get();
    let (wanted, id) = (j.info["Config"]["Image"].as_str().unwrap_or(""), j.info["Image"].as_str().unwrap_or(""));
    let about = |e: io::Error| io::Error::other(format!("image {wanted}: {e}"));
    let Some(ran) = layers(source, id) else {
        return Err(io::Error::other(format!("Docker no longer has the image it was made from ({wanted})")));
    };
    match layers(kiri, wanted) {
        Some(ours) if ours == ran => return Ok(()),
        Some(_) => {
            return Err(io::Error::other(format!("Piri has another image by the name {wanted}, and it would run on that one. Give it another name there, or remove it: docker --context {kiri} image rm {wanted}")));
        }
        None if layers(source, wanted).as_ref() == Some(&ran) => image(source, wanted).map_err(about)?,
        None => image_as(source, id, &tagged(wanted)).map_err(about)?,
    }
    if layers(kiri, wanted).as_ref() == Some(&ran) { Ok(()) } else { Err(about(io::Error::other("Piri does not know it by that name after the copy"))) }
}

/// `nginx` is `nginx:latest`.
fn tagged(name: &str) -> String {
    let last = name.rsplit('/').next().unwrap_or(name);
    if last.contains(':') || name.contains('@') { name.to_owned() } else { format!("{name}:latest") }
}

fn go_on(j: &Job) -> Result<(), Fail> {
    if STOP.load(Ordering::SeqCst) { Err((j.name.clone(), "interrupted".to_owned())) } else { Ok(()) }
}

/// Stops the group in Docker and starts it in Piri.
fn carry(source: &str, group: &[Job], log: &mut Journal, say: &Say) -> Result<(), Fail> {
    let fail = |j: &Job, e: io::Error| (j.name.clone(), if STOP.load(Ordering::SeqCst) { "interrupted".to_owned() } else { e.to_string() });
    let order = in_order(group);
    for j in order.iter().rev() {
        go_on(j)?;
        if j.running {
            say.step(&j.name, Step::Stopping);
            docker(source, &["stop", &j.id]).map_err(|e| fail(j, e))?;
        }
        // Else Docker starts it again when it or the machine restarts.
        if policy(&j.info).is_some() {
            docker(source, &["update", "--restart", "no", &j.id]).map_err(|e| fail(j, e))?;
        }
    }
    let rest = at_rest(source, group)?;
    for j in &order {
        go_on(j)?;
        say.step(&j.name, Step::Copying);
        for v in &j.volumes {
            bring_volume(source, v, log).map_err(|e| {
                // It is deleted again, and not left unfinished for a next import.
                let why = e.to_string();
                let why = why.split(&format!("; {v} is unfinished in Piri")).next().unwrap_or_default();
                fail(j, io::Error::other(format!("volume {v}: {why}")))
            })?;
        }
        log.containers.push(Made { name: j.name.clone(), id: None });
        log.save().map_err(|e| fail(j, e))?;
        let made = make(source, &j.name, false, &[], &j.info, &mut |id| {
            log.containers.iter_mut().filter(|m| m.name == j.name).for_each(|m| m.id = Some(id.to_owned()));
            log.save()
        });
        made.map_err(|e| fail(j, e))?;
    }
    still_at_rest(source, group, &rest)?;
    log.phase = Phase::Started;
    log.save().map_err(|e| fail(order[0], e))?;
    for (j, made) in order.iter().zip(&log.containers).filter(|(j, _)| j.running) {
        go_on(j)?;
        say.step(&j.name, Step::Starting);
        let r = client::request("POST", &format!("/containers/{}/start", made.id.as_deref().unwrap_or(&j.name)), None).map_err(|e| fail(j, e))?;
        if !r.ok() && r.status != 304 {
            return Err((j.name.clone(), format!("Piri could not start it: {}", r.error())));
        }
    }
    settle(group, say)?;
    still_at_rest(source, group, &rest)
}

/// Copies a volume Piri does not have; one that is a mount is made with the
/// same options, once.
fn bring_volume(source: &str, v: &str, log: &mut Journal) -> io::Result<()> {
    if log.volumes.iter().any(|m| m.name == v) {
        return Ok(());
    }
    let theirs = volume_info(source, v)?;
    let mount = mount_options(&theirs);
    if let Some(ours) = piri_volume(v)? {
        return if mount.is_some() && mount_options(&ours) == mount { Ok(()) } else { Err(io::Error::other("Piri got one of this name meanwhile")) };
    }
    log.volumes.push(Made { name: v.to_owned(), id: None });
    log.save()?;
    // Compose knows its volumes by their labels.
    let labels = if anonymous(v) { Value::Null } else { theirs["Labels"].clone() };
    create_volume(v, mount.clone().unwrap_or_default(), &labels)?;
    let created = piri_volume(v)?.and_then(|o| o["CreatedAt"].as_str().map(str::to_owned));
    log.volumes.iter_mut().filter(|m| m.name == v).for_each(|m| m.id = created.clone());
    log.save()?;
    if mount.is_some() {
        return Ok(());
    }
    volume_with(source, v, false).inspect_err(|e| {
        // Someone put files into it: not ours to take away any more.
        if e.kind() == io::ErrorKind::AlreadyExists {
            log.volumes.retain(|m| m.name != v);
        }
    })
}

/// How Docker was when the whole group was stopped there.
struct Rest {
    /// The volumes whose files are copied: not those that are a mount.
    copied: Vec<String>,
    /// When each container of the group, and each on those volumes, was last
    /// started.
    started: HashMap<String, String>,
}

/// When `o` was last started, if it ever was.
fn started(o: &Value) -> Option<&str> {
    o["State"]["StartedAt"].as_str().filter(|t| !t.is_empty() && !t.starts_with("0001-"))
}

fn at_rest(source: &str, group: &[Job]) -> Result<Rest, Fail> {
    let first = |e: io::Error| (group[0].name.clone(), e.to_string());
    let all = every(source).map_err(first)?;
    let mut copied: Vec<String> = Vec::new();
    for v in group.iter().flat_map(|j| &j.volumes) {
        if !copied.contains(v) && mount_options(&volume_info(source, v).map_err(first)?).is_none() {
            copied.push(v.clone());
        }
    }
    if let Some(j) = group.iter().find(|j| all.iter().any(|i| i["Id"] == j.id.as_str() && running(i))) {
        return Err((j.name.clone(), "it does not stay stopped in Docker: something there starts it again".to_owned()));
    }
    let started = all.iter().filter_map(|i| Some((i["Id"].as_str()?.to_owned(), started(i)?.to_owned()))).collect();
    Ok(Rest { copied, started })
}

fn still_at_rest(source: &str, group: &[Job], rest: &Rest) -> Result<(), Fail> {
    let all = every(source).map_err(|e| (group[0].name.clone(), e.to_string()))?;
    disturbed(group, &all, rest, label(source)).map_or(Ok(()), Err)
}

/// Whether anything started the group in Docker since, or another container
/// on its volumes, be it for a moment: the copy may be torn, and both engines
/// would run it.
fn disturbed(group: &[Job], all: &[Value], rest: &Rest, who: &str) -> Option<Fail> {
    let since = |o: &Value| started(o).is_some_and(|t| o["Id"].as_str().and_then(|id| rest.started.get(id)).is_none_or(|before| before != t));
    for j in group {
        match all.iter().find(|i| i["Id"] == j.id.as_str()) {
            None => return Some((j.name.clone(), "it was removed in Docker while it was being moved".to_owned())),
            Some(i) if running(i) || since(i) => return Some((j.name.clone(), "it was started again in Docker while it was being moved".to_owned())),
            Some(_) => {}
        }
    }
    for o in all.iter().filter(|o| !is_helper(o) && !group.iter().any(|j| o["Id"] == j.id.as_str()) && since(o)) {
        for j in group {
            if let Some(v) = volumes_of(o).iter().find(|v| rest.copied.contains(v) && j.volumes.contains(v)) {
                return Some((j.name.clone(), format!("{} was started in {who} on the same volume {v} while it was copied", name_of(o))));
            }
        }
    }
    group.iter().find_map(|j| Some((j.name.clone(), format!("meanwhile {}", left_behind(j, group, all, &rest.copied, who)?))))
}

/// Waits until those that ran have each run in Piri for [`SETTLE`].
fn settle(group: &[Job], say: &Say) -> Result<(), Fail> {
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
            let now = client::get(&format!("/containers/{}/json", j.name)).map_err(|e| (j.name.clone(), e.to_string()))?;
            let state = &now["State"];
            let fallen = fell(state);
            if fallen.is_none() && state["StartedAt"] == started.as_str() && since.elapsed() >= SETTLE {
                continue;
            }
            steady = false;
            if began.elapsed() > SETTLE_RESTARTS || (fallen.is_some() && policy(&j.info).is_none()) {
                let why = fallen.unwrap_or_else(|| "it starts over and over in Piri".to_owned());
                let last = last_words(&j.name);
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

fn last_words(name: &str) -> String {
    let Ok(out) = cli().and_then(|mut c| c.args(["--context", crate::flavor::CONTEXT.get(), "logs", "--tail", "3", name]).stdin(Stdio::null()).output()) else { return String::new() };
    String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" / ")
}

/// Why a container started a moment ago does not count as running.
fn fell(state: &Value) -> Option<String> {
    let up = state["Running"] == true && state["Restarting"] != true;
    (!up).then(|| format!("it did not stay up in Piri (exit code {})", state["ExitCode"].as_i64().unwrap_or(-1)))
}

// ---- the way back

#[derive(Debug, Default)]
struct Undone {
    /// Containers that are not as they were in Docker, and what to do.
    stuck: Vec<(String, String)>,
    /// One of them is still in Piri; else it is Docker that did not start it.
    in_piri: bool,
    /// What else is worth saying.
    notes: Vec<String>,
}

/// Takes away what the move made in Piri, and then, only for a container
/// that Piri has no more, makes Docker's as it was. What is not done stays in
/// the journal.
fn undo(source: &str, log: &mut Journal) -> Undone {
    let kiri = crate::flavor::CONTEXT.get();
    let mut out = Undone::default();
    log.phase = Phase::Back;
    let _ = log.save();
    let mut left = Vec::new();
    for made in log.containers.iter().rev() {
        let gone = patient(PATIENCE, || match &made.id {
            Some(id) => deleted(&format!("/containers/{id}?force=1")).map(|()| false),
            None => match piri_container(&made.name)? {
                Some(c) if running(&c) => Err(io::Error::other("one of its name runs there")),
                there => Ok(there.is_some()),
            },
        });
        match gone {
            Ok(false) => {}
            Ok(true) => out.notes.push(format!("Piri has a container {0} that was being made when it stopped. If it is not yours: docker --context {kiri} rm {0}", made.name)),
            Err(e) => {
                out.stuck.push((made.name.clone(), format!("Piri still has it ({e}), so it was not started in Docker, or both would run. Once Piri answers again: piri import --recover")));
                left.push(made.name.clone());
            }
        }
    }
    out.in_piri = !left.is_empty();
    let mut kept = Vec::new();
    for made in &log.volumes {
        let v = &made.name;
        // A move that was killed leaves its reader, which may still run.
        let _ = drop_reader(source, v);
        let gone = patient(if left.is_empty() { Duration::from_secs(10) } else { Duration::ZERO }, || match (piri_volume(v)?, &made.id) {
            (Some(ours), Some(created)) if ours["CreatedAt"] == created.as_str() => deleted(&format!("/volumes/{v}")).map(|()| false),
            (Some(_), None) => Ok(true),
            _ => Ok(false),
        });
        match gone {
            Ok(false) => {}
            Ok(true) => out.notes.push(format!("Piri has a volume {v} that was being made when it stopped. If nothing in it is needed: docker --context {kiri} volume rm {v}")),
            Err(e) => {
                out.notes.push(format!("The copy of the volume {v} is still in Piri ({e})"));
                kept.push(made.clone());
            }
        }
    }
    let mut again = left.clone();
    for w in log.was.iter().filter(|w| !left.contains(&w.name)) {
        let mut ask = |args: &[&str]| match docker(source, &[args, &[w.id.as_str()]].concat()) {
            // Removed there since: nothing to put back.
            Err(e) if !e.to_string().to_lowercase().contains("no such container") => {
                again.push(w.name.clone());
                Some(e)
            }
            _ => None,
        };
        if let Some(p) = &w.restart
            && let Some(e) = ask(&["update", "--restart", p])
        {
            out.notes.push(format!("The restart policy of {} in Docker is now \"no\" and was {p} ({e})", w.name));
        }
        if w.running
            && let Some(e) = ask(&["start"])
        {
            out.stuck.push((w.name.clone(), format!("Docker did not start it again ({e}). Once that is solved: piri import --recover")));
        }
    }
    if again.is_empty() {
        Journal::clear();
    } else {
        log.was.retain(|w| again.contains(&w.name));
        log.containers.retain(|m| left.contains(&m.name));
        log.volumes = kept;
        let _ = log.save();
    }
    out
}

/// Puts right what a move that was cut off left: what it did, if there was
/// one. An error when it is not right yet; the journal stays then.
fn recover() -> io::Result<Option<String>> {
    let Some(mut log) = Journal::read()? else { return Ok(None) };
    let all = log.names();
    let yet = |why: String| io::Error::other(format!("a move of {all} was cut off, and cannot be put right yet: {why}"));
    let source = usable(&log.source).map_err(|e| yet(e.to_string()))?;
    let theirs = every(source).map_err(|e| yet(e.to_string()))?;
    let mut ours: HashMap<String, Value> = HashMap::new();
    for made in &log.containers {
        if let Some(c) = piri_container(&made.name).map_err(|e| yet(e.to_string()))?.filter(|c| made.id.as_deref().is_none_or(|id| c["Id"] == id)) {
            ours.insert(made.name.clone(), c);
        }
    }
    let mut said = Vec::new();
    if log.phase == Phase::Started {
        let (mut stay, mut down) = (Vec::new(), Vec::new());
        for w in log.was.iter().filter(|w| w.running) {
            let name = w.name.as_str();
            let in_docker = theirs.iter().any(|i| i["Id"] == w.id.as_str() && running(i));
            match ours.get(name) {
                Some(c) if in_docker && running(c) => said.push(format!("{name} runs in Docker and in Piri: stop one of them")),
                _ if in_docker => said.push(format!("{name} runs in Docker")),
                None => said.push(format!("{name} is not in Piri any more, and is stopped in Docker: docker start {name}")),
                Some(c) if c["State"]["Status"] != "created" => stay.push(name),
                Some(c) => match client::request("POST", &format!("/containers/{}/start", c["Id"].as_str().unwrap_or(name)), None) {
                    Ok(r) if r.ok() || r.status == 304 => stay.push(name),
                    Ok(r) => down.push(format!("{name} ({})", r.error())),
                    Err(e) => down.push(format!("{name} ({e})")),
                },
            }
        }
        if !down.is_empty() {
            return Err(yet(format!("Piri does not start {}. Start it there once that is solved, or in Docker, and then: piri import --recover", down.join(", "))));
        }
        if !stay.is_empty() {
            said.insert(0, format!("{} had started in Piri, and stays there with what was written since; in Docker it is stopped", stay.join(", ")));
        }
        Journal::clear();
    } else {
        // What ran in Piri since then may hold what is nowhere else.
        let kept: Vec<String> = log.was.iter().map(|w| w.name.clone()).filter(|n| ours.get(n).is_some_and(|c| in_use_since(c, &log.at))).collect();
        if !kept.is_empty() {
            let volumes: Vec<String> = kept.iter().filter_map(|n| ours.get(n)).flat_map(volumes_of).collect();
            let back: Vec<String> = log.was.iter().filter(|w| kept.contains(&w.name)).map(way_back).collect();
            log.containers.retain(|m| !kept.contains(&m.name));
            log.was.retain(|w| !kept.contains(&w.name));
            log.volumes.retain(|m| !volumes.contains(&m.name));
            said.push(format!("{} ran in Piri since, and stays there; in Docker it is stopped. To have it there again instead: {}", kept.join(", "), back.join("; ")));
        }
        let names: Vec<String> = log.was.iter().map(|w| w.name.clone()).collect();
        let undone = undo(source, &mut log);
        let back: Vec<&str> = names.iter().map(String::as_str).filter(|n| !undone.stuck.iter().any(|(s, _)| s == n)).collect();
        if let Some((name, why)) = undone.stuck.first() {
            // Docker answers and will not start it: no try of ours helps.
            if undone.in_piri || usable(source).is_err() {
                return Err(yet(format!("{name}: {why}")));
            }
            Journal::clear();
            said.extend(undone.stuck.iter().map(|(name, why)| format!("{name}: {why}").replace("piri import --recover", &format!("docker start {name}"))));
        }
        if !back.is_empty() {
            said.push(format!("in Docker again as before: {}", back.join(", ")));
        }
        said.extend(undone.notes);
    }
    Ok(Some(format!("An earlier move was cut off: {}.", said.join(". "))))
}

/// The commands that take a container from Piri back to Docker.
fn way_back(w: &Was) -> String {
    let policy = w.restart.as_ref().map(|p| format!("docker update --restart {p} {} && ", w.name)).unwrap_or_default();
    format!("docker --context {0} rm -f {1} && {policy}docker start {1}", crate::flavor::CONTEXT.get(), w.name)
}

/// A container of Piri's that runs, or was started after `at`.
fn in_use_since(c: &Value, at: &str) -> bool {
    running(c) || started(c).is_some_and(|t| t > at)
}

/// `ask` again until it works or the time is up.
fn patient<T>(time: Duration, mut ask: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let began = Instant::now();
    loop {
        match ask() {
            Err(_) if began.elapsed() < time => std::thread::sleep(Duration::from_secs(1)),
            r => return r,
        }
    }
}

/// Deletes it in Piri; one that is not there is as good as deleted.
fn deleted(path: &str) -> io::Result<()> {
    let r = client::request("DELETE", path, None)?;
    if r.ok() || r.status == 404 { Ok(()) } else { Err(io::Error::other(r.error())) }
}

/// What Piri has by that name: an answer, not a guess when it is silent.
fn piri_has(path: &str) -> io::Result<Option<Value>> {
    let r = client::request("GET", path, None)?;
    match r.status {
        404 => Ok(None),
        _ if r.ok() => Ok(Some(r.json())),
        _ => Err(io::Error::other(format!("Piri: {}", r.error()))),
    }
}

fn piri_container(name: &str) -> io::Result<Option<Value>> {
    // A name can look like the start of another one's id.
    Ok(piri_has(&format!("/containers/{name}/json"))?.filter(|c| name_of(c) == name))
}

fn piri_volume(name: &str) -> io::Result<Option<Value>> {
    piri_has(&format!("/volumes/{name}"))
}

fn docker(ctx: &str, args: &[&str]) -> io::Result<()> {
    let out = cli()?.arg("--context").arg(ctx).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output()?;
    if out.status.success() { Ok(()) } else { Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_owned())) }
}

// ---- for a front end

/// The move a front end asked for, as a program of its own that outlives it:
/// closing the terminal half-way must not leave a container down. What it
/// says comes to `emit`, line by line. `None`: only `--recover`.
pub fn detached(source: &str, names: Option<&[String]>, mut emit: impl FnMut(String)) {
    use std::os::unix::process::CommandExt;
    let mut ended = false;
    let run = (|| -> io::Result<()> {
        let mut cmd = Command::new(std::env::current_exe()?);
        match names {
            Some(names) => cmd.args(["import", source, "--move", "--yes", "--events"]).args(names),
            None => cmd.args(["import", "--recover", "--events"]),
        };
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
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
        emit(done_event(&Outcome::default(), Some(&why)));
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
    fn a_network_is_there_before_who_joins_it() {
        let all = [info("probe", "", &[], "container:id-sidecar"), info("sidecar", "", &[], "container:id-vpn"), info("vpn", "", &[], "bridge"), info("x", "", &[], "bridge")];
        let names = |j: &[Job]| in_order(j).iter().map(|j| j.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&jobs(&all)), ["vpn", "sidecar", "probe", "x"]);
        // A loop, which Docker would not start, still ends.
        let all = [info("a", "", &[], "container:id-b"), info("b", "", &[], "container:id-a")];
        assert_eq!(names(&jobs(&all)).len(), 2);
    }

    #[test]
    fn who_would_be_left_behind_running_stops_the_move() {
        let mut all = vec![info("db", "shop", &["pg"], "shop_default"), info("web", "shop", &[], "shop_default"), info("backup", "", &["pg"], "bridge"), info("sidecar", "", &[], "container:id-db"), info("far", "", &[], "bridge")];
        let why = |all: &[Value], with: &[usize], copied: &[&str]| {
            let all_jobs = jobs(all);
            let group: Vec<Job> = with.iter().map(|i| all_jobs[*i].clone()).collect();
            let copied: Vec<String> = copied.iter().map(|v| (*v).to_owned()).collect();
            left_behind(&group[0], &group, all, &copied, "Docker Engine").unwrap_or_default()
        };
        assert!(why(&all, &[0], &["pg"]).starts_with("web runs in Docker Engine and is of the same Compose project, shop"));
        assert_eq!(why(&all, &[0, 1], &["pg"]), "backup runs in Docker Engine on the same volume pg: move both together");
        // A volume that is a mount is shared by the two engines.
        assert_eq!(why(&all, &[0, 1], &[]), "sidecar runs in Docker Engine on its network: move both together");
        assert_eq!(why(&all, &[0, 1, 2, 3], &["pg"]), "");
        assert_eq!(why(&all, &[4], &[]), "");
        // Paused, it still has the files open; stopped, it is no matter.
        all[2]["State"] = json!({"Running": false, "Paused": true});
        assert!(why(&all, &[0, 1, 3], &["pg"]).starts_with("backup"));
        all[2]["State"] = json!({"Running": false});
        assert_eq!(why(&all, &[0, 1, 3], &["pg"]), "");
    }

    #[test]
    fn what_docker_starts_meanwhile_undoes_the_move() {
        let stopped = |name: &str, volumes: &[&str], at: &str| {
            let mut i = info(name, "", volumes, "bridge");
            i["State"] = json!({"Running": false, "StartedAt": at});
            i
        };
        let (old, new, never) = ("2027-01-01T10:00:00Z", "2027-01-01T10:05:00Z", "0001-01-01T00:00:00Z");
        let before = [stopped("db", &["pg"], old), stopped("backup", &["pg"], old), stopped("made", &["pg"], never), stopped("far", &["x"], old)];
        let rest = Rest { copied: vec!["pg".into()], started: before.iter().filter_map(|i| Some((i["Id"].as_str()?.to_owned(), started(i)?.to_owned()))).collect() };
        let group = vec![job(&before[0], &before)];
        let why = |now: &[Value]| disturbed(&group, now, &rest, "Docker Engine").map(|(_, why)| why).unwrap_or_default();
        assert_eq!(why(&before), "");
        let with = |at: usize, i: Value| {
            let mut now = before.to_vec();
            now[at] = i;
            why(&now)
        };
        // Also when it has stopped again.
        assert!(with(0, stopped("db", &["pg"], new)).starts_with("it was started again in Docker"));
        assert!(with(0, info("db", "", &["pg"], "bridge")).starts_with("it was started again in Docker"));
        assert!(why(&before[1..]).contains("removed in Docker"));
        // One that wrote to the volume for a moment, known before or not.
        assert_eq!(with(1, stopped("backup", &["pg"], new)), "backup was started in Docker Engine on the same volume pg while it was copied");
        assert!(with(2, stopped("made", &["pg"], new)).starts_with("made was started"));
        assert!(with(1, stopped("another", &["pg"], new)).starts_with("another was started"));
        assert_eq!(with(3, stopped("far", &["x"], new)), "", "not on its volumes");
    }

    #[test]
    fn the_way_back_to_docker_is_a_line_to_paste() {
        let w = |restart: Option<&str>| Was { name: "db".into(), id: "d1".into(), running: true, restart: restart.map(str::to_owned) };
        let kiri = crate::flavor::CONTEXT.get();
        assert_eq!(way_back(&w(None)), format!("docker --context {kiri} rm -f db && docker start db"));
        assert_eq!(way_back(&w(Some("on-failure:4"))), format!("docker --context {kiri} rm -f db && docker update --restart on-failure:4 db && docker start db"));
    }

    #[test]
    fn what_was_used_in_piri_since_is_not_deleted() {
        let at = "2027-01-01T10:00:00.500000000Z";
        let c = |status: &str, t: &str| json!({"State": {"Status": status, "Running": status == "running", "StartedAt": t}});
        assert!(!in_use_since(&c("created", "0001-01-01T00:00:00Z"), at));
        assert!(!in_use_since(&c("exited", "2027-01-01T10:00:00.400000000Z"), at));
        assert!(in_use_since(&c("exited", "2027-01-01T10:00:00.600000000Z"), at), "used, and stopped again");
        assert!(in_use_since(&c("running", "2027-01-01T09:59:00.000000000Z"), at), "it outlived the move");
    }

    #[test]
    fn a_container_that_falls_over_did_not_move() {
        assert_eq!(fell(&json!({"Running": true, "Restarting": false, "ExitCode": 0})), None);
        assert!(fell(&json!({"Running": false, "ExitCode": 1})).unwrap().contains("exit code 1"));
        // A restart policy that starts it over and over looks like running.
        assert!(fell(&json!({"Running": true, "Restarting": true, "ExitCode": 137})).is_some());
    }

    #[test]
    fn restart_policies_go_back_as_they_were() {
        let with = |p: Value| policy(&json!({"HostConfig": {"RestartPolicy": p}}));
        assert_eq!(with(json!({"Name": "no", "MaximumRetryCount": 0})), None);
        assert_eq!(with(json!({"Name": ""})), None);
        assert_eq!(with(json!({"Name": "always", "MaximumRetryCount": 0})).as_deref(), Some("always"));
        assert_eq!(with(json!({"Name": "on-failure", "MaximumRetryCount": 5})).as_deref(), Some("on-failure:5"));
        assert_eq!(with(json!({"Name": "on-failure", "MaximumRetryCount": 0})).as_deref(), Some("on-failure"));
    }

    #[test]
    fn the_journal_says_what_to_put_back() {
        let mut all = vec![info("sidecar", "", &[], "container:id-vpn"), info("vpn", "", &["keys"], "bridge")];
        all[1]["HostConfig"]["RestartPolicy"] = json!({"Name": "always"});
        all[0]["State"]["Running"] = json!(false);
        let mut log = Journal::begin("default", &jobs(&all));
        assert_eq!(log.names(), "vpn, sidecar");
        assert_eq!(log.was[0], Was { name: "vpn".into(), id: "id-vpn".into(), running: true, restart: Some("always".into()) });
        assert!(!log.was[1].running);
        log.containers.push(Made { name: "vpn".into(), id: None });
        log.volumes.push(Made { name: "keys".into(), id: Some("2027-01-01T10:00:00.000000000Z".into()) });
        let text = serde_json::to_string(&log).unwrap();
        assert!(text.contains(r#""phase":"copying""#), "{text}");
        assert_eq!(serde_json::from_str::<Journal>(&text).unwrap(), log);
    }

    #[test]
    fn one_move_at_a_time_on_the_machine() {
        // The name is the machine's: a move under way here would hold it.
        if under_way() {
            return;
        }
        let held = lock().unwrap();
        assert!(under_way());
        assert!(lock().unwrap_err().to_string().contains("under way"));
        drop(held);
        assert!(!under_way());
    }

    #[test]
    fn reads_what_to_move() {
        let a = parse(&["default", "--move", "--yes", "web", "db"]).unwrap();
        assert_eq!(a, Args { source: Some("default"), names: vec!["web", "db"], yes: true, ..Args::default() });
        assert_eq!(parse(&["--move"]).unwrap(), Args::default());
        assert!(parse(&["--move", "--force"]).unwrap_err().to_string().starts_with("usage:"));
        // Only the first word is a source: a container may be called "default".
        assert_eq!(parse(&["--move", "default"]).unwrap().names, ["default"]);
        assert!(parse(&["default", "--recover"]).unwrap().recover);
        assert!(parse(&["--recover", "web"]).is_err());
    }

    #[test]
    fn names_are_compared_whole() {
        let c = json!({"Id": "0123456789abcdef", "Name": "/web"});
        assert!(is_called(&c, "web") && is_called(&c, "0123456789ab"));
        assert!(!is_called(&c, "we") && !is_called(&c, "0123"));
        assert_eq!(["nginx", "nginx:1", "localhost:5000/app", "a/b@sha256:1"].map(tagged), ["nginx:latest", "nginx:1", "localhost:5000/app:latest", "a/b@sha256:1"]);
    }
}
