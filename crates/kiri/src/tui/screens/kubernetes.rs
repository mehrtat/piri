//! Kubernetes: the cluster's state, its pods and services by namespace with
//! logs and details, publishing a web port, and the cluster's settings with
//! what kubectl needs.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use serde_json::{Value, json};

use super::share::{public_warning, valid_passcode};
use super::{Action, Ctx, Field, Screen, Theme, ToastKind, Tone};
use crate::tui::text::clean;
use crate::tui::widgets::{Cell, Column, LogView, Row, Table, TextView, panel, put, tabs};

const TABS: [&str; 3] = ["1 Pods", "2 Services", "3 Cluster"];
const PODS: usize = 0;
const SERVICES: usize = 1;
const CLUSTER: usize = 2;
/// Seconds between two listings while the screen is shown.
const POLL: u32 = 3;
/// Ports the window never takes for a web server (ui/index.html NOT_HTTP).
const NOT_HTTP: [u64; 14] = [22, 25, 53, 1883, 2181, 3306, 5432, 5672, 6379, 6443, 9042, 9092, 11211, 27017];

/// A link of this UI to something in the cluster.
#[derive(Debug, Default, Clone)]
struct Link {
    source: String,
    url: String,
}

/// What a publish form is about.
#[derive(Debug, Default, Clone)]
struct Publish {
    kind: &'static str,
    ns: String,
    name: String,
    ip: String,
    image: String,
    /// (port, the port behind it)
    ports: Vec<(u64, u64)>,
    port: u64,
    subdomain: String,
    auth: String,
}

#[derive(Debug)]
pub struct Kubernetes {
    tab: usize,
    /// The last `k8s` event.
    data: Option<Value>,
    pods: Table,
    services: Table,
    /// The pod or service whose page is open, "ns/name".
    open: Option<String>,
    logs_shown: bool,
    detail: TextView,
    log: LogView,
    /// The stream asked for, or "" for none.
    log_key: String,
    container: usize,
    previous: bool,
    links: BTreeMap<u64, Link>,
    signed_in: bool,
    op_line: String,
    op_error: String,
    op_done: String,
    cluster_view: TextView,
    publish: Option<Publish>,
    /// The pod a confirm is about: (namespace, name).
    deleting: Option<(String, String)>,
    /// The links a confirm is about.
    closing: Vec<u64>,
    /// The settings a confirm is about.
    setting: Option<Value>,
    stopped: bool,
    visible: bool,
    seconds: u32,
    tab_spots: Vec<(Rect, usize)>,
}

impl Default for Kubernetes {
    fn default() -> Kubernetes {
        Kubernetes {
            tab: PODS,
            data: None,
            pods: Table::new(vec![
                Column::new("", 1),
                Column::new("NAME", 16).grow(3),
                Column::new("STATUS", 10).grow(1),
                Column::new("READY", 5),
                Column::new("RESTARTS", 8).right().optional(2),
                Column::new("AGE", 4).right().optional(3),
                Column::new("PUBLIC", 6),
            ]),
            services: Table::new(vec![
                Column::new("NAME", 14).grow(2),
                Column::new("TYPE", 12),
                Column::new("PORTS", 10).grow(2),
                Column::new("CLUSTER IP", 12).optional(1),
                Column::new("AGE", 4).right().optional(2),
                Column::new("PUBLIC", 6),
            ]),
            open: None,
            logs_shown: false,
            detail: TextView::wrapped(),
            log: LogView::new(),
            log_key: String::new(),
            container: 0,
            previous: false,
            links: BTreeMap::new(),
            signed_in: false,
            op_line: String::new(),
            op_error: String::new(),
            op_done: String::new(),
            cluster_view: TextView::wrapped(),
            publish: None,
            deleting: None,
            closing: Vec::new(),
            setting: None,
            stopped: false,
            visible: false,
            seconds: 0,
            tab_spots: Vec::new(),
        }
    }
}

fn text_of(v: &Value) -> String {
    clean(v.as_str().unwrap_or(""))
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn key_of(v: &Value) -> String {
    format!("{}/{}", v["ns"].as_str().unwrap_or(""), v["name"].as_str().unwrap_or(""))
}

/// default first, the cluster's own last.
fn rank(ns: &str) -> u8 {
    match ns {
        "default" => 0,
        n if n.starts_with("kube-") => 2,
        _ => 1,
    }
}

/// Seconds since 1970 of a time as the cluster writes it, `2026-01-02T03:04:05Z`.
fn epoch(time: &str) -> Option<u64> {
    let n = |at: usize, len: usize| -> Option<i64> { time.get(at..at + len)?.parse().ok() };
    let (year, month, day) = (n(0, 4)?, n(5, 2)?, n(8, 2)?);
    let (hour, minute, second) = (n(11, 2)?, n(14, 2)?, n(17, 2)?);
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).ok()
}

fn age(created: &Value) -> (String, f64) {
    let Some(then) = created.as_str().and_then(epoch) else { return (String::new(), 0.0) };
    let s = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()).saturating_sub(then);
    let text = match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    };
    (text, s as f64)
}

fn pod_look(p: &Value, theme: &Theme) -> (&'static str, Tone) {
    match p["status"].as_str().unwrap_or("") {
        "Running" if p["allReady"] == true => (theme.glyph("●", "*"), Tone::Ok),
        "Succeeded" | "Completed" => (theme.glyph("○", "-"), Tone::Muted),
        "Running" | "Pending" | "ContainerCreating" | "PodInitializing" | "Terminating" => (theme.glyph("◌", "~"), Tone::Warn),
        _ => (theme.glyph("✗", "x"), Tone::Err),
    }
}

