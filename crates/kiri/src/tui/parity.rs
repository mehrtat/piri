//! Every command the window's page sends, and where the terminal UI does it.
//! A command upstream adds turns the test red until it is placed here.

/// Where a command of the page lives in the terminal UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Home {
    /// The screen (by id) that is to send it.
    Screen(&'static str),
    /// The frame around the screens does it (app.rs, the main loop).
    App,
    /// Means nothing on a Linux server over SSH.
    NotOnServer(&'static str),
}

use Home::{App, NotOnServer, Screen};

const WINDOW: &str = "about the desktop window itself";
const VM: &str = "Linux runs containers on the host: there is no VM";
const MAC: &str = "the Mac's and Windows' own feature";
const DESKTOP: &str = "needs a desktop; the terminal UI shows the address or path instead";

pub const COMMANDS: &[(&str, Home)] = &[
    ("ready", App),
    ("refresh", App),
    ("copy", App),
    // containers
    ("container", Screen("containers")),
    ("inspect", Screen("containers")),
    ("logs", Screen("containers")),
    ("logsstop", Screen("containers")),
    ("lastlogs", Screen("containers")),
    ("stats", Screen("containers")),
    ("statsstop", Screen("containers")),
    ("exec", Screen("containers")),
    ("term", Screen("containers")),
    ("files", Screen("containers")),
    ("preview", Screen("containers")),
    ("download", Screen("containers")),
    ("ports", Screen("containers")),
    ("env", Screen("containers")),
    ("listening", Screen("containers")),
    ("reveal", NotOnServer(DESKTOP)),
    ("terminal", NotOnServer("opens a desktop terminal app: the terminal UI has its own shell")),
    // images
    ("pull", Screen("images")),
    ("cancelpull", Screen("images")),
    ("hubsearch", Screen("images")),
    ("hubtags", Screen("images")),
    ("rmi", Screen("images")),
    ("run", Screen("images")),
    ("needs", Screen("images")),
    ("imagelayers", Screen("images")),
    ("scan", Screen("images")),
    ("scanhistory", Screen("images")),
    ("scanopen", Screen("images")),
    ("savesbom", Screen("images")),
    ("advisory", Screen("images")),
    // volumes, networks
    ("rmvol", Screen("volumes")),
    ("volumesizes", Screen("volumes")),
    ("rmnet", Screen("networks")),
    // compose
    ("composeaction", Screen("compose")),
    ("composeapply", Screen("compose")),
    ("composecancel", Screen("compose")),
    ("composefile", Screen("compose")),
    ("composeforget", Screen("compose")),
    ("composelogs", Screen("compose")),
    ("composeopen", Screen("compose")),
    ("composeplan", Screen("compose")),
    ("composeprojects", Screen("compose")),
    ("composerestore", Screen("compose")),
    ("composevars", Screen("compose")),
    // builds
    ("builds", Screen("builds")),
    ("build", Screen("builds")),
    ("buildlayers", Screen("builds")),
    ("rmbuild", Screen("builds")),
    ("buildprune", Screen("builds")),
    // kubernetes
    ("k8s", Screen("kubernetes")),
    ("k8sshare", Screen("kubernetes")),
    // share
    ("share", Screen("share")),
    ("shares", Screen("share")),
    ("unshare", Screen("share")),
    ("sharebrowse", Screen("share")),
    ("sharecancel", Screen("share")),
    ("sharelock", Screen("share")),
    ("sharelogin", Screen("share")),
    ("sharelogout", Screen("share")),
    ("shareopen", Screen("share")),
    ("sharestop", Screen("share")),
    ("sharetraffic", Screen("share")),
    ("sharetunnels", Screen("share")),
    ("shareusage", Screen("share")),
    // plugins, gpu
    ("plugin", Screen("plugins")),
    ("gpu", Screen("gpu")),
    ("setgpu", Screen("gpu")),
    ("gputest", Screen("gpu")),
    ("gpudetect", Screen("gpu")),
    // registries
    ("logins", Screen("registries")),
    ("login", Screen("registries")),
    ("logout", Screen("registries")),
    ("weblogin", Screen("registries")),
    ("webloginopen", Screen("registries")),
    ("webloginmfa", Screen("registries")),
    ("webloginsso", Screen("registries")),
    ("weblogincancel", Screen("registries")),
    ("awsprofiles", Screen("registries")),
    ("ssodiscover", Screen("registries")),
    ("registryconfig", Screen("registries")),
    ("setregistryconfig", Screen("registries")),
    // settings
    ("setpref", Screen("settings")),
    ("proxy", Screen("settings")),
    ("setproxy", Screen("settings")),
    ("routerports", Screen("settings")),
    ("setrouterports", Screen("settings")),
    ("domains", Screen("settings")),
    ("https", Screen("settings")),
    ("about", Screen("settings")),
    ("usecontext", Screen("settings")),
    ("dockersock", Screen("settings")),
    ("buildwith", Screen("settings")),
    ("buildersettings", Screen("settings")),
    ("setbuildersettings", Screen("settings")),
    ("nativebuild", Screen("settings")),
    // mcp
    ("mcp", Screen("mcp")),
    ("setmcp", Screen("mcp")),
    ("mcpclients", Screen("mcp")),
    ("mcpconnect", Screen("mcp")),
    ("resetmcptoken", Screen("mcp")),
    // storage
    ("storage", Screen("storage")),
    ("storagecheck", Screen("storage")),
    ("storagemove", Screen("storage")),
    ("storagepick", Screen("storage")),
    ("storagereclaim", Screen("storage")),
    ("storageremoveold", Screen("storage")),
    ("storagereset", Screen("storage")),
    ("storageretry", Screen("storage")),
    ("storageprune", Screen("storage")),
    ("diskusage", Screen("storage")),
    // diagnostics
    ("diaglogs", Screen("diagnostics")),
    ("diagcrashes", Screen("diagnostics")),
    ("diagsend", Screen("diagnostics")),
    ("diagsendcrash", Screen("diagnostics")),
    ("diagreport", Screen("diagnostics")),
    // setup: the engine itself
    ("start", Screen("setup")),
    ("stop", Screen("setup")),
    ("restartengine", Screen("setup")),
    ("toolsretry", Screen("setup")),
    ("onbfix", Screen("setup")),
    ("onbskip", Screen("setup")),
    ("onbopen", Screen("setup")),
    ("onblogout", Screen("setup")),
    ("onbrestart", Screen("setup")),
    // what Docker has here
    ("import", Screen("import")),
    ("importsources", Screen("import")),
    ("inventory", Screen("import")),
    // updates
    ("updatecheck", Screen("updates")),
    ("updatedownload", Screen("updates")),
    ("updatecancel", Screen("updates")),
    ("updaterestart", Screen("updates")),
    ("updatenotes", Screen("updates")),
    ("forgecheck", Screen("updates")),
    ("forgeupdate", Screen("updates")),
    // not on a server
    ("closewindow", NotOnServer(WINDOW)),
    ("drag", NotOnServer(WINDOW)),
    ("zoom", NotOnServer(WINDOW)),
    ("fonts", NotOnServer(WINDOW)),
    ("langwords", NotOnServer("the terminal UI is in English: terminals do not lay out right-to-left text")),
    ("usage", NotOnServer("the window's own memory and CPU")),
    ("star", NotOnServer("the window's ask for a GitHub star")),
    ("shellpath", NotOnServer("the window's built-in terminal")),
    ("setshellpath", NotOnServer("the window's built-in terminal")),
    ("open", NotOnServer(DESKTOP)),
    ("diagfolder", NotOnServer(DESKTOP)),
    ("uninstall", NotOnServer("the package manager removes Piri")),
    ("resources", NotOnServer(VM)),
    ("setresources", NotOnServer(VM)),
    ("restartvm", NotOnServer(VM)),
    ("vmnet", NotOnServer(VM)),
    ("setvmnet", NotOnServer(VM)),
    ("usb", NotOnServer(VM)),
    ("usbattach", NotOnServer(VM)),
    ("usbdetach", NotOnServer(VM)),
    ("usbinstall", NotOnServer(VM)),
    ("takesocket", NotOnServer(MAC)),
];

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    fn name_char(c: char) -> bool {
        c.is_ascii_alphanumeric() || c == '_' || c == '-'
    }

    /// The command names of the page's `send(...)` calls: the string given, or
    /// both of a `a ? "x" : "y"`.
    fn sent(page: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        for (at, _) in page.match_indices("send(") {
            // `ws.send(`, `resend(`: something else's.
            if page[..at].chars().next_back().is_some_and(|c| name_char(c) || c == '.') {
                continue;
            }
            let rest = &page[at + 5..];
            // The first argument: up to the `,` or `)` that is not nested.
            let mut depth = 0usize;
            let mut quote = None;
            let end = rest
                .char_indices()
                .find(|&(_, c)| {
                    if let Some(q) = quote {
                        if c == q {
                            quote = None;
                        }
                        return false;
                    }
                    match c {
                        '"' | '\'' => quote = Some(c),
                        '(' | '{' | '[' => depth += 1,
                        ')' | '}' | ']' if depth > 0 => depth -= 1,
                        ',' | ')' if depth == 0 => return true,
                        _ => {}
                    }
                    false
                })
                .map_or(0, |(i, _)| i);
            let mut argument = rest[..end].trim();
            if let Some((_, choices)) = argument.split_once('?') {
                argument = choices;
            } else if !argument.starts_with(['"', '\'']) {
                continue;
            }
            for (i, part) in argument.split(['"', '\'']).enumerate() {
                if i % 2 == 1 && !part.is_empty() && part.chars().all(name_char) {
                    found.insert(part.to_owned());
                }
            }
        }
        found
    }

    #[test]
    fn the_names_are_read_out_of_the_page() {
        let page = r#"send("a"); send('b-c', {x: 1}); ws.send("no"); resend("no"); send(k === "s" ? "d" : "e", {}); send(action);"#;
        assert_eq!(sent(page).into_iter().collect::<Vec<_>>(), ["a", "b-c", "d", "e"]);
    }

    #[test]
    fn every_command_of_the_page_has_a_place() {
        let page = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui/index.html")).unwrap();
        let sent = sent(&page);
        assert!(sent.len() > 140, "only {} commands read: has the page's send() changed?", sent.len());
        let placed: BTreeMap<&str, Home> = COMMANDS.iter().copied().collect();
        assert_eq!(placed.len(), COMMANDS.len(), "a command is listed twice");
        let missing: Vec<&String> = sent.iter().filter(|c| !placed.contains_key(c.as_str())).collect();
        assert!(missing.is_empty(), "add these to tui/parity.rs, with the screen that does them or why not: {missing:?}");
    }

    #[test]
    fn every_place_is_a_screen_that_exists() {
        let screens: Vec<&str> = crate::tui::screens::registry().iter().map(|(_, s)| s.id()).collect();
        for (command, home) in COMMANDS {
            match home {
                Screen(id) => assert!(screens.contains(id), "{command}: no screen {id}"),
                NotOnServer(why) => assert!(!why.is_empty()),
                App => {}
            }
        }
        assert_eq!(screens.iter().collect::<BTreeSet<_>>().len(), screens.len(), "two screens share an id");
    }
}
