//! The frame around the screens: header, sidebar, status bar, toasts, the
//! dialogs, the command palette and the filter; and where events and keys go.

use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::Style;
use serde_json::Value;

use super::ctx::{Ctx, External, Field, Output, Request, ToastKind};
use super::screens::{Menu, Screen};
use super::text::{self, bytes};
use super::theme::{Theme, Tone};
use super::widgets::{self, TextView, panel, put};

const SIDEBAR: u16 = 17;
/// Below this width the sidebar gives its room to the screen.
const SIDEBAR_FROM: u16 = 60;
const TOASTS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Sidebar,
    Content,
}

struct Entry {
    group: &'static str,
    screen: Box<dyn Screen>,
}

enum Modal {
    Confirm { from: usize, tag: String, title: String, body: Vec<String> },
    /// `was` is what the fields held at first; `leaving` is after an Esc that
    /// would lose what was typed since.
    Prompt { from: usize, tag: String, title: String, fields: Vec<Field>, at: usize, cursor: usize, was: Vec<String>, leaving: bool },
    Palette { query: String, at: usize },
    Help(TextView),
    /// What can be done with a row of screen `from`.
    Menu { from: usize, menu: Menu, at: usize },
    /// `q`: what ends with this UI, and that it takes a yes.
    Quit { title: String, body: Vec<String> },
}

/// What a palette line does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Deed {
    Key(KeyCode),
    Open(usize),
    Refresh,
    Help,
    Quit,
}

/// The engine as the header shows it.
#[derive(Debug, Default)]
struct Header {
    state: String,
    error: String,
    version: String,
    host: String,
    running: Option<u64>,
    used_mib: u64,
    ceiling_mib: u64,
    /// The context the docker command uses, when it is not Piri's.
    docker: String,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App").field("screen", &self.current_id()).finish_non_exhaustive()
    }
}

pub struct App {
    pub theme: Theme,
    entries: Vec<Entry>,
    current: usize,
    pub focus: Focus,
    header: Header,
    toasts: Vec<(ToastKind, String, Instant)>,
    modal: Option<Modal>,
    /// The filter of the screen shown, and whether it is being typed.
    filter: String,
    filtering: bool,
    output: Vec<Output>,
    /// Set once the person has done anything: nothing moves them after that.
    touched: bool,
    sidebar_spots: Vec<(u16, usize)>,
    /// A menu's lines, or a question's yes (0) and no (1), as last drawn.
    modal_spots: Vec<(Rect, usize)>,
    /// The click on a menu line that opened the dialog on screen.
    clicked: Option<(u16, u16)>,
    content: Rect,
    /// Where the message of another screen was drawn, and whose it is.
    banner: Option<(Rect, usize)>,
    now: Instant,
}

