//! The importer on a Linux host: which Docker engines are beside Piri, how
//! the docker CLI reaches them without the person's own docker settings being
//! touched, and what of a container does not come along. `--move` is in
//! [`super::moving`].

use std::ffi::OsString;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use serde_json::{Value, json};

use super::{anonymous, has, json_lines, json_lines_found, known, label, moving, volumes_of};
use crate::client;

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
pub fn config() -> io::Result<&'static Path> {
    static DIR: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    DIR.get_or_init(|| make_config().map_err(|e| format!("the importer's docker settings: {e}"))).as_deref().map_err(|e| io::Error::other(e.clone()))
}

/// In ~/.kiri, as all else an account keeps, and not where XDG_CONFIG_HOME
/// says: with that in /etc/environment root's is the person's under sudo, and
/// what root makes there, the person cannot write to.
fn make_config() -> io::Result<PathBuf> {
    let state = crate::daemon::state_dir()?;
    let dir = state.join("import-docker");
    write_ends(&dir).map_err(|e| not_ours(e, &state))?;
    // 0.8.0 kept its journal there: a move that was cut off is still known.
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    if let Some(old) = crate::ui::xdg_config_dir(env("XDG_CONFIG_HOME").as_deref(), env("HOME").as_deref()) {
        take_over(&old.join("kiri/import-docker/move.json"), &dir.join("move.json"));
    }
    Ok(dir)
}

/// Moves this account's own file `old` to `new`, when there is none yet.
fn take_over(old: &Path, new: &Path) {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid cannot fail.
    let me = unsafe { libc::geteuid() };
    if !new.exists() && std::fs::symlink_metadata(old).is_ok_and(|m| m.is_file() && m.uid() == me) {
        let _ = std::fs::rename(old, new);
    }
}

/// What to do when `state` cannot be written to.
fn not_ours(e: io::Error, state: &Path) -> io::Error {
    if e.kind() != io::ErrorKind::PermissionDenied {
        return e;
    }
    let at = state.display();
    io::Error::new(e.kind(), format!("this account may not write to {at}, as after a sudo that kept HOME: sudo chown -R \"$USER\" {at}"))
}

fn write_ends(dir: &Path) -> io::Result<()> {
    let mut ends = vec![(crate::flavor::CONTEXT.get(), client::socket()?)];
    // "default" is docker's own word, for what DOCKER_HOST says (see `aim`).
    ends.extend(super::SOURCES.iter().filter(|(id, _)| *id != "default").filter_map(|(id, _)| Some((*id, socket_of(id)?))));
    for (name, socket) in ends {
        crate::dockerctx::write_context(&crate::dockerctx::context_meta(dir, name), name, "", &format!("unix://{}", socket.display()))?;
    }
    Ok(())
}

/// Points a docker CLI at the importer's own settings. Piri's `docker`
/// wrapper would set DOCKER_HOST to Piri when nothing else does, and make
/// `--context default` Piri as well.
pub fn aim(cmd: &mut Command) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let docker = socket_of("default").unwrap_or_default();
    cmd.env("DOCKER_CONFIG", config()?).env("DOCKER_HOST", OsString::from(format!("unix://{}", docker.display())));
    if moving::signals_held() {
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

pub fn name_of(info: &Value) -> String {
    info["Name"].as_str().unwrap_or("").trim_start_matches('/').to_owned()
}

pub fn running(info: &Value) -> bool {
    ["Running", "Restarting", "Paused"].iter().any(|k| info["State"][k] == true)
}

/// The name of the container whose network `info` joins, among `all`.
pub fn joins(info: &Value, all: &[Value]) -> Option<String> {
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
pub fn stays(info: &Value) -> Option<String> {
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
pub fn lost(info: &Value) -> Option<String> {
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

pub fn volume_info(ctx: &str, name: &str) -> io::Result<Value> {
    json_lines(ctx, &["volume", "inspect", "--format", "{{json .}}", name])?.into_iter().next().ok_or_else(|| io::Error::other(format!("{ctx}: no such volume: {name}")))
}

pub fn mount_options(volume: &Value) -> Option<Value> {
    let o = volume["Options"].as_object()?;
    let kept: serde_json::Map<String, Value> = o.iter().filter(|(k, _)| ["type", "device", "o"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    kept.contains_key("device").then_some(Value::Object(kept))
}

pub fn create_volume(name: &str, options: Value, labels: &Value) -> io::Result<()> {
    let r = client::request("POST", "/volumes/create", Some(&json!({"Name": name, "Driver": "local", "DriverOpts": options, "Labels": labels})))?;
    if r.ok() { Ok(()) } else { Err(io::Error::other(format!("Piri: {}", r.error()))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, project: &str, volumes: &[&str], mode: &str) -> Value {
        let mounts: Vec<Value> = volumes.iter().map(|v| json!({"Type": "volume", "Name": v, "Destination": "/d"})).collect();
        let labels = if project.is_empty() { json!({}) } else { json!({"com.docker.compose.project": project}) };
        json!({"Id": format!("id-{name}"), "Name": format!("/{name}"), "State": {"Running": true}, "Config": {"Image": "i", "Labels": labels}, "Mounts": mounts, "HostConfig": {"NetworkMode": mode}})
    }

    #[test]
    fn a_folder_of_another_account_says_what_to_do() {
        let state = Path::new("/home/u/.kiri");
        let why = not_ours(io::ErrorKind::PermissionDenied.into(), state);
        assert_eq!(why.kind(), io::ErrorKind::PermissionDenied);
        assert!(why.to_string().contains("sudo chown -R \"$USER\" /home/u/.kiri"), "{why}");
        assert!(!not_ours(io::ErrorKind::StorageFull.into(), state).to_string().contains("chown"));
    }

    #[test]
    fn a_cut_off_move_of_0_8_0_is_still_known() {
        let dir = std::env::temp_dir().join(format!("piri-take-over-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (old, new) = (dir.join("old.json"), dir.join("new.json"));
        take_over(&old, &new);
        assert!(!new.exists());
        std::fs::write(&old, "1").unwrap();
        take_over(&old, &new);
        assert!(!old.exists() && std::fs::read_to_string(&new).unwrap() == "1");
        // A newer one is not written over.
        std::fs::write(&old, "2").unwrap();
        take_over(&old, &new);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "1");
        std::fs::remove_dir_all(&dir).unwrap();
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