fn web(name: &Value, protocol: &Value, port: u64, target: u64) -> bool {
    let named = [name, protocol].iter().filter_map(|v| v.as_str()).any(|s| {
        let s = s.to_ascii_lowercase();
        s.contains("http") || s.contains("web")
    });
    named || (!NOT_HTTP.contains(&port) && !NOT_HTTP.contains(&target))
}

fn tcp(v: &Value) -> bool {
    v["protocol"].as_str().is_none_or(|p| p.is_empty() || p == "TCP")
}

/// A service's web ports: (port, target).
fn service_ports(s: &Value) -> Vec<(u64, u64)> {
    array(&s["ports"])
        .iter()
        .filter(|p| tcp(p))
        .filter_map(|p| {
            let port = p["port"].as_u64()?;
            let target = p["targetPort"].as_u64().unwrap_or(port);
            web(&p["name"], &p["appProtocol"], port, target).then_some((port, target))
        })
        .collect()
}

/// A pod's web ports: those its containers declare, else those its services
/// send to it.
fn pod_ports(pod: &Value, services: &[Value]) -> Vec<(u64, u64)> {
    let declared: Vec<&Value> = array(&pod["containers"]).iter().flat_map(|c| array(&c["ports"])).filter(|p| tcp(p)).collect();
    let mut ports: Vec<(u64, u64)> = if declared.is_empty() {
        let labels = &pod["labels"];
        services
            .iter()
            .filter(|s| s["ns"] == pod["ns"])
            .filter(|s| s["selector"].as_object().is_some_and(|sel| !sel.is_empty() && sel.iter().all(|(k, v)| &labels[k] == v)))
            .flat_map(|s| array(&s["ports"]))
            .filter(|p| tcp(p))
            .filter_map(|p| p["targetPort"].as_u64().filter(|t| web(&p["name"], &p["appProtocol"], p["port"].as_u64().unwrap_or(*t), *t)))
            .map(|t| (t, t))
            .collect()
    } else {
        declared.iter().filter_map(|p| p["containerPort"].as_u64().filter(|n| web(&p["name"], &Value::Null, *n, *n))).map(|n| (n, n)).collect()
    };
    ports.sort_unstable();
    ports.dedup();
    ports
}

fn best(ports: &[(u64, u64)]) -> u64 {
    let usual = [80, 8080, 443, 3000, 8000];
    ports.iter().find(|p| usual.contains(&p.0) || usual.contains(&p.1)).or_else(|| ports.first()).map_or(0, |p| p.0)
}

fn pair(theme: &Theme, label: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![Span::styled(format!("{label:<10}"), theme.fg(Tone::Muted)), Span::raw(value.into())])
}

/// Sets of kubeconfig this account's kubectl reads.
fn kubeconfig() -> String {
    std::env::var("KUBECONFIG").ok().filter(|v| !v.is_empty()).map_or_else(|| "~/.kube/config".to_owned(), |v| clean(&v))
}

impl Kubernetes {
    fn field(&self, name: &str) -> &Value {
        static NULL: Value = Value::Null;
        self.data.as_ref().map_or(&NULL, |d| &d[name])
    }

    fn state(&self) -> &str {
        self.field("state").as_str().unwrap_or("")
    }

    fn running(&self) -> bool {
        self.state() == "running"
    }

    /// A start, stop, change or delete on its way.
    fn busy(&self) -> Option<&str> {
        self.field("op").as_str()
    }

    fn context(&self) -> String {
        let c = text_of(self.field("context"));
        if c.is_empty() { "kiri".to_owned() } else { c }
    }

    fn api_port(&self) -> u64 {
        self.field("port").as_u64().filter(|p| *p > 0).unwrap_or(6443)
    }

    fn table(&self) -> &Table {
        if self.tab == SERVICES { &self.services } else { &self.pods }
    }

    /// The pod or service an action is about: the open one, else the one under
    /// the cursor.
    fn selected(&self) -> Option<Value> {
        if self.tab == CLUSTER {
            return None;
        }
        let id = self.open.as_deref().or_else(|| self.table().current_id())?;
        let list = if self.tab == SERVICES { "services" } else { "pods" };
        array(self.field(list)).iter().find(|v| key_of(v) == id).cloned()
    }

