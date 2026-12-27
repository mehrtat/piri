//! Run an image: asks first what its start script needs (`needs`), then a
//! form. With nothing but variables it is the window's own Run (`run`); with a
//! name, ports, volumes, a command or a restart policy the container is
//! created and started over the engine's API, which `run` cannot carry.

use serde_json::{Map, Value, json};

use super::*;

/// A variable the image says it will not start without.
#[derive(Debug, Clone, Default)]
struct Need {
    name: String,
    /// Any of these does as well.
    others: Vec<String>,
    why: String,
}

#[derive(Debug, Default)]
pub(super) struct RunForm {
    /// As the engine takes it.
    image: String,
    /// Waiting for the `needs` answer.
    asking: bool,
    needs: Vec<Need>,
    /// The last values sent, to open the form on again.
    values: Vec<String>,
}

/// The fields around the needed variables.
const NAME: usize = 0;
const PORTS: usize = 1;
const VOLUMES: usize = 2;
const NEEDS: usize = 3;

/// The words of a line as a shell splits it: quotes hold spaces together.
pub(in crate::tui::screens) fn words(line: &str) -> Result<Vec<String>, String> {
    let (mut out, mut word, mut quote, mut some) = (Vec::new(), String::new(), None, false);
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"') | None, '\\') => {
                word.push(chars.next().ok_or("a \\ at the end")?);
                some = true;
            }
            (Some(_), c) => word.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                some = true;
            }
            (None, c) if c.is_whitespace() => {
                if some {
                    out.push(std::mem::take(&mut word));
                    some = false;
                }
            }
            (None, c) => {
                word.push(c);
                some = true;
            }
        }
    }
    if quote.is_some() {
        return Err("a quote is not closed".to_owned());
    }
    if some {
        out.push(word);
    }
    Ok(out)
}

/// The create body's PortBindings and ExposedPorts.
type Ports = (Map<String, Value>, Map<String, Value>);

/// `[ip:][host:]container[/proto]`, comma or space separated.
fn ports(line: &str) -> Result<Ports, String> {
    let (mut bindings, mut exposed) = (Map::new(), Map::new());
    for one in line.split([',', ' ']).filter(|s| !s.is_empty()) {
        let wrong = || format!("Not a port: {one} (write host:container, such as 8080:80)");
        let (mapping, proto) = one.split_once('/').unwrap_or((one, "tcp"));
        if !matches!(proto, "tcp" | "udp" | "sctp") {
            return Err(wrong());
        }
        let (rest, inside) = mapping.rsplit_once(':').unwrap_or(("", mapping));
        let (ip, outside) = rest.rsplit_once(':').unwrap_or(("", rest));
        let port = |s: &str| s.parse::<u16>().ok().filter(|p| *p > 0);
        if port(inside).is_none() || (!outside.is_empty() && port(outside).is_none()) {
            return Err(wrong());
        }
        let ip = ip.trim_start_matches('[').trim_end_matches(']');
        if !ip.is_empty() && ip.parse::<std::net::IpAddr>().is_err() {
            return Err(wrong());
        }
        let key = format!("{inside}/{proto}");
        exposed.insert(key.clone(), json!({}));
        let list = bindings.entry(key).or_insert_with(|| json!([]));
        if let Some(list) = list.as_array_mut() {
            list.push(json!({"HostIp": ip, "HostPort": outside}));
        }
    }
    Ok((bindings, exposed))
}

/// `source:/path[:ro]`, comma separated.
fn binds(line: &str) -> Result<Vec<String>, String> {
    line.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|one| {
            let parts: Vec<&str> = one.split(':').collect();
            if (2..=3).contains(&parts.len()) && !parts[0].is_empty() && parts[1].starts_with('/') {
                Ok(one.to_owned())
            } else {
                Err(format!("Not a volume: {one} (write name:/path or /host/dir:/path:ro)"))
            }
        })
        .collect()
}

fn restart(line: &str) -> Result<Value, String> {
    let (name, retries) = line.split_once(':').unwrap_or((line, ""));
    let retries = if retries.is_empty() { Ok(0) } else { retries.parse::<u32>() };
    match (name, retries) {
        ("" | "no", Ok(0)) => Ok(json!({"Name": "no"})),
        ("always" | "unless-stopped", Ok(0)) => Ok(json!({"Name": name})),
        ("on-failure", Ok(n)) => Ok(json!({"Name": name, "MaximumRetryCount": n})),
        _ => Err("Restart is no, always, unless-stopped or on-failure[:times]".to_owned()),
    }
}

/// What the filled form asks for.
#[derive(Debug, PartialEq)]
enum Asked {
    /// The window's Run: the image with these variables.
    Plain(Vec<String>),
    Create { name: String, body: Value },
}

impl RunForm {
    fn fields(&self) -> Vec<Field> {
        let value = |i: usize, or: &str| self.values.get(i).map_or_else(|| or.to_owned(), Clone::clone);
        let mut fields = vec![
            Field::new("Name (empty: made up)", value(NAME, "")),
            Field::new("Ports host:container, comma separated (empty: the image's own)", value(PORTS, "")),
            Field::new("Volumes name:/path[:ro], comma separated", value(VOLUMES, "")),
        ];
        for (i, need) in self.needs.iter().enumerate() {
            let or = if need.others.is_empty() { String::new() } else { format!(" (or {})", need.others.join(", ")) };
            let label = format!("{}{or}: {}", need.name, need.why);
            let hidden = secret(&need.name, "");
            fields.push(Field { label, value: value(NEEDS + i, ""), secret: hidden });
        }
        let after = NEEDS + self.needs.len();
        fields.push(Field::new("Environment NAME=value (quote spaces)", value(after, "")));
        fields.push(Field::new("Command (empty: the image's)", value(after + 1, "")));
        fields.push(Field::new("Restart: no, always, unless-stopped, on-failure", value(after + 2, "no")));
        fields
    }