impl App {
    pub fn new(theme: Theme, screens: Vec<(&'static str, Box<dyn Screen>)>, host: String) -> App {
        App {
            theme,
            entries: screens.into_iter().map(|(group, screen)| Entry { group, screen }).collect(),
            current: 0,
            focus: Focus::Content,
            header: Header { host: text::clean(&host), ..Header::default() },
            toasts: Vec::new(),
            modal: None,
            filter: String::new(),
            filtering: false,
            output: Vec::new(),
            touched: false,
            sidebar_spots: Vec::new(),
            modal_spots: Vec::new(),
            clicked: None,
            content: Rect::default(),
            banner: None,
            now: Instant::now(),
        }
    }

    /// What the page does when it has loaded.
    pub fn start(&mut self) {
        let mut ctx = Ctx { theme: self.theme, ..Ctx::default() };
        ctx.send("ready", Value::Null);
        self.entries[self.current].screen.enter(&mut ctx);
        self.apply(self.current, ctx);
    }

    /// What the main loop has to do since it last asked.
    pub fn take_output(&mut self) -> Vec<Output> {
        std::mem::take(&mut self.output)
    }

    pub fn current_id(&self) -> &'static str {
        self.entries[self.current].screen.id()
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.screen.id() == id)
    }

    /// Runs a hook of screen `i` and takes what it asked for.
    fn with(&mut self, i: usize, hook: impl FnOnce(&mut dyn Screen, &mut Ctx)) {
        let mut ctx = Ctx { theme: self.theme, ..Ctx::default() };
        hook(self.entries[i].screen.as_mut(), &mut ctx);
        self.apply(i, ctx);
    }

    fn apply(&mut self, from: usize, ctx: Ctx) {
        let id = self.entries[from].screen.id();
        for mut out in ctx.output {
            if let Output::External(External::Edit { screen, .. }) = &mut out {
                *screen = id;
            }
            self.output.push(out);
        }
        for request in ctx.requests {
            match request {
                // A dialog never replaces one already open: a "y" meant for
                // the one on screen must not answer another.
                Request::Confirm { tag, title, body } if self.modal.is_none() => self.modal = Some(Modal::Confirm { from, tag, title, body }),
                Request::Prompt { tag, title, fields } if self.modal.is_none() && !fields.is_empty() => {
                    let cursor = fields[0].value.chars().count();
                    let was = fields.iter().map(|f| f.value.clone()).collect();
                    self.modal = Some(Modal::Prompt { from, tag, title, fields, at: 0, cursor, was, leaving: false });
                }
                Request::Confirm { title, .. } | Request::Prompt { title, .. } => self.toast(ToastKind::Info, &format!("{title}: another dialog was open. Ask again.")),
                Request::Open(to) => {
                    if let Some(i) = self.index_of(to) {
                        self.show(i);
                        self.focus = Focus::Content;
                    }
                }
                Request::Toast(kind, text) => self.toast(kind, &text),
            }
        }
    }

    /// Puts `text` on the person's clipboard.
    pub fn copy(&mut self, text: String) {
        self.output.push(Output::Copy(text));
        self.toast(ToastKind::Info, "Copied (your terminal must allow OSC 52)");
    }

    pub fn toast(&mut self, kind: ToastKind, message: &str) {
        let life = if kind == ToastKind::Error { Duration::from_secs(10) } else { Duration::from_secs(4) };
        let message = text::clean(message);
        self.toasts.retain(|t| t.1 != message);
        self.toasts.push((kind, message, self.now + life));
        let extra = self.toasts.len().saturating_sub(TOASTS);
        self.toasts.drain(..extra);
    }

    /// Screen `i` comes forward; the one before stops its streams.
    pub fn show(&mut self, i: usize) {
        if i == self.current || i >= self.entries.len() {
            return;
        }
        let old = self.current;
        if !self.filter.is_empty() || self.filtering {
            self.filter.clear();
            self.filtering = false;
            self.entries[old].screen.on_filter("");
        }
        self.with(old, |s, ctx| s.leave(ctx));
        self.current = i;
        self.with(i, |s, ctx| s.enter(ctx));
    }

    /// One event of the backend (`{"type": ...}`) or of the UI's workers.
    pub fn event(&mut self, event: Value) {
        let kind = event["type"].as_str().unwrap_or("").to_owned();
        match kind.as_str() {
            "notice" => {
                let tone = match event["kind"].as_str() {
                    Some("error") => ToastKind::Error,
                    Some("ok") => ToastKind::Ok,
                    _ => ToastKind::Info,
                };
                self.toast(tone, event["text"].as_str().unwrap_or(""));
            }
            "state" => {
                let state = event["state"].as_str().unwrap_or("");
                if let Some(e) = event["error"].as_str() {
                    self.header.error = text::clean(e);
                } else if state != "stopped" {
                    self.header.error.clear();
                }
                self.header.state = text::clean(state);
                // The engine does not answer: say so where it can be fixed.
                if !self.touched && state == "stopped" && event["error"].is_string() {
                    self.show_setup();
                }
            }
            "onboarding" if !self.touched && event["ready"] != true => self.show_setup(),
            "vm" => {
                let n = |k: &str| event[k].as_u64().unwrap_or(0);
                self.header.running = event["running"].as_u64();
                self.header.used_mib = n("used_mib");
                self.header.ceiling_mib = n("ceiling_mib");
            }
            "about" => {
                let version = event["engine"].as_str().or_else(|| event["app"].as_str()).unwrap_or("");
                self.header.version = text::clean(version);
            }
            "status" => {
                let (context, ours) = (event["context"].as_str().unwrap_or(""), event["ours"].as_str().unwrap_or(""));
                self.header.docker = if context == ours { String::new() } else { text::clean(context) };
            }
            "tui-api" if event["ok"] != true => {
                let why = event["error"].as_str().unwrap_or("the engine refused");
                self.toast(ToastKind::Error, why);
            }
            _ => {}
        }
        for i in 0..self.entries.len() {
            self.with(i, |s, ctx| s.on_event(&kind, &event, ctx));
        }
        if !self.touched && self.modal.is_none() {
            self.make_offer();
        }
    }

    /// The question of a screen that has one for who has just arrived.
    fn make_offer(&mut self) {
        let shown = self.current;
        for i in (0..self.entries.len()).filter(|i| *i != shown) {
            let mut offer = None;
            self.with(i, |s, ctx| offer = s.offer(ctx));
            if let Some((title, body)) = offer {
                self.modal = Some(Modal::Confirm { from: i, tag: "offer".to_owned(), title, body });
                return;
            }
        }
    }

    /// The message of the first screen that has one, unless it is the one
    /// shown, or Setup has worse to say.
    fn message(&self) -> Option<(String, usize)> {
        if self.current_id() == "setup" {
            return None;
        }
        self.entries.iter().enumerate().find_map(|(i, e)| Some((e.screen.banner()?, i))).filter(|(_, i)| *i != self.current)
    }

    fn show_setup(&mut self) {
        if let Some(i) = self.index_of("setup") {
            self.show(i);
        }
    }

    /// The text `$EDITOR` left, for the screen that asked.
    pub fn edited(&mut self, screen: &str, tag: &str, text: String) {
        if let Some(i) = self.index_of(screen) {
            self.with(i, |s, ctx| s.on_edited(tag, text, ctx));
        }
    }

    /// Once a second.
    pub fn tick(&mut self, now: Instant) {
        self.now = now;
        self.toasts.retain(|t| t.2 > now);
        self.with(self.current, |s, ctx| s.tick(ctx));
    }

    fn quit(&mut self) {
        self.output.push(Output::Quit);
    }

    /// Always asks: `q` is one slip away from the keys that move and act.
    fn ask_quit(&mut self) {
        let mut body: Vec<String> = self.entries.iter().filter_map(|e| e.screen.on_quit()).collect();
        body.push("The containers are left as they are.".to_owned());
        self.modal = Some(Modal::Quit { title: "Quit?".to_owned(), body });
    }

    pub fn key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        self.touched = true;
        self.clicked = None;
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return self.quit();
        }
        if self.modal.is_some() {
            return self.modal_key(key);
        }
        if self.filtering {
            return self.filter_key(key);
        }
        if self.focus == Focus::Content && key.code == KeyCode::Enter && self.open_menu(None) {
            return;
        }
        if self.focus == Focus::Content {
            let mut used = false;
            self.with(self.current, |s, ctx| used = s.on_key(key, ctx));
            if used {
                return;
            }
        }
        self.global_key(key);
    }

    fn global_key(&mut self, key: KeyEvent) {
        let n = self.entries.len();
        let next = (self.current + 1) % n;
        let previous = (self.current + n - 1) % n;
        let in_sidebar = self.focus == Focus::Sidebar;
        match key.code {
            KeyCode::Char('q') => self.ask_quit(),
            KeyCode::Char('?') => self.modal = Some(Modal::Help(TextView::default())),
            KeyCode::Char(':') => self.modal = Some(Modal::Palette { query: String::new(), at: 0 }),
            KeyCode::Char('/') => {
                self.focus = Focus::Content;
                self.filtering = true;
            }
            KeyCode::Char(']') => self.show(next),
            KeyCode::Char('[') => self.show(previous),
            KeyCode::F(5) => self.refresh(),
            KeyCode::Char('M') => {
                let to = self.message().map(|(_, i)| i).or_else(|| self.index_of("import"));
                if let Some(i) = to {
                    self.show(i);
                    self.focus = Focus::Content;
                }
            }
            KeyCode::Tab => self.focus = if in_sidebar { Focus::Content } else { Focus::Sidebar },
            KeyCode::Down | KeyCode::Char('j') if in_sidebar => self.show(next),
            KeyCode::Up | KeyCode::Char('k') if in_sidebar => self.show(previous),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') if in_sidebar => self.focus = Focus::Content,
            KeyCode::Esc if !in_sidebar && !self.filter.is_empty() => {
                self.filter.clear();
                self.entries[self.current].screen.on_filter("");
            }
            KeyCode::Esc | KeyCode::Left | KeyCode::Char('h') if !in_sidebar => self.focus = Focus::Sidebar,
            _ => {}
        }
    }

    fn refresh(&mut self) {
        let mut ctx = Ctx { theme: self.theme, ..Ctx::default() };
        ctx.send("refresh", Value::Null);
        self.apply(self.current, ctx);
    }

    fn filter_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.filtering = false;
                self.filter.clear();
            }
            KeyCode::Enter => self.filtering = false,
            KeyCode::Backspace => {
                self.filter.pop();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => self.filter.push(c),
            // Moving still moves the list while typing.
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                self.with(self.current, |s, ctx| {
                    s.on_key(key, ctx);
                });
                return;
            }
            _ => return,
        }
        let filter = self.filter.clone();
        self.entries[self.current].screen.on_filter(&filter);
    }

    pub fn paste(&mut self, pasted: &str) {
        self.touched = true;
        let line = pasted.replace(['\r', '\n'], "");
        match &mut self.modal {
            Some(Modal::Prompt { fields, at, cursor, .. }) => {
                for c in line.chars().filter(|c| !text::dangerous(*c)) {
                    insert(&mut fields[*at].value, *cursor, c);
                    *cursor += 1;
                }
            }
            Some(Modal::Palette { query, .. }) => query.push_str(&line),
            Some(_) => {}
            None if self.filtering => {
                self.filter.push_str(&line);
                let filter = self.filter.clone();
                self.entries[self.current].screen.on_filter(&filter);
            }
            None if self.focus == Focus::Content => self.with(self.current, |s, ctx| s.on_paste(pasted, ctx)),
            None => {}
        }
    }

    pub fn mouse(&mut self, m: MouseEvent) {
        let click = m.kind == MouseEventKind::Down(MouseButton::Left);
        if self.modal.is_some() {
            return self.modal_mouse(m);
        }
        // Letting go of the button after a menu line would undo what it did.
        if matches!(m.kind, MouseEventKind::Up(_) | MouseEventKind::Drag(_) | MouseEventKind::Moved) {
            return;
        }
        let menu = m.kind == MouseEventKind::Down(MouseButton::Right);
        if click || menu {
            self.touched = true;
        }
        let inside = |r: Rect| m.column >= r.x && m.column < r.right() && m.row >= r.y && m.row < r.bottom();
        if let Some((_, i)) = self.banner.filter(|(r, _)| inside(*r)) {
            if click {
                self.show(i);
                self.focus = Focus::Content;
            }
            return;
        }
        if inside(self.content) {
            if click || menu {
                self.focus = Focus::Content;
                self.filtering = false;
            }
            self.with(self.current, |s, ctx| s.on_mouse(m, ctx));
            if menu {
                self.open_menu(Some((m.column, m.row)));
            }
        } else if click
            && m.column < SIDEBAR
            && let Some(&(_, i)) = self.sidebar_spots.iter().find(|(y, _)| *y == m.row)
        {
            self.show(i);
            self.focus = Focus::Content;
        }
    }

    /// Opens the menu of the row under the cursor, or of the one at `click`;
    /// false when the screen has none there.
    fn open_menu(&mut self, click: Option<(u16, u16)>) -> bool {
        let Some(menu) = self.entries[self.current].screen.menu(click) else { return false };
        self.clicked = None;
        self.modal = Some(Modal::Menu { from: self.current, menu, at: 0 });
        true
    }

    /// A line of the menu was chosen: the screen gets its key.
    fn run_menu(&mut self, from: usize, menu: &Menu, line: usize) {
        // What it opens is not drawn yet: until then no click can answer it.
        self.modal_spots.clear();
        let Some(item) = menu.items.get(line) else { return };
        // The list goes on changing under an open menu: the line has to be
        // there still, by its name, and of the same rows.
        let sorted = |ids: &[String]| {
            let mut ids = ids.to_vec();
            ids.sort();
            ids
        };
        let holds = |now: Menu| sorted(&now.about) == sorted(&menu.about) && now.items.iter().any(|i| (i.key, i.label) == (item.key, item.label));
        if from != self.current || !self.entries[from].screen.menu(None).is_some_and(holds) {
            return self.toast(ToastKind::Info, "The list has changed, so nothing was done. Open the menu again.");
        }
        let key = KeyEvent::from(item.key);
        self.with(from, |s, ctx| {
            s.on_key(key, ctx);
        });
    }

    /// The mouse in a menu, and on the yes and no of a question.
    fn modal_mouse(&mut self, m: MouseEvent) {
        let cell = (m.column, m.row);
        let hit = self.modal_spots.iter().find(|(r, _)| r.contains(cell.into())).map(|s| s.1);
        let click = m.kind == MouseEventKind::Down(MouseButton::Left);
        // The second half of a double click on a menu line is no answer to
        // the question that line asked.
        if click && self.clicked.take() == Some(cell) {
            return;
        }
        match &mut self.modal {
            Some(Modal::Confirm { .. } | Modal::Quit { .. }) if click => match hit {
                Some(0) => self.modal_key(KeyEvent::from(KeyCode::Char('y'))),
                Some(_) => self.modal_key(KeyEvent::from(KeyCode::Esc)),
                None => {}
            },
            Some(Modal::Menu { menu, at, .. }) => match (m.kind, hit) {
                (MouseEventKind::Moved, Some(line)) => *at = line,
                (MouseEventKind::ScrollDown, _) => *at = (*at + 1).min(menu.items.len().saturating_sub(1)),
                (MouseEventKind::ScrollUp, _) => *at = at.saturating_sub(1),
                (MouseEventKind::Down(MouseButton::Left), Some(line)) => {
                    *at = line;
                    self.modal_key(KeyEvent::from(KeyCode::Enter));
                    if self.modal.is_some() {
                        self.clicked = Some(cell);
                    }
                }
                (MouseEventKind::Down(_), None) => self.modal = None,
                _ => {}
            },
            _ => {}
        }
    }

    fn palette_entries(&self, query: &str) -> Vec<(String, &'static str, Deed)> {
        let mut all: Vec<(String, &'static str, Deed)> = Vec::new();
        let here = self.entries[self.current].screen.as_ref();
        for a in here.actions() {
            all.push((a.label.to_owned(), a.keys, Deed::Key(a.key)));
        }
        for (i, e) in self.entries.iter().enumerate() {
            all.push((format!("Go to {}", e.screen.title()), "", Deed::Open(i)));
        }
        all.push(("Refresh".to_owned(), "F5", Deed::Refresh));
        all.push(("Help".to_owned(), "?", Deed::Help));
        all.push(("Quit".to_owned(), "q", Deed::Quit));
        let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_owned).collect();
        // A screen also by its command: `import` is From Docker's.
        let known_as = |deed: &Deed| if let Deed::Open(i) = deed { self.entries[*i].screen.id() } else { "" };
        all.retain(|(label, _, deed)| words.iter().all(|w| label.to_lowercase().contains(w) || known_as(deed).contains(w.as_str())));
        all
    }

    fn run_deed(&mut self, deed: Deed) {
        match deed {
            Deed::Key(code) => {
                self.focus = Focus::Content;
                self.key(KeyEvent::from(code));
            }
            Deed::Open(i) => {
                self.show(i);
                self.focus = Focus::Content;
            }
            Deed::Refresh => self.refresh(),
            Deed::Help => self.modal = Some(Modal::Help(TextView::default())),
            Deed::Quit => self.ask_quit(),
        }
    }

    fn modal_key(&mut self, key: KeyEvent) {
        let Some(mut modal) = self.modal.take() else { return };
        match &mut modal {
            Modal::Confirm { from, tag, .. } => match key.code {
                // Only "y": Enter, pressed once too often, deletes nothing.
                KeyCode::Char('y' | 'Y') => {
                    let (from, tag) = (*from, std::mem::take(tag));
                    return self.with(from, |s, ctx| s.on_confirm(&tag, ctx));
                }
                KeyCode::Char('n' | 'N') | KeyCode::Esc | KeyCode::Char('q') => return,
                _ => {}
            },
            Modal::Quit { .. } => match key.code {
                // Not Enter, and not a second q: both come by accident.
                KeyCode::Char('y' | 'Y') => return self.quit(),
                KeyCode::Char('n' | 'N') | KeyCode::Esc => return,
                _ => {}
            },
            Modal::Prompt { from, tag, fields, at, cursor, was, leaving, .. } => {
                let len = |f: &[Field], at: usize| f[at].value.chars().count();
                let sure = std::mem::take(leaving);
                match key.code {
                    // One line is soon typed again, a form is not.
                    KeyCode::Esc if !sure && fields.len() > 1 && fields.iter().zip(was.iter()).any(|(f, was)| f.value != *was) => *leaving = true,
                    KeyCode::Esc => return,
                    KeyCode::Enter if *at + 1 == fields.len() => {
                        let (from, tag) = (*from, std::mem::take(tag));
                        let values = std::mem::take(fields).into_iter().map(|f| f.value).collect();
                        return self.with(from, |s, ctx| s.on_prompt(&tag, values, ctx));
                    }
                    KeyCode::Enter | KeyCode::Tab | KeyCode::Down => {
                        *at = (*at + 1) % fields.len();
                        *cursor = len(fields, *at);
                    }
                    KeyCode::BackTab | KeyCode::Up => {
                        *at = (*at + fields.len() - 1) % fields.len();
                        *cursor = len(fields, *at);
                    }
                    KeyCode::Left => *cursor = cursor.saturating_sub(1),
                    KeyCode::Right => *cursor = (*cursor + 1).min(len(fields, *at)),
                    KeyCode::Home => *cursor = 0,
                    KeyCode::End => *cursor = len(fields, *at),
                    KeyCode::Backspace if *cursor > 0 => {
                        *cursor -= 1;
                        remove(&mut fields[*at].value, *cursor);
                    }
                    KeyCode::Delete if *cursor < len(fields, *at) => remove(&mut fields[*at].value, *cursor),
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        fields[*at].value.clear();
                        *cursor = 0;
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        insert(&mut fields[*at].value, *cursor, c);
                        *cursor += 1;
                    }
                    _ => {}
                }
            }
            Modal::Palette { query, at } => {
                let entries = self.palette_entries(query);
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Enter => {
                        if let Some(&(_, _, deed)) = entries.get(*at) {
                            self.run_deed(deed);
                        }
                        return;
                    }
                    KeyCode::Down | KeyCode::Tab => *at = (*at + 1).min(entries.len().saturating_sub(1)),
                    KeyCode::Up | KeyCode::BackTab => *at = at.saturating_sub(1),
                    KeyCode::Backspace => {
                        query.pop();
                        *at = 0;
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        query.push(c);
                        *at = 0;
                    }
                    _ => {}
                }
            }
            Modal::Menu { from, menu, at } => {
                let last = menu.items.len().saturating_sub(1);
                match key.code {
                    KeyCode::Esc | KeyCode::Left | KeyCode::Char('q' | 'h') => return,
                    KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => *at = if *at >= last { 0 } else { *at + 1 },
                    KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => *at = at.checked_sub(1).unwrap_or(last),
                    KeyCode::Home | KeyCode::PageUp => *at = 0,
                    KeyCode::End | KeyCode::PageDown => *at = last,
                    KeyCode::Enter => return self.run_menu(*from, menu, *at),
                    // The keys beside the lines work here too.
                    code if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        if let Some(line) = menu.items.iter().position(|i| i.key == code) {
                            return self.run_menu(*from, menu, line);
                        }
                    }
                    _ => {}
                }
            }
            Modal::Help(view) => match key.code {
                KeyCode::Esc | KeyCode::Char('?' | 'q') | KeyCode::Enter => return,
                _ => {
                    view.key(key);
                }
            },
        }
        self.modal = Some(modal);
    }

    pub fn render(&mut self, area: Rect, buf: &mut Buffer) {
        if area.width < 20 || area.height < 6 {
            put(buf, area.x, area.y, area.width, "Terminal too small", Style::new(), &self.theme);
            return;
        }
        let theme = self.theme;
        let body = Rect::new(area.x, area.y + 1, area.width, area.height - 2);
        let side = if area.width >= SIDEBAR_FROM { SIDEBAR } else { 0 };
        self.content = Rect::new(body.x + side, body.y, body.width - side, body.height);
        self.banner_lines(buf);
        self.header_line(Rect::new(area.x, area.y, area.width, 1), buf);
        self.sidebar(Rect::new(body.x, body.y, side, body.height), buf);
        let focused = self.focus == Focus::Content && self.modal.is_none();
        self.entries[self.current].screen.render(self.content, buf, &theme, focused);
        self.status_line(Rect::new(area.x, area.bottom() - 1, area.width, 1), buf);
        self.toast_lines(self.content, buf);
        self.modal_box(area, buf);
        scrub(buf, theme.ascii);
    }

    fn header_line(&self, area: Rect, buf: &mut Buffer) {
        let t = &self.theme;
        let h = &self.header;
        let mut x = area.x + 1;
        let mut add = |buf: &mut Buffer, s: &str, style: Style| {
            x += put(buf, x, area.y, area.right().saturating_sub(x), s, style, t);
        };
        add(buf, "Piri", t.bold(Tone::Light));
        add(buf, "  ", Style::new());
        let (dot, tone, word) = match h.state.as_str() {
            "running" => (t.glyph("●", "*"), Tone::Ok, "running"),
            "asleep" => (t.glyph("◐", "~"), Tone::Light, "ready"),
            "booting" => (t.glyph("◌", "~"), Tone::Warn, "starting"),
            "stopping" => (t.glyph("◌", "~"), Tone::Warn, "stopping"),
            "stopped" => (t.glyph("○", "o"), Tone::Err, "engine stopped"),
            _ => (t.glyph("◌", "~"), Tone::Muted, "connecting"),
        };
        add(buf, dot, t.fg(tone));
        add(buf, " ", Style::new());
        add(buf, word, t.fg(tone));
        let sep = t.glyph("  · ", "  | ");
        for part in [h.version.as_str(), h.host.as_str()].into_iter().filter(|p| !p.is_empty()) {
            add(buf, sep, t.fg(Tone::Faint));
            add(buf, part, t.fg(Tone::Muted));
        }
        // Piri's own context is the usual one and not worth a word.
        if !h.docker.is_empty() && area.width >= 100 {
            add(buf, sep, t.fg(Tone::Faint));
            add(buf, &format!("docker uses the context {}", h.docker), t.fg(Tone::Warn));
        }
        let mut right = String::new();
        if h.state == "running" || h.state == "asleep" {
            if let Some(n) = h.running {
                right = format!("{n} running");
            }
            if h.ceiling_mib > 0 {
                right += &format!("{sep}mem {} / {}", bytes((h.used_mib << 20) as f64), bytes((h.ceiling_mib << 20) as f64));
            }
        } else if !h.error.is_empty() {
            add(buf, sep, t.fg(Tone::Faint));
            add(buf, &h.error, t.fg(Tone::Err));
        }
        let w = widgets::width(&right);
        if w > 0 && x + w + 2 <= area.right() {
            put(buf, area.right() - w - 1, area.y, w, &right, t.fg(Tone::Muted), t);
        }
    }

    /// Another screen's message over the content, which gives it the room.
    fn banner_lines(&mut self, buf: &mut Buffer) {
        self.banner = None;
        let Some((message, from)) = self.message() else { return };
        let (t, area) = (self.theme, self.content);
        if area.height < 10 || area.width < 20 {
            return;
        }
        let style = t.selected(false).patch(t.bold(Tone::Warn));
        let key = " M opens it";
        let rows = widgets::wrap_words(&[(format!("{} {}", t.glyph("▲", "!"), text::clean(&message)), style), (key.to_owned(), t.selected(false).patch(t.bold(Tone::Light)))], area.width - 2);
        let height = rows.len().min(3) as u16;
        let place = Rect::new(area.x, area.y, area.width, height);
        buf.set_style(place, t.selected(false));
        for (i, row) in rows.iter().take(height as usize).enumerate() {
            let spans: Vec<ratatui::text::Span<'_>> = row.iter().map(|(s, style)| ratatui::text::Span::styled(s.as_str(), *style)).collect();
            widgets::put_line(buf, place.x + 1, place.y + i as u16, place.width - 2, &ratatui::text::Line::from(spans));
        }
        self.banner = Some((place, from));
        self.content = Rect::new(area.x, area.y + height, area.width, area.height - height);
    }

    fn sidebar(&mut self, area: Rect, buf: &mut Buffer) {
        self.sidebar_spots.clear();
        if area.width == 0 {
            return;
        }
        let t = &self.theme;
        let focused = self.focus == Focus::Sidebar;
        // The heading lines and the screen lines, then the part that fits.
        let mut lines: Vec<Result<usize, &str>> = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            if i == 0 || self.entries[i - 1].group != e.group {
                lines.push(Err(e.group));
            }
            lines.push(Ok(i));
        }
        let height = area.height as usize;
        // Every screen in sight is worth more than the last headings.
        while lines.len() > height
            && let Some(heading) = lines.iter().rposition(Result::is_err)
        {
            let _ = lines.remove(heading);
        }
        let at = lines.iter().position(|l| *l == Ok(self.current)).unwrap_or(0);
        let top = at.saturating_sub(height.saturating_sub(2)).min(lines.len().saturating_sub(height));
        for (row, line) in lines.iter().skip(top).take(height).enumerate() {
            let y = area.y + row as u16;
            match *line {
                Err(group) => {
                    put(buf, area.x + 1, y, area.width - 2, group, t.bold(Tone::Faint), t);
                }
                Ok(i) => {
                    self.sidebar_spots.push((y, i));
                    let screen = &self.entries[i].screen;
                    let style = if i == self.current { t.selected(focused) } else { Style::new() };
                    buf.set_style(Rect::new(area.x, y, area.width - 1, 1), style);
                    if i == self.current {
                        put(buf, area.x, y, 1, t.glyph("▌", ">"), style.patch(t.fg(Tone::Light)), t);
                    }
                    put(buf, area.x + 2, y, area.width - 3, screen.title(), style, t);
                    if let Some(n) = screen.count() {
                        let n = n.to_string();
                        let w = widgets::width(&n);
                        if widgets::width(screen.title()) + w + 4 <= area.width {
                            let dim = if i == self.current { style } else { t.fg(Tone::Faint) };
                            put(buf, area.right() - 2 - w, y, w, &n, dim, t);
                        }
                    }
                }
            }
        }
        for y in area.top()..area.bottom() {
            put(buf, area.right() - 1, y, 1, t.glyph("│", "|"), t.border(focused), t);
        }
    }

    fn status_line(&self, area: Rect, buf: &mut Buffer) {
        let t = &self.theme;
        if self.filtering {
            let line = format!(" filter: {}{}", self.filter, t.glyph("▏", "_"));
            put(buf, area.x, area.y, area.width, &line, t.fg(Tone::Light), t);
            return;
        }
        let mut x = area.x + 1;
        if !self.filter.is_empty() {
            x += put(buf, x, area.y, area.right() - x, &format!("filter: {} (Esc clears)  ", self.filter), t.fg(Tone::Warn), t);
        }
        let mut hints: Vec<(&str, &str)> = Vec::new();
        if self.focus == Focus::Content {
            hints.extend(self.entries[self.current].screen.actions().iter().filter(|a| a.hint).map(|a| (a.keys, a.label)));
        } else {
            hints.extend([("j/k", "move"), ("Enter", "open")]);
        }
        // The app's own stay at the end, whatever fits before them.
        let tail = [("?", "help"), (":", "commands"), ("q", "quit")];
        let size = |(k, l): &(&str, &str)| widgets::width(k) + widgets::width(l) + 3;
        let reserve: u16 = tail.iter().map(size).sum();
        let room = area.right().saturating_sub(x + reserve);
        let mut used = 0;
        hints.retain(|h| {
            used += size(h);
            used <= room
        });
        for (k, label) in hints.into_iter().chain(tail) {
            if x >= area.right() {
                break;
            }
            x += put(buf, x, area.y, area.right() - x, k, t.bold(Tone::Accent), t);
            x += 1;
            x += put(buf, x, area.y, area.right().saturating_sub(x), label, t.fg(Tone::Muted), t);
            x += 2;
        }
    }

    /// Newest last, over the bottom of the screen.
    fn toast_lines(&self, area: Rect, buf: &mut Buffer) {
        let t = &self.theme;
        let width = area.width.saturating_sub(2).min(72);
        let mut y = area.bottom();
        for (kind, message, _) in self.toasts.iter().rev() {
            let (tone, mark) = match kind {
                ToastKind::Ok => (Tone::Ok, t.glyph("✓", "+")),
                ToastKind::Info => (Tone::Light, t.glyph("•", "*")),
                ToastKind::Error => (Tone::Err, t.glyph("✗", "!")),
            };
            let rows = widgets::wrap_words(&[(format!("{mark} {message}"), t.fg(tone))], width.saturating_sub(2));
            let rows = &rows[..rows.len().min(3)];
            if y < area.y + rows.len() as u16 {
                break;
            }
            y -= rows.len() as u16;
            for (i, row) in rows.iter().enumerate() {
                let line_area = Rect::new(area.right() - width - 1, y + i as u16, width, 1);
                widgets::clear(line_area, buf);
                buf.set_style(line_area, t.selected(false));
                let text: String = row.iter().map(|s| s.0.as_str()).collect();
                put(buf, line_area.x + 1, line_area.y, width - 2, &text, t.selected(false).patch(t.fg(tone)), t);
            }
        }
    }

    fn modal_box(&mut self, area: Rect, buf: &mut Buffer) {
        let t = self.theme;
        self.modal_spots.clear();
        let Some(mut modal) = self.modal.take() else { return };
        let centred = |w: u16, h: u16| {
            let (w, h) = (w.min(area.width.saturating_sub(2)), h.min(area.height.saturating_sub(2)));
            Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h)
        };
        match &mut modal {
            Modal::Confirm { title, body, .. } | Modal::Quit { title, body } => {
                let width = 60.min(area.width.saturating_sub(2));
                let lines: Vec<String> = body.iter().flat_map(|l| widgets::wrap_words(&[(text::clean(l), Style::new())], width.saturating_sub(4)).into_iter().map(|r| r.into_iter().map(|s| s.0).collect())).collect();
                let rect = centred(width, lines.len() as u16 + 4);
                widgets::clear(rect, buf);
                let inside = panel(rect, buf, &t, &text::clean(title), true);
                let room = inside.height.saturating_sub(2) as usize;
                for (i, line) in lines.iter().take(room).enumerate() {
                    put(buf, inside.x + 1, inside.y + i as u16, inside.width - 2, line, Style::new(), &t);
                }
                if lines.len() > room && room > 0 {
                    put(buf, inside.x + 1, inside.y + room as u16 - 1, inside.width - 2, &format!("and {} more", lines.len() - room + 1), t.fg(Tone::Muted), &t);
                }
                let (y, mut x) = (inside.bottom().saturating_sub(1), inside.x + 1);
                for (i, (label, tone)) in [(" y yes ", Tone::Warn), (" n / Esc no ", Tone::Light)].into_iter().enumerate() {
                    let w = put(buf, x, y, inside.right().saturating_sub(x), label, t.selected(false).patch(t.bold(tone)), &t);
                    self.modal_spots.push((Rect::new(x, y, w, 1), i));
                    x += w + 2;
                }
            }
            Modal::Prompt { title, fields, at, cursor, leaving, .. } => {
                let rect = centred(64, fields.len() as u16 * 2 + 3);
                widgets::clear(rect, buf);
                let inside = panel(rect, buf, &t, &text::clean(title), true);
                // Scrolls so the field being typed is on screen.
                let per = (inside.height.saturating_sub(1) / 2).max(1) as usize;
                let first = at.saturating_sub(per - 1);
                for (row, (i, f)) in fields.iter().enumerate().skip(first).take(if inside.width < 4 { 0 } else { per }).enumerate() {
                    let y = inside.y + row as u16 * 2;
                    put(buf, inside.x + 1, y, inside.width - 2, &f.label, t.fg(if i == *at { Tone::Light } else { Tone::Muted }), &t);
                    let room = (inside.width - 2) as usize;
                    let shown: Vec<char> = if f.secret { f.value.chars().map(|_| '*').collect() } else { f.value.chars().map(|c| if text::dangerous(c) { '?' } else { c }).collect() };
                    let cur = if i == *at { *cursor } else { 0 };
                    let from = cur.saturating_sub(room.saturating_sub(1));
                    let visible: String = shown.iter().skip(from).take(room).collect();
                    let line = Rect::new(inside.x + 1, y + 1, inside.width - 2, 1);
                    if y + 1 < inside.bottom() {
                        buf.set_style(line, t.selected(false));
                        put(buf, line.x, line.y, line.width, &visible, t.selected(false), &t);
                        if i == *at {
                            let cx = line.x + widgets::width(&shown.iter().skip(from).take(cur - from).collect::<String>());
                            if cx < line.right() {
                                buf[(cx, line.y)].modifier.insert(ratatui::style::Modifier::REVERSED);
                            }
                        }
                    }
                }
                let (hint, tone) = if *leaving { ("Esc again: what you typed is lost", Tone::Warn) } else { ("Enter send    Tab next    Esc cancel", Tone::Faint) };
                put(buf, inside.x + 1, inside.bottom().saturating_sub(1), inside.width - 2, hint, t.fg(tone), &t);
            }
            Modal::Palette { query, at } => {
                let entries = self.palette_entries(query);
                let rect = centred(56, 16);
                widgets::clear(rect, buf);
                let inside = panel(rect, buf, &t, "Commands", true);
                put(buf, inside.x + 1, inside.y, inside.width.saturating_sub(2), &format!(": {query}{}", t.glyph("▏", "_")), t.fg(Tone::Light), &t);
                let room = inside.height.saturating_sub(1) as usize;
                let top = at.saturating_sub(room.saturating_sub(1));
                for (row, (label, keys, _)) in entries.iter().enumerate().skip(top).take(room).enumerate().map(|(r, (_, e))| (r, e)) {
                    let y = inside.y + 1 + row as u16;
                    let style = if top + row == *at { t.selected(true) } else { Style::new() };
                    buf.set_style(Rect::new(inside.x, y, inside.width, 1), style);
                    put(buf, inside.x + 1, y, inside.width.saturating_sub(12), label, style, &t);
                    put(buf, inside.right().saturating_sub(8), y, 7, &shown(keys, &t), style.patch(t.fg(Tone::Faint)), &t);
                }
                if entries.is_empty() {
                    put(buf, inside.x + 1, inside.y + 1, inside.width.saturating_sub(2), "No such command", t.fg(Tone::Muted), &t);
                }
            }
            Modal::Menu { menu, at, .. } => {
                let title = text::clean(&menu.title);
                let widest = menu.items.iter().map(|i| widgets::width(i.label) + widgets::width(i.keys) + 5).max().unwrap_or(0);
                let w = widest.max(widgets::width(&title) + 6).clamp(24, 48).min(area.width);
                // Over the status line and the header it would hide the way out.
                let h = (menu.items.len() as u16 + 2).min(area.height.saturating_sub(2));
                let x = menu.at.0.min(area.right() - w).max(area.x);
                let y = menu.at.1.min(area.bottom().saturating_sub(h + 1)).max(area.y + 1);
                let rect = Rect::new(x, y, w, h);
                widgets::clear(rect, buf);
                let inside = panel(rect, buf, &t, &title, true);
                let top = (*at + 1).saturating_sub(inside.height as usize);
                for (row, (i, item)) in menu.items.iter().enumerate().skip(top).take(inside.height as usize).enumerate() {
                    let line = Rect::new(inside.x, inside.y + row as u16, inside.width, 1);
                    let mut style = if i == *at { t.selected(true) } else { Style::new() };
                    buf.set_style(line, style);
                    let keys = shown(item.keys, &t);
                    let kw = widgets::width(&keys);
                    put(buf, line.right().saturating_sub(kw + 1), line.y, kw, &keys, style.patch(t.fg(Tone::Faint)), &t);
                    if item.danger {
                        style = style.patch(t.fg(Tone::Err));
                    }
                    put(buf, line.x + 1, line.y, line.width.saturating_sub(kw + 3), item.label, style, &t);
                    self.modal_spots.push((line, i));
                }
            }
            Modal::Help(view) => {
                let rect = centred(60, area.height.saturating_sub(2));
                widgets::clear(rect, buf);
                let inside = panel(rect, buf, &t, "Keys", true);
                let here = self.entries[self.current].screen.as_ref();
                let mut rows: Vec<(String, String)> = vec![(String::new(), here.title().to_uppercase())];
                rows.extend(here.actions().iter().map(|a| (a.keys.to_owned(), a.label.to_owned())));
                rows.push((String::new(), String::new()));
                rows.push((String::new(), "EVERYWHERE".to_owned()));
                for (k, l) in [
                    ("j/k ↑/↓", "move"),
                    ("Tab, h/Esc", "sidebar"),
                    ("[ ]", "previous / next screen"),
                    ("/", "filter"),
                    (":", "command palette"),
                    ("F5", "refresh"),
                    ("M", "what Docker has here"),
                    ("?", "this help"),
                    ("q", "quit, after asking"),
                    ("Ctrl-C", "quit at once"),
                ] {
                    rows.push((k.to_owned(), l.to_owned()));
                }
                let lines: Vec<ratatui::text::Line<'_>> = rows
                    .iter()
                    .map(|(k, l)| {
                        if k.is_empty() {
                            ratatui::text::Line::styled(l.clone(), t.bold(Tone::Faint))
                        } else {
                            ratatui::text::Line::from(vec![ratatui::text::Span::styled(format!("  {:<12}", shown(k, &t)), t.bold(Tone::Accent)), ratatui::text::Span::raw(l.clone())])
                        }
                    })
                    .collect();
                view.render(Rect::new(inside.x + 1, inside.y, inside.width.saturating_sub(2), inside.height), buf, &lines);
            }
        }
        self.modal = Some(modal);
    }
}

/// The keys of an action, as this terminal can show them.
fn shown(keys: &str, theme: &Theme) -> String {
    if theme.ascii { keys.replace("↑/↓", "arrows").replace('→', "Right") } else { keys.to_owned() }
}

/// The one way to the terminal: whatever a screen put in a cell, no control or
/// reordering character gets through, and in ASCII mode nothing above ASCII.
fn scrub(buf: &mut Buffer, ascii: bool) {
    for cell in &mut buf.content {
        let symbol = cell.symbol();
        if symbol.chars().any(text::dangerous) {
            cell.set_symbol(" ");
        } else if ascii && !symbol.is_ascii() {
            // The UI's own punctuation keeps its meaning; the rest shows as unknown.
            let plain = match symbol {
                "…" => "~",
                "·" => "|",
                _ => "?",
            };
            cell.set_symbol(plain);
        }
    }
}

fn byte_at(s: &str, chars: usize) -> usize {
    s.char_indices().nth(chars).map_or(s.len(), |(i, _)| i)
}

fn insert(s: &mut String, at: usize, c: char) {
    s.insert(byte_at(s, at), c);
}

fn remove(s: &mut String, at: usize) {
    let i = byte_at(s, at);
    if i < s.len() {
        s.remove(i);
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