    /// The links to this pod or service.
    fn links_of<'a>(&'a self, kind: &str, key: &str) -> impl Iterator<Item = (u64, &'a Link)> {
        let prefix = format!("{kind} {key} :");
        self.links.iter().filter(move |(_, l)| l.source.starts_with(&prefix)).map(|(id, l)| (*id, l))
    }

    fn redraw(&mut self, theme: &Theme) {
        let public = |kind: &str, v: &Value| {
            let shared = self.links_of(kind, &key_of(v)).next().is_some();
            Cell::new(if shared { "public" } else { "" }).tone(Tone::Ext)
        };
        let ordered = |list: &str| {
            let mut all: Vec<&Value> = array(self.field(list)).iter().collect();
            all.sort_by_key(|v| (rank(v["ns"].as_str().unwrap_or("")), key_of(v)));
            all
        };
        let pods: Vec<Row> = ordered("pods")
            .into_iter()
            .map(|p| {
                let (mark, tone) = pod_look(p, theme);
                let (age, seconds) = age(&p["created"]);
                let restarts = p["restarts"].as_u64().unwrap_or(0);
                Row {
                    id: key_of(p),
                    group: text_of(&p["ns"]),
                    search: format!("{} {}", text_of(&p["owner"]), text_of(&p["ip"])),
                    cells: vec![
                        Cell::new(mark).tone(tone),
                        Cell::new(text_of(&p["name"])),
                        Cell::new(text_of(&p["status"])).tone(tone),
                        Cell::new(text_of(&p["ready"])),
                        Cell::new(restarts.to_string()).number(restarts as f64),
                        Cell::new(age).number(seconds),
                        public("pod", p),
                    ],
                }
            })
            .collect();
        let services: Vec<Row> = ordered("services")
            .into_iter()
            .map(|s| {
                let ports = array(&s["ports"]).iter().map(|p| {
                    let port = p["port"].as_u64().unwrap_or(0);
                    match p["nodePort"].as_u64() {
                        Some(node) => format!("{port}:{node}"),
                        None => port.to_string(),
                    }
                });
                let (age, seconds) = age(&s["created"]);
                Row {
                    id: key_of(s),
                    group: text_of(&s["ns"]),
                    search: text_of(&s["ns"]),
                    cells: vec![
                        Cell::new(text_of(&s["name"])),
                        Cell::new(text_of(&s["type"])).tone(Tone::Muted),
                        Cell::new(ports.collect::<Vec<_>>().join(", ")),
                        Cell::new(text_of(&s["clusterIP"])).tone(Tone::Muted),
                        Cell::new(age).number(seconds),
                        public("service", s),
                    ],
                }
            })
            .collect();
        self.pods.set_rows(pods);
        self.services.set_rows(services);
    }

    fn list(ctx: &mut Ctx) {
        Self::k8s(ctx, "list", Value::Null);
    }

    fn k8s(ctx: &mut Ctx, action: &str, value: Value) {
        let mut command = json!({"action": action});
        if !value.is_null() {
            command["value"] = value;
        }
        ctx.send("k8s", command);
    }

    fn stop_logs(&mut self, ctx: &mut Ctx) {
        if !self.log_key.is_empty() {
            self.log_key.clear();
            Self::k8s(ctx, "logsstop", Value::Null);
        }
    }

    fn start_logs(&mut self, ctx: &mut Ctx) {
        self.stop_logs(ctx);
        self.log = LogView::new();
        let Some(pod) = self.selected() else { return };
        let containers = array(&pod["containers"]);
        let Some(container) = containers.get(self.container % containers.len().max(1)) else { return };
        let (ns, name, container) = (pod["ns"].as_str().unwrap_or(""), pod["name"].as_str().unwrap_or(""), container["name"].as_str().unwrap_or(""));
        self.log_key = format!("{ns}/{name}/{container}{}", if self.previous { "/previous" } else { "" });
        Self::k8s(ctx, "logs", json!({"ns": ns, "pod": name, "container": container, "previous": self.previous}));
    }

    fn close(&mut self, ctx: &mut Ctx) {
        self.stop_logs(ctx);
        self.open = None;
        self.logs_shown = false;
    }

    fn select_tab(&mut self, tab: usize, ctx: &mut Ctx) {
        self.close(ctx);
        self.tab = tab;
        self.cluster_view.top();
    }

    fn start_cluster(&self, ctx: &mut Ctx) {
        match self.busy() {
            Some(_) => ctx.toast(ToastKind::Info, "The cluster is busy with another change"),
            None if self.running() => ctx.toast(ToastKind::Info, "The cluster runs already"),
            None => Self::k8s(ctx, "start", Value::Null),
        }
    }

    fn ask_stop(&self, ctx: &mut Ctx) {
        if !self.running() {
            return ctx.toast(ToastKind::Info, "The cluster does not run");
        }
        ctx.confirm("stop", "Stop the cluster", vec!["Stop Kubernetes?".to_owned(), "Its pods stop and public links to them go dead. The data stays.".to_owned()]);
    }

    fn ask_delete_cluster(&self, ctx: &mut Ctx) {
        if self.data.is_none() || self.state() == "absent" {
            return ctx.toast(ToastKind::Info, "There is no cluster");
        }
        ctx.confirm(
            "deletecluster",
            "Delete the cluster",
            vec![
                "Delete the Kubernetes cluster?".to_owned(),
                format!("Everything in it goes: its pods, services, volumes and other resources, and the {} kubectl context.", self.context()),
                "The next start makes a new, empty cluster.".to_owned(),
            ],
        );
    }

    fn ask_delete_pod(&mut self, ctx: &mut Ctx) {
        if self.tab != PODS {
            return;
        }
        let Some(pod) = self.selected() else { return };
        let owner = pod["owner"].as_str().unwrap_or("");
        let after = if owner.is_empty() {
            "Nothing starts it again."
        } else if owner.starts_with("ReplicaSet") {
            "Its deployment starts a new pod in its place."
        } else if owner.starts_with("Job") {
            "Its job may start it again."
        } else {
            "Its owner may start a new one."
        };
        let (ns, name) = (pod["ns"].as_str().unwrap_or("").to_owned(), pod["name"].as_str().unwrap_or("").to_owned());
        ctx.confirm("delete", "Delete pod", vec![format!("Delete the pod {}/{}?", clean(&ns), clean(&name)), after.to_owned(), "Its containers stop and their files go.".to_owned()]);
        self.deleting = Some((ns, name));
    }

    /// p: asks to close the link there is, else what to publish.
    fn publish(&mut self, ctx: &mut Ctx) {
        let kind = if self.tab == SERVICES { "service" } else { "pod" };
        let Some(v) = self.selected() else { return };
        let (ids, mut body): (Vec<u64>, Vec<String>) = self.links_of(kind, &key_of(&v)).map(|(id, l)| (id, clean(if l.url.is_empty() { &l.source } else { &l.url }))).unzip();
        if !ids.is_empty() {
            body.push("Visitors lose it at once.".to_owned());
            self.closing = ids;
            return ctx.confirm("unshare", "Stop sharing", body);
        }
        if !self.signed_in {
            return ctx.toast(ToastKind::Info, "Sign in on the Share screen first");
        }
        let (ns, name) = (v["ns"].as_str().unwrap_or("").to_owned(), v["name"].as_str().unwrap_or("").to_owned());
        if ns == "kube-system" || (kind == "service" && ns == "default" && name == "kubernetes") {
            return ctx.toast(ToastKind::Info, "The cluster's own services and pods are never shared");
        }
        let (ip, ports, image) = if kind == "service" {
            let ip = v["clusterIP"].as_str().unwrap_or("");
            if ip.is_empty() || ip == "None" {
                return ctx.toast(ToastKind::Info, "A headless service has no address to share");
            }
            (ip, service_ports(&v), String::new())
        } else {
            let ip = v["ip"].as_str().unwrap_or("");
            if ip.is_empty() || v["status"] != "Running" {
                return ctx.toast(ToastKind::Info, "Only a running pod can be shared");
            }
            (ip, pod_ports(&v, array(self.field("services"))), text_of(&v["containers"][0]["image"]))
        };
        if ports.is_empty() {
            return ctx.toast(ToastKind::Info, "It has no web port to share");
        }
        let choices = ports.iter().map(|p| p.0.to_string()).collect::<Vec<_>>().join(", ");
        ctx.prompt(
            "publish",
            format!("Share {kind} {}/{} to the internet", clean(&ns), clean(&name)),
            vec![Field::new(format!("Port ({choices})"), best(&ports).to_string()), Field::new("Name in the address (optional)", ""), Field::secret("Password or user:password (empty: none)")],
        );
        self.publish = Some(Publish { kind, ip: ip.to_owned(), ns, name, image, ports, ..Publish::default() });
    }

    /// A change of settings, sent with the rest of them as the engine wants.
    fn set(&mut self, key: &str, value: Value, ctx: &mut Ctx) {
        if self.data.is_none() {
            return ctx.toast(ToastKind::Info, "The cluster is not read yet");
        }
        if self.busy().is_some() {
            return ctx.toast(ToastKind::Info, "The cluster is busy with another change");
        }
        let config = self.field("config");
        let mut all = json!({"lan": config["lan"] == true, "tls_san": array(&config["tls_san"])});
        all[key] = value;
        let opens = key == "lan" && all["lan"] == true;
        let mut body = Vec::new();
        if opens {
            body.push("The Kubernetes API becomes reachable from your network, not only from this server.".to_owned());
        }
        if self.running() {
            body.push("The cluster restarts to apply this; its pods stop for a moment.".to_owned());
        }
        if body.is_empty() {
            Self::k8s(ctx, "set", all);
        } else {
            self.setting = Some(all);
            ctx.confirm("set", "Change the cluster", body);
        }
    }

    fn ask_setting(&mut self, tag: &str, label: &str, value: String, ctx: &mut Ctx) {
        ctx.prompt(tag, "Cluster setting", vec![Field::new(label, value)]);
    }

    fn cluster_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        let config = self.field("config").clone();
        let joined = |v: &Value, by: &str| array(v).iter().filter_map(Value::as_str).collect::<Vec<_>>().join(by);
        match key.code {
            KeyCode::Char('l') => self.set("lan", json!(config["lan"] != true), ctx),
            KeyCode::Char('P') => self.ask_setting("port", "Port of the API server", self.api_port().to_string(), ctx),
            KeyCode::Char('T') => self.ask_setting("tls", "Other names of the API certificate, comma separated", joined(&config["tls_san"], ","), ctx),
            KeyCode::Char('V') => self.ask_setting("version", "k3s version (empty: the default)", config["version"].as_str().unwrap_or("").to_owned(), ctx),
            KeyCode::Char('A') => self.ask_setting("args", "Extra k3s arguments, space separated", joined(&config["k3s_args"], " "), ctx),
            KeyCode::Char('y') => ctx.copy(format!("kubectl --context {} get pods -A", self.context())),
            KeyCode::Char('Y') => ctx.copy(format!("ssh -L {0}:127.0.0.1:{0} <user>@<this-server>", self.api_port())),
            _ => return self.cluster_view.key(key),
        }
        true
    }

    fn detail_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        // `n` is the next match only while there is a search.
        if self.logs_shown && (key.code != KeyCode::Char('n') || self.log.searching()) && self.log.key(key) {
            return true;
        }
        match key.code {
            KeyCode::Esc => self.close(ctx),
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Right | KeyCode::Left if self.tab == PODS => {
                self.logs_shown = !self.logs_shown;
                if self.logs_shown {
                    self.start_logs(ctx);
                } else {
                    self.stop_logs(ctx);
                }
            }
            KeyCode::Char('c') if self.logs_shown => {
                self.container += 1;
                self.start_logs(ctx);
            }
            KeyCode::Char('P') if self.logs_shown => {
                self.previous = !self.previous;
                self.start_logs(ctx);
            }
            KeyCode::Char('y') if self.logs_shown => ctx.copy(self.log.text()),
            KeyCode::Char('d') => self.ask_delete_pod(ctx),
            KeyCode::Char('p') => self.publish(ctx),
            KeyCode::Char('u') => self.copy_url(ctx),
            _ => return self.detail.key(key),
        }
        true
    }

    fn copy_url(&mut self, ctx: &mut Ctx) {
        let kind = if self.tab == SERVICES { "service" } else { "pod" };
        let Some(v) = self.selected() else { return };
        match self.links_of(kind, &key_of(&v)).map(|(_, l)| l.url.clone()).find(|u| !u.is_empty()) {
            Some(url) => ctx.copy(url),
            None => ctx.toast(ToastKind::Info, "It has no public link (p makes one)"),
        }
    }

    fn open_page(&mut self) {
        if let Some(id) = self.table().current_id().map(str::to_owned) {
            self.open = Some(id);
            self.logs_shown = false;
            self.container = 0;
            self.previous = false;
            self.detail.top();
        }
    }

    fn page_lines(&self, v: &Value, theme: &Theme) -> Vec<Line<'static>> {
        let kind = if self.tab == SERVICES { "service" } else { "pod" };
        let mut lines = vec![Line::styled(text_of(&v["name"]), theme.bold(Tone::Light)), pair(theme, "Namespace", text_of(&v["ns"]))];
        if kind == "pod" {
            let (mark, tone) = pod_look(v, theme);
            lines.push(Line::from(vec![Span::styled(format!("{:<10}", "Status"), theme.fg(Tone::Muted)), Span::styled(format!("{mark} {}", text_of(&v["status"])), theme.fg(tone))]));
            lines.push(pair(theme, "Ready", text_of(&v["ready"])));
            lines.push(pair(theme, "Restarts", v["restarts"].as_u64().unwrap_or(0).to_string()));
            lines.push(pair(theme, "Age", age(&v["created"]).0));
            lines.push(pair(theme, "Pod IP", text_of(&v["ip"])));
            lines.push(pair(theme, "Node", text_of(&v["node"])));
            lines.push(pair(theme, "Owner", text_of(&v["owner"])));
        } else {
            lines.push(pair(theme, "Type", text_of(&v["type"])));
            lines.push(pair(theme, "Cluster IP", text_of(&v["clusterIP"])));
            lines.push(pair(theme, "Age", age(&v["created"]).0));
            for p in array(&v["ports"]) {
                let target = p["targetPort"].as_u64().map_or_else(|| text_of(&p["targetPort"]), |n| n.to_string());
                let mut line = format!("{} {} {} {target}", p["port"].as_u64().unwrap_or(0), text_of(&p["protocol"]), theme.glyph("→", "->"));
                if let Some(node) = p["nodePort"].as_u64() {
                    line += &format!(", node port {node}");
                }
                lines.push(pair(theme, "Port", line));
            }
            if v["type"] == "LoadBalancer" {
                for (port, _) in service_ports(v) {
                    let scheme = if port == 443 { "https" } else { "http" };
                    lines.push(pair(theme, "Here", format!("{scheme}://localhost:{port}")));
                }
            }
            let ingress = array(&v["ingress"]).iter().map(text_of).collect::<Vec<_>>().join(", ");
            if !ingress.is_empty() {
                lines.push(pair(theme, "Ingress", ingress));
            }
        }
        for (label, key) in [("Labels", "labels"), ("Selector", "selector")] {
            let all: Vec<String> = v[key].as_object().into_iter().flatten().map(|(k, v)| format!("{}={}", clean(k), text_of(v))).collect();
            if !all.is_empty() {
                lines.push(pair(theme, label, all.join(", ")));
            }
        }
        for (_, l) in self.links_of(kind, &key_of(v)) {
            let url = if l.url.is_empty() { "getting a link…".to_owned() } else { l.url.clone() };
            lines.push(Line::from(vec![Span::styled(format!("{:<10}", "Public"), theme.fg(Tone::Muted)), Span::styled(url, theme.bold(Tone::Ext))]));
        }
        for c in array(&v["containers"]) {
            lines.push(Line::default());
            lines.push(Line::styled(format!("Container {}", text_of(&c["name"])), theme.bold(Tone::Accent)));
            lines.push(pair(theme, "Image", text_of(&c["image"])));
            let mut state = text_of(&c["state"]);
            let reason = text_of(&c["reason"]);
            if !reason.is_empty() {
                state += &format!(", {reason}");
            }
            if let Some(code) = c["exit"].as_i64() {
                state += &format!(", exit {code}");
            }
            lines.push(pair(theme, "State", state));
            let message = text_of(&c["message"]);
            if !message.is_empty() {
                lines.push(Line::styled(message, theme.fg(Tone::Err)));
            }
            let ports: Vec<String> = array(&c["ports"]).iter().filter_map(|p| p["containerPort"].as_u64()).map(|p| p.to_string()).collect();
            if !ports.is_empty() {
                lines.push(pair(theme, "Ports", ports.join(", ")));
            }
        }
        lines
    }

    fn summary(&self, theme: &Theme) -> Line<'static> {
        if self.data.is_none() {
            return Line::styled("Reading the cluster…", theme.fg(Tone::Muted));
        }
        let (word, tone) = match (self.busy(), self.state()) {
            (Some("start"), _) => ("starting…", Tone::Warn),
            (Some("stop"), _) => ("stopping…", Tone::Warn),
            (Some("set"), _) => ("applying settings…", Tone::Warn),
            (Some("deletecluster"), _) => ("being deleted…", Tone::Warn),
            (_, "running") if self.field("ready") == &json!(true) => ("running", Tone::Ok),
            (_, "running") => ("starting…", Tone::Warn),
            (_, "exited") => ("stopped", Tone::Muted),
            (_, "absent") => ("not set up", Tone::Muted),
            (_, "unreachable") => ("unreachable", Tone::Err),
            (_, _) => ("unknown", Tone::Warn),
        };
        let mut spans = vec![Span::styled("Cluster ", theme.fg(Tone::Muted)), Span::styled(word, theme.bold(tone))];
        let last = if self.op_error.is_empty() { self.op_line.clone() } else { String::new() };
        if !last.is_empty() {
            spans.push(Span::styled(format!("  {last}"), theme.fg(Tone::Faint)));
        }
        Line::from(spans)
    }

    fn errors(&self) -> Vec<String> {
        [self.op_error.clone(), text_of(self.field("error"))].into_iter().filter(|e| !e.is_empty()).collect()
    }

    fn cluster_lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        let muted = |s: String| Line::styled(s, theme.fg(Tone::Muted));
        let mut lines: Vec<Line<'static>> = self.errors().into_iter().map(|e| Line::styled(e, theme.fg(Tone::Err))).collect();
        if !self.op_done.is_empty() {
            lines.push(Line::styled(self.op_done.clone(), theme.fg(Tone::Ok)));
        }
        let config = self.field("config");
        let port = self.api_port();
        let list = |v: &Value| array(v).iter().map(text_of).collect::<Vec<_>>().join(", ");
        let or = |s: String, empty: &str| if s.is_empty() { empty.to_owned() } else { s };
        lines.extend([
            Line::styled("kubectl on this server (y copies)", theme.bold(Tone::Accent)),
            Line::raw(format!("  kubectl --context {} get pods -A", self.context())),
            muted(format!("The context is in {}.", kubeconfig())),
            Line::default(),
            Line::styled("From your computer (Y copies the tunnel)", theme.bold(Tone::Accent)),
            Line::raw(format!("  ssh -L {port}:127.0.0.1:{port} <user>@<this-server>")),
            muted(format!("Then copy the {} entries of the kubeconfig; the server stays https://127.0.0.1:{port}.", self.context())),
            Line::default(),
            Line::styled("Settings", theme.bold(Tone::Accent)),
            pair(theme, "LAN (l)", if config["lan"] == true { "the API is reachable from the network" } else { "only this server" }),
            pair(theme, "Port (P)", port.to_string()),
            pair(theme, "Names (T)", or(list(&config["tls_san"]), "none")),
            pair(theme, "Version (V)", or(text_of(&config["version"]), &format!("default {}", text_of(self.field("default_version"))))),
            pair(theme, "Args (A)", or(list(&config["k3s_args"]), "none")),
        ]);
        let manifests = text_of(self.field("manifests_dir"));
        if !manifests.is_empty() {
            lines.push(Line::default());
            lines.push(muted(format!("YAML files in {manifests} are applied to the cluster.")));
        }
        lines
    }

    fn empty_text(&self) -> String {
        match self.state() {
            _ if self.data.is_none() => "Reading the cluster…".to_owned(),
            "running" => "Nothing here yet.".to_owned(),
            "absent" => "No cluster yet. s makes and starts one.".to_owned(),
            "exited" => "The cluster is stopped. s starts it.".to_owned(),
            "unreachable" => "The engine does not answer.".to_owned(),
            _ => "The cluster's state is not known.".to_owned(),
        }
    }

    fn render_page(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let Some(v) = self.selected() else {
            put(buf, area.x, area.y, area.width, "It is gone. Esc goes back.", theme.fg(Tone::Muted), theme);
            return;
        };
        let names: &[&str] = if self.tab == PODS { &["Info", "Logs"] } else { &["Info"] };
        let title = format!("{}/{}", text_of(&v["ns"]), text_of(&v["name"]));
        put(buf, area.x, area.y, area.width, &title, theme.bold(Tone::Light), theme);
        tabs(Rect::new(area.x, area.y + 1, area.width, 1), buf, theme, names, usize::from(self.logs_shown), focused);
        let body = Rect::new(area.x, area.y + 2, area.width, area.height.saturating_sub(2));
        if !self.logs_shown {
            let lines = self.page_lines(&v, theme);
            return self.detail.render(body, buf, &lines);
        }
        let containers = array(&v["containers"]);
        let name = containers.get(self.container % containers.len().max(1)).map(|c| text_of(&c["name"])).unwrap_or_default();
        let mut about = format!("container {name}");
        if containers.len() > 1 {
            about += " (c: next)";
        }
        about += if self.previous { ", the previous run (P: current)" } else { " (P: previous run)" };
        put(buf, body.x, body.y, body.width, &about, theme.fg(Tone::Faint), theme);
        self.log.render(Rect::new(body.x, body.y + 1, body.width, body.height.saturating_sub(1)), buf, theme);
    }
}