    fn read(&self, values: &[String]) -> Result<Asked, String> {
        let value = |i: usize| values.get(i).map_or("", |v| v.trim());
        let after = NEEDS + self.needs.len();
        let mut env = words(value(after))?;
        if let Some(wrong) = env.iter().find(|e| e.split_once('=').is_none_or(|(n, _)| n.is_empty())) {
            return Err(format!("Not a variable: {wrong} (write NAME=value)"));
        }
        let given = |env: &[String], name: &str| env.iter().any(|e| e.split_once('=').is_some_and(|(n, _)| n == name));
        for (i, need) in self.needs.iter().enumerate() {
            let v = values.get(NEEDS + i).map_or("", String::as_str);
            if !v.is_empty() {
                env.push(format!("{}={v}", need.name));
            }
        }
        if let Some(missing) = self.needs.iter().find(|n| !given(&env, &n.name) && !n.others.iter().any(|o| given(&env, o))) {
            return Err(format!("{} is needed: {}", missing.name, missing.why));
        }
        let name = value(NAME).to_owned();
        if !name.is_empty() && !(name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))) {
            return Err("A name is letters, digits, dots, dashes and underscores".to_owned());
        }
        let (bindings, exposed) = ports(value(PORTS))?;
        let volumes = binds(value(VOLUMES))?;
        let command = words(value(after + 1))?;
        let policy = restart(value(after + 2))?;
        if name.is_empty() && bindings.is_empty() && volumes.is_empty() && command.is_empty() && policy["Name"] == "no" {
            return Ok(Asked::Plain(env));
        }
        let mut body = json!({
            "Image": self.image, "Env": env, "Tty": true, "OpenStdin": true,
            "HostConfig": {"Binds": volumes, "RestartPolicy": policy, "PublishAllPorts": bindings.is_empty(), "PortBindings": bindings},
        });
        if !exposed.is_empty() {
            body["ExposedPorts"] = exposed.into();
        }
        if !command.is_empty() {
            body["Cmd"] = command.into();
        }
        Ok(Asked::Create { name, body })
    }
}

impl Images {
    pub(super) fn ask_run(&mut self, ctx: &mut Ctx) {
        let Some(e) = self.current() else { return };
        let image = e.reference.clone();
        ctx.toast(ToastKind::Info, format!("Checking what {} needs…", clean(&image)));
        ctx.send("needs", json!({"name": image}));
        // What was typed for this image before is offered again.
        let values = self.run.take().filter(|r| r.image == image).map(|r| r.values).unwrap_or_default();
        self.run = Some(RunForm { image, asking: true, values, ..RunForm::default() });
    }

    pub(super) fn needs_event(&mut self, event: &Value, ctx: &mut Ctx) {
        let Some(run) = self.run.as_mut().filter(|r| r.asking && event["image"] == r.image.as_str()) else { return };
        run.asking = false;
        run.needs = event["vars"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| Need {
                name: text_of(&v["name"]),
                others: ["alts", "instead"].iter().flat_map(|k| v[*k].as_array().into_iter().flatten()).map(text_of).collect(),
                why: text_of(&v["why"]),
            })
            .filter(|n| !n.name.is_empty())
            .collect();
        ctx.prompt("run", format!("Run {}", clean(&run.image)), run.fields());
    }

    pub(super) fn run_form(&mut self, values: Vec<String>, ctx: &mut Ctx) {
        let Some(run) = &mut self.run else { return };
        run.values = values;
        match run.read(&run.values) {
            Err(why) => {
                ctx.toast(ToastKind::Error, why);
                ctx.prompt("run", format!("Run {}", clean(&run.image)), run.fields());
            }
            Ok(Asked::Plain(env)) => {
                ctx.send("run", json!({"name": run.image, "value": env}));
                self.run = None;
            }
            Ok(Asked::Create { name, body }) => {
                let query = if name.is_empty() { String::new() } else { format!("?name={}", encode(&name)) };
                ctx.api("POST", format!("/containers/create{query}"), Some(body), format!("images:create:{}", run.image));
            }
        }
    }

    /// Created, then started; one that will not start is removed again, as the
    /// window does, so the form can be sent once more.
    pub(super) fn run_answer(&mut self, kind: &str, rest: &str, event: &Value, ctx: &mut Ctx) {
        let ok = event["ok"] == true;
        match kind {
            "create" if ok => {
                if let Some(id) = event["body"]["Id"].as_str() {
                    ctx.api("POST", format!("/containers/{}/start", encode(id)), None, format!("images:start:{id}"));
                }
            }
            "start" if ok => {
                ctx.toast(ToastKind::Ok, "Started. It is on the Containers screen.");
                ctx.send("refresh", Value::Null);
                self.run = None;
            }
            "start" => {
                ctx.api("DELETE", format!("/containers/{}?force=1", encode(rest)), None, "images:undo");
                ctx.toast(ToastKind::Info, "It did not start, so it was removed again. R brings the form back.");
            }
            "undo" => ctx.send("refresh", Value::Null),
            _ => {}
        }
    }
}