impl Screen for Kubernetes {
    fn id(&self) -> &'static str {
        "kubernetes"
    }
    fn title(&self) -> &'static str {
        "Kubernetes"
    }

    fn enter(&mut self, ctx: &mut Ctx) {
        self.visible = true;
        self.seconds = 0;
        Self::list(ctx);
        ctx.send("shares", Value::Null);
        if self.logs_shown {
            self.start_logs(ctx);
        }
    }

    fn leave(&mut self, ctx: &mut Ctx) {
        self.visible = false;
        self.stop_logs(ctx);
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        self.seconds += 1;
        if self.seconds.is_multiple_of(POLL) && !self.stopped {
            Self::list(ctx);
        }
    }

    fn on_event(&mut self, kind: &str, event: &Value, ctx: &mut Ctx) {
        let theme = ctx.theme;
        match kind {
            "k8s" => {
                self.data = Some(event.clone());
                self.redraw(&theme);
            }
            "k8sop" => {
                let what = event["op"].as_str().unwrap_or("");
                match event["state"].as_str() {
                    Some("progress") => {
                        self.op_line = text_of(&event["line"]);
                        self.op_error.clear();
                        self.op_done.clear();
                    }
                    Some("error") => {
                        self.op_line.clear();
                        self.op_error = text_of(&event["error"]);
                        ctx.toast(ToastKind::Error, format!("Kubernetes: {}", self.op_error));
                    }
                    Some("done") => {
                        self.op_line.clear();
                        self.op_error.clear();
                        self.op_done = match what {
                            "start" => "The cluster started.",
                            "stop" => "The cluster stopped.",
                            "deletecluster" => "The cluster is deleted.",
                            _ => "The settings are applied.",
                        }
                        .to_owned();
                        ctx.toast(ToastKind::Ok, self.op_done.clone());
                        if self.visible {
                            Self::list(ctx);
                        }
                    }
                    _ => {}
                }
            }
            "k8slogs" if !self.log_key.is_empty() && event["key"] == self.log_key.as_str() => {
                for part in array(&event["parts"]) {
                    self.log.push(part["e"] == true, part["t"].as_str().unwrap_or(""), &theme);
                }
            }
            "k8slogs-end" if !self.log_key.is_empty() && event["key"] == self.log_key.as_str() => {
                self.log.note("-- the log stream ended --", &theme);
            }
            "shareaccount" => self.signed_in = event["signedIn"] == true,
            "shares" => {
                for s in array(&event["shares"]) {
                    let Some(id) = s["id"].as_u64() else { continue };
                    let link = Link { source: s["source"].as_str().unwrap_or("").to_owned(), url: text_of(&s["url"]) };
                    self.links.insert(id, link);
                }
                self.redraw(&theme);
            }
            "share" => {
                let Some(id) = event["id"].as_u64() else { return };
                if event["state"] == "ended" {
                    self.links.remove(&id);
                } else {
                    let link = self.links.entry(id).or_default();
                    if let Some(source) = event["source"].as_str() {
                        link.source = source.to_owned();
                    }
                    if let Some(url) = event["url"].as_str() {
                        link.url = clean(url);
                    }
                }
                self.redraw(&theme);
            }
            "state" => self.stopped = event["state"] == "stopped",
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        // While a log search is typed every key belongs to it.
        if self.open.is_some() && self.logs_shown && self.log.typing() {
            return self.log.key(key);
        }
        match key.code {
            KeyCode::Char(c @ '1'..='3') => self.select_tab(c as usize - '1' as usize, ctx),
            KeyCode::Char('s') => self.start_cluster(ctx),
            KeyCode::Char('S') => self.ask_stop(ctx),
            KeyCode::Char('X') => self.ask_delete_cluster(ctx),
            KeyCode::Char('r') => Self::list(ctx),
            _ if self.tab == CLUSTER => return self.cluster_key(key, ctx),
            _ if self.open.is_some() => return self.detail_key(key, ctx),
            KeyCode::Enter => self.open_page(),
            KeyCode::Char('L') if self.tab == PODS => {
                self.open_page();
                if self.open.is_some() {
                    self.logs_shown = true;
                    self.start_logs(ctx);
                }
            }
            KeyCode::Char('d') => self.ask_delete_pod(ctx),
            KeyCode::Char('p') => self.publish(ctx),
            KeyCode::Char('u') => self.copy_url(ctx),
            _ if self.tab == SERVICES => return self.services.key(key),
            _ => return self.pods.key(key),
        }
        true
    }

    fn on_mouse(&mut self, m: MouseEvent, ctx: &mut Ctx) {
        let click = m.kind == MouseEventKind::Down(MouseButton::Left);
        if let Some(&(_, tab)) = self.tab_spots.iter().find(|(r, _)| click && m.row == r.y && m.column >= r.x && m.column < r.right()) {
            return self.select_tab(tab, ctx);
        }
        if self.tab == CLUSTER {
            self.cluster_view.mouse(m);
        } else if self.open.is_some() {
            if self.logs_shown {
                self.log.mouse(m);
            } else {
                self.detail.mouse(m);
            }
        } else if self.tab == SERVICES {
            self.services.mouse(m);
        } else {
            self.pods.mouse(m);
        }
    }

    fn on_filter(&mut self, filter: &str) {
        self.pods.set_filter(filter);
        self.services.set_filter(filter);
    }

    fn on_confirm(&mut self, tag: &str, ctx: &mut Ctx) {
        match tag {
            "stop" | "deletecluster" => Self::k8s(ctx, tag, Value::Null),
            "delete" => {
                if let Some((ns, pod)) = self.deleting.take() {
                    Self::k8s(ctx, "delete", json!({"ns": ns, "pod": pod}));
                }
            }
            "unshare" => {
                for id in std::mem::take(&mut self.closing) {
                    ctx.send("unshare", json!({"id": id.to_string()}));
                }
            }
            "set" => {
                if let Some(value) = self.setting.take() {
                    Self::k8s(ctx, "set", value);
                }
            }
            "share" => {
                let Some(p) = self.publish.take() else { return };
                let mut value = json!({"ip": p.ip, "port": p.port, "label": p.name, "name": p.subdomain});
                if !p.auth.is_empty() {
                    value["auth"] = json!(p.auth);
                }
                ctx.send("k8sshare", json!({"name": format!("{} {}/{} :{}", p.kind, p.ns, p.name, p.port), "value": value}));
            }
            _ => {}
        }
    }

    fn on_prompt(&mut self, tag: &str, values: Vec<String>, ctx: &mut Ctx) {
        let value = |i: usize| values.get(i).map(|v| v.trim().to_owned()).unwrap_or_default();
        let typed = value(0);
        match tag {
            "publish" => {
                let Some(p) = &mut self.publish else { return };
                let (subdomain, auth) = (value(1).to_ascii_lowercase(), values.get(2).cloned().unwrap_or_default());
                let Some(&(port, behind)) = p.ports.iter().find(|x| x.0.to_string() == typed) else {
                    return ctx.toast(ToastKind::Error, "Pick one of the web ports the form names");
                };
                if !subdomain.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                    return ctx.toast(ToastKind::Error, "A name has letters, digits and -");
                }
                if !auth.is_empty() && !valid_passcode(&auth) {
                    return ctx.toast(ToastKind::Error, "A password after \"user:\" cannot be empty");
                }
                (p.port, p.subdomain, p.auth) = (port, subdomain, auth);
                let what = format!("{} {}/{}, port {port}", if p.kind == "service" { "Service" } else { "Pod" }, clean(&p.ns), clean(&p.name));
                let ports: Vec<u16> = [port, behind].iter().filter_map(|n| u16::try_from(*n).ok()).collect();
                let mut body = public_warning(&what, &ports, &p.image, !p.auth.is_empty());
                body.push("It stays public until you stop it, or quit this UI.".to_owned());
                ctx.confirm("share", "Make it public?", body);
            }
            "port" => match typed.parse::<u16>() {
                Ok(n) if n > 0 => self.set("port", json!(n), ctx),
                _ => ctx.toast(ToastKind::Error, "A port is a number from 1 to 65535"),
            },
            "tls" => {
                let names: Vec<&str> = typed.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
                self.set("tls_san", json!(names), ctx);
            }
            "version" => self.set("version", json!(if typed.is_empty() { "default" } else { typed.as_str() }), ctx),
            "args" => {
                let args: Vec<&str> = typed.split_whitespace().collect();
                self.set("k3s_args", json!(args), ctx);
            }
            _ => {}
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let inside = panel(area, buf, theme, "Kubernetes", focused);
        self.tab_spots.clear();
        if inside.width < 8 || inside.height < 5 {
            return;
        }
        let pad = Rect::new(inside.x + 1, inside.y, inside.width - 2, inside.height);
        if self.stopped {
            put(buf, pad.x, pad.y, pad.width, "The engine is not running, or this account cannot reach it.", theme.fg(Tone::Err), theme);
            return;
        }
        crate::tui::widgets::put_line(buf, pad.x, pad.y, pad.width, &self.summary(theme));
        self.tab_spots = tabs(Rect::new(pad.x, pad.y + 1, pad.width, 1), buf, theme, &TABS, self.tab, focused);
        let mut body = Rect::new(pad.x, pad.y + 2, pad.width, pad.height - 2);
        if self.tab == CLUSTER {
            let lines = self.cluster_lines(theme);
            return self.cluster_view.render(body, buf, &lines);
        }
        if self.open.is_some() {
            return self.render_page(body, buf, theme, focused);
        }
        // The full text is on the Cluster tab.
        if let Some(error) = self.errors().first() {
            put(buf, body.x, body.y, body.width, &format!("{error}  (3 shows it all)"), theme.fg(Tone::Err), theme);
            body = Rect::new(body.x, body.y + 1, body.width, body.height - 1);
        }
        let empty = self.empty_text();
        if self.tab == SERVICES {
            self.services.render(body, buf, theme, focused, &empty);
        } else {
            self.pods.render(body, buf, theme, focused, &empty);
        }
    }

    fn actions(&self) -> Vec<Action> {
        use KeyCode::Char as C;
        let mut all = Vec::new();
        if self.tab == CLUSTER {
            all.extend([
                Action::new("y", C('y'), "copy a kubectl command").hint(),
                Action::new("Y", C('Y'), "copy the ssh tunnel"),
                Action::new("l", C('l'), "LAN access on or off").hint(),
                Action::new("P", C('P'), "API port").hint(),
                Action::new("T", C('T'), "certificate names"),
                Action::new("V", C('V'), "k3s version"),
                Action::new("A", C('A'), "extra k3s arguments"),
            ]);
        } else if self.open.is_some() {
            if self.tab == PODS {
                all.push(Action::new("Tab", KeyCode::Tab, "info or logs").hint());
            }
            if self.logs_shown {
                all.extend([Action::new("c", C('c'), "next container").hint(), Action::new("P", C('P'), "previous run").hint(), Action::new("/", C('/'), "search"), Action::new("y", C('y'), "copy the log")]);
            }
            all.push(Action::new("Esc", KeyCode::Esc, "back").hint());
        } else {
            all.push(Action::new("Enter", KeyCode::Enter, "details").hint());
            if self.tab == PODS {
                all.push(Action::new("L", C('L'), "logs").hint());
            }
        }
        if self.tab != CLUSTER {
            all.push(Action::new("p", C('p'), "share or stop sharing").hint());
            all.push(Action::new("u", C('u'), "copy the public address"));
            if self.tab == PODS {
                all.push(Action::new("d", C('d'), "delete the pod").hint());
            }
        }
        all.push(if self.running() { Action::new("S", C('S'), "stop the cluster").hint() } else { Action::new("s", C('s'), "start the cluster").hint() });
        all.extend([
            Action::new("X", C('X'), "delete the cluster"),
            Action::new("1", C('1'), "pods"),
            Action::new("2", C('2'), "services"),
            Action::new("3", C('3'), "cluster and settings").hint(),
            Action::new("r", C('r'), "read again"),
        ]);
        all
    }

    fn count(&self) -> Option<usize> {
        self.running().then(|| array(self.field("pods")).len())
    }
}

#[cfg(test)]
#[path = "kubernetes_tests.rs"]
mod tests;
