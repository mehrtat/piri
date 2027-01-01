//! What the screens are built from: a panel, a table that sorts, filters and
//! marks rows, a scrolled text pane, a bounded log viewer, tabs and meters.
//! All draw straight into a ratatui `Buffer`.

use std::collections::{BTreeSet, VecDeque};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::text::{self, Ansi, Segment};
use super::theme::{Theme, Tone};

/// The columns `s` takes on screen.
pub fn width(s: &str) -> u16 {
    Span::raw(s).width().min(u16::MAX as usize) as u16
}

/// Writes `s` at (x, y) in at most `max` columns, ending in an ellipsis when it
/// does not fit. Returns the columns used.
pub fn put(buf: &mut Buffer, x: u16, y: u16, max: u16, s: &str, style: Style, theme: &Theme) -> u16 {
    if max == 0 || y >= buf.area.bottom() || x >= buf.area.right() {
        return 0;
    }
    let max = max.min(buf.area.right() - x);
    if width(s) <= max {
        return buf.set_stringn(x, y, s, max as usize, style).0 - x;
    }
    let dots = theme.glyph("…", "~");
    let end = buf.set_stringn(x, y, s, (max - 1) as usize, style).0;
    buf.set_stringn(end, y, dots, 1, style).0 - x
}

/// Writes a line of spans in at most `max` columns.
pub fn put_line(buf: &mut Buffer, x: u16, y: u16, max: u16, line: &Line<'_>) {
    if y < buf.area.bottom() && x < buf.area.right() {
        buf.set_line(x, y, line, max.min(buf.area.right() - x));
    }
}

/// A rounded box with a title; returns the space inside it.
pub fn panel(area: Rect, buf: &mut Buffer, theme: &Theme, title: &str, focused: bool) -> Rect {
    if area.width < 2 || area.height < 2 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    let set = theme.border_set();
    let style = theme.border(focused);
    let (l, r, t, b) = (area.x, area.right() - 1, area.y, area.bottom() - 1);
    for x in l + 1..r {
        buf[(x, t)].set_symbol(set.horizontal_top).set_style(style);
        buf[(x, b)].set_symbol(set.horizontal_bottom).set_style(style);
    }
    for y in t + 1..b {
        buf[(l, y)].set_symbol(set.vertical_left).set_style(style);
        buf[(r, y)].set_symbol(set.vertical_right).set_style(style);
    }
    buf[(l, t)].set_symbol(set.top_left).set_style(style);
    buf[(r, t)].set_symbol(set.top_right).set_style(style);
    buf[(l, b)].set_symbol(set.bottom_left).set_style(style);
    buf[(r, b)].set_symbol(set.bottom_right).set_style(style);
    if !title.is_empty() && area.width > 4 {
        let tone = if focused { Tone::Light } else { Tone::Muted };
        put(buf, l + 2, t, area.width - 4, &format!(" {title} "), theme.bold(tone), theme);
    }
    Rect::new(l + 1, t + 1, area.width - 2, area.height - 2)
}

/// Clears an area, for what is drawn over something else.
pub fn clear(area: Rect, buf: &mut Buffer) {
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            buf[(x, y)].reset();
        }
    }
}

/// A name per tab, the active one marked. A narrow pane closes the gaps, then
/// scrolls to keep the active one, with a mark on the side that has more.
/// Returns where each drawn tab is, for the mouse.
pub fn tabs(area: Rect, buf: &mut Buffer, theme: &Theme, names: &[&str], active: usize, focused: bool) -> Vec<(Rect, usize)> {
    let total = |pad: u16| names.iter().map(|n| width(n) + pad).sum::<u16>();
    // Spaced out if that fits, else one cell between names.
    let spaced = total(2) <= area.width;
    let pad = if spaced { 2 } else { 1 };
    let cut = !spaced && total(1).saturating_sub(1) > area.width;
    let room = area.width.saturating_sub(if cut { 2 } else { 0 });
    let mut first = 0;
    let upto = |first: usize| names[first..=active.min(names.len().saturating_sub(1))].iter().map(|n| width(n) + pad).sum::<u16>();
    while first < active && upto(first).saturating_sub(u16::from(!spaced)) > room {
        first += 1;
    }
    let mut x = area.x + u16::from(cut);
    let end = x + room;
    let mut spots = Vec::new();
    for (i, name) in names.iter().enumerate().skip(first) {
        let w = width(name) + if spaced { 2 } else { 0 };
        if x + w > end {
            break;
        }
        let style = if i == active { theme.selected(focused) } else { theme.fg(Tone::Muted) };
        let text = if spaced { format!(" {name} ") } else { (*name).to_owned() };
        put(buf, x, area.y, w, &text, style, theme);
        spots.push((Rect::new(x, area.y, w, 1), i));
        x += w + u16::from(!spaced);
    }
    if cut && first > 0 {
        put(buf, area.x, area.y, 1, theme.glyph("‹", "<"), theme.bold(Tone::Accent), theme);
    }
    if cut && spots.last().is_some_and(|&(_, i)| i + 1 < names.len()) {
        put(buf, area.right() - 1, area.y, 1, theme.glyph("›", ">"), theme.bold(Tone::Accent), theme);
    }
    spots
}

/// The last `cells` values as bars, scaled to `max`.
pub fn sparkline(values: &VecDeque<f64>, cells: usize, max: f64, theme: &Theme) -> String {
    let bars = theme.bars();
    let bar = |v: f64| bars[((v / max.max(f64::MIN_POSITIVE)).clamp(0.0, 1.0) * 7.0).round() as usize];
    let have = values.len().min(cells);
    let mut out: String = std::iter::repeat_n(bars[0], cells - have).collect();
    out.extend(values.iter().skip(values.len() - have).map(|v| bar(*v)));
    out
}

/// A meter `cells` wide, filled to `ratio` (0 to 1): a gauge, or a progress bar.
pub fn gauge(ratio: f64, cells: usize, theme: &Theme) -> String {
    let full = (ratio.clamp(0.0, 1.0) * cells as f64).round() as usize;
    theme.glyph("█", "#").repeat(full) + &theme.glyph("░", "-").repeat(cells - full)
}

/// Cuts a line of segments into rows no wider than `cells`.
pub fn wrap(segments: &[Segment], cells: u16) -> Vec<Vec<Segment>> {
    let cells = cells.max(1);
    let mut rows = vec![Vec::new()];
    let mut used = 0u16;
    for (s, style) in segments {
        let mut part = String::new();
        for c in s.chars() {
            let w = if c.is_ascii() { 1 } else { width(c.encode_utf8(&mut [0; 4])) };
            if used + w > cells && used > 0 {
                if !part.is_empty() {
                    rows.last_mut().expect("a row").push((std::mem::take(&mut part), *style));
                }
                rows.push(Vec::new());
                used = 0;
            }
            part.push(c);
            used += w;
        }
        if !part.is_empty() {
            rows.last_mut().expect("a row").push((part, *style));
        }
    }
    rows
}

/// [`wrap`] for sentences: a row ends between words, and only a word longer
/// than a row is cut.
pub fn wrap_words(segments: &[Segment], cells: u16) -> Vec<Vec<Segment>> {
    let cells = cells.max(1);
    let all: Vec<(char, u16, Style)> = segments.iter().flat_map(|(s, style)| s.chars().map(|c| (c, if c.is_ascii() { 1 } else { width(c.encode_utf8(&mut [0; 4])) }, *style))).collect();
    let mut ends = Vec::new();
    let (mut start, mut at, mut used, mut space) = (0, 0, 0u16, None);
    while at < all.len() {
        let (c, w, _) = all[at];
        if used + w > cells && at > start {
            let (end, next) = match space {
                _ if c == ' ' => (at, at + 1),
                Some(s) => (s, s + 1),
                None => (at, at),
            };
            ends.push((start, end));
            (start, at, used, space) = (next, next, 0, None);
            continue;
        }
        // An indent is no place to break.
        if c == ' ' && all[start..at].iter().any(|c| c.0 != ' ') {
            space = Some(at);
        }
        used += w;
        at += 1;
    }
    if start < all.len() || ends.is_empty() {
        ends.push((start, all.len()));
    }
    ends.into_iter()
        .map(|(from, to)| {
            let mut row: Vec<Segment> = Vec::new();
            for (c, _, style) in &all[from..to] {
                match row.last_mut() {
                    Some((text, last)) if last == style => text.push(*c),
                    _ => row.push((c.to_string(), *style)),
                }
            }
            row
        })
        .collect()
}

/// The segments from column `skip` on, for sideways scrolling.
fn skip_columns(segments: &[Segment], skip: usize) -> Vec<Segment> {
    let mut left = skip;
    let mut out = Vec::new();
    for (s, style) in segments {
        let n = s.chars().count();
        if left >= n {
            left -= n;
            continue;
        }
        out.push((s.chars().skip(left).collect(), *style));
        left = 0;
    }
    out
}

fn draw_segments(buf: &mut Buffer, x: u16, y: u16, cells: u16, segments: &[Segment]) {
    let line = Line::from(segments.iter().map(|(s, style)| Span::styled(s.as_str(), *style)).collect::<Vec<_>>());
    put_line(buf, x, y, cells, &line);
}

/// The scroll state of a pane of text. The lines are given at each draw, so
/// they can be built with the theme of the moment.
#[derive(Debug, Default, Clone)]
pub struct TextView {
    offset: usize,
    sideways: usize,
    pub wrap: bool,
    page: usize,
    rows: usize,
}

impl TextView {
    /// A view that wraps long lines.
    pub fn wrapped() -> TextView {
        TextView { wrap: true, ..TextView::default() }
    }

    pub fn top(&mut self) {
        self.offset = 0;
        self.sideways = 0;
    }

    /// Keys that move the text; true when used.
    pub fn key(&mut self, key: KeyEvent) -> bool {
        let page = self.page.max(1);
        let end = self.rows.saturating_sub(page);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.offset = (self.offset + 1).min(end),
            KeyCode::Up | KeyCode::Char('k') => self.offset = self.offset.saturating_sub(1),
            KeyCode::PageDown => self.offset = (self.offset + page).min(end),
            KeyCode::PageUp => self.offset = self.offset.saturating_sub(page),
            KeyCode::Home | KeyCode::Char('g') => self.offset = 0,
            KeyCode::End | KeyCode::Char('G') => self.offset = end,
            KeyCode::Char('>') if !self.wrap => self.sideways += 8,
            KeyCode::Char('<') => self.sideways = self.sideways.saturating_sub(8),
            KeyCode::Char('w') => {
                self.wrap = !self.wrap;
                self.sideways = 0;
            }
            _ => return false,
        }
        true
    }

    pub fn mouse(&mut self, m: MouseEvent) {
        let end = self.rows.saturating_sub(self.page.max(1));
        match m.kind {
            MouseEventKind::ScrollDown => self.offset = (self.offset + 3).min(end),
            MouseEventKind::ScrollUp => self.offset = self.offset.saturating_sub(3),
            _ => {}
        }
    }

    pub fn render(&mut self, area: Rect, buf: &mut Buffer, lines: &[Line<'_>]) {
        let segments: Vec<Vec<Segment>> = lines.iter().map(|l| l.spans.iter().map(|s| (s.content.to_string(), l.style.patch(s.style))).collect()).collect();
        let rows: Vec<Vec<Segment>> = if self.wrap { segments.iter().flat_map(|s| wrap(s, area.width)).collect() } else { segments };
        self.page = area.height as usize;
        self.rows = rows.len();
        self.offset = self.offset.min(self.rows.saturating_sub(self.page));
        for (y, row) in rows.iter().skip(self.offset).take(self.page).enumerate() {
            draw_segments(buf, area.x, area.y + y as u16, area.width, &skip_columns(row, self.sideways));
        }
    }
}

/// How much a log view keeps.
pub const LOG_LINES: usize = 5000;
const LOG_BYTES: usize = 2 << 20;
/// A line longer than this is cut: it would cost a screenful to wrap.
const LINE_CHARS: usize = 4000;

#[derive(Debug, Clone)]
struct LogLine {
    segments: Vec<Segment>,
    plain: String,
}

/// A log that follows its end, searches, wraps and never grows past a cap.
#[derive(Debug, Default)]
pub struct LogView {
    lines: VecDeque<LogLine>,
    bytes: usize,
    /// What has arrived of a line not yet ended, for stdout and stderr.
    partial: [String; 2],
    ansi: [Ansi; 2],
    /// The first line shown, when not following.
    offset: usize,
    sideways: usize,
    pub follow: bool,
    pub wrap: bool,
    page: usize,
    query: String,
    /// The search being typed.
    typing: Option<String>,
}

impl LogView {
    pub fn new() -> LogView {
        LogView { follow: true, wrap: true, ..LogView::default() }
    }

    pub fn clear(&mut self) {
        *self = LogView { follow: self.follow, wrap: self.wrap, ..LogView::default() };
    }

    #[allow(dead_code)] // for the screens still to be written
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    #[allow(dead_code)] // for the screens still to be written
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Something was searched for, so n and N have matches to move between.
    pub fn searching(&self) -> bool {
        !self.query.is_empty()
    }

    /// The search is being typed: every key belongs to it.
    pub fn typing(&self) -> bool {
        self.typing.is_some()
    }

    /// Output as it streams: any length, lines possibly split across calls.
    pub fn push(&mut self, stderr: bool, chunk: &str, theme: &Theme) {
        let i = usize::from(stderr);
        let mut rest = chunk;
        while let Some(end) = rest.find('\n') {
            let mut line = std::mem::take(&mut self.partial[i]);
            line.push_str(&rest[..end]);
            self.add(i, &line, theme);
            rest = &rest[end + 1..];
        }
        self.partial[i].push_str(rest);
        if self.partial[i].len() > LINE_CHARS {
            let line = std::mem::take(&mut self.partial[i]);
            self.add(i, &line, theme);
        }
    }

    /// A line of the viewer's own, such as "the stream ended".
    pub fn note(&mut self, text: &str, theme: &Theme) {
        for i in 0..2 {
            if !self.partial[i].is_empty() {
                let line = std::mem::take(&mut self.partial[i]);
                self.add(i, &line, theme);
            }
        }
        self.keep(LogLine { segments: vec![(text.to_owned(), theme.fg(Tone::Muted))], plain: text.to_owned() });
    }

    fn add(&mut self, stream: usize, line: &str, theme: &Theme) {
        let line = match line.char_indices().nth(LINE_CHARS) {
            Some((end, _)) => &line[..end],
            None => line,
        };
        let segments = self.ansi[stream].line(line, theme);
        let plain: String = segments.iter().map(|(t, _)| t.as_str()).collect();
        self.keep(LogLine { segments, plain });
    }

    fn keep(&mut self, line: LogLine) {
        self.bytes += line.plain.len();
        self.lines.push_back(line);
        while self.lines.len() > LOG_LINES || (self.bytes > LOG_BYTES && self.lines.len() > 1) {
            if let Some(old) = self.lines.pop_front() {
                self.bytes -= old.plain.len();
                self.offset = self.offset.saturating_sub(1);
            }
        }
    }

    /// The whole log as plain text, for copying.
    pub fn text(&self) -> String {
        self.lines.iter().map(|l| l.plain.as_str()).collect::<Vec<_>>().join("\n")
    }

    fn matches(&self, line: &LogLine) -> bool {
        !self.query.is_empty() && line.plain.to_lowercase().contains(&self.query.to_lowercase())
    }

    /// Moves to the next (or previous) line holding the search.
    fn jump(&mut self, forward: bool) {
        let n = self.lines.len();
        let from = if self.follow { n } else { self.offset };
        let found = if forward {
            (from + 1..n).chain(0..from.min(n)).find(|&i| self.matches(&self.lines[i]))
        } else {
            (0..from.min(n)).rev().chain((from + 1..n).rev()).find(|&i| self.matches(&self.lines[i]))
        };
        if let Some(i) = found {
            self.offset = i;
            self.follow = false;
        }
    }

    /// Keys of the log; true when used.
    pub fn key(&mut self, key: KeyEvent) -> bool {
        if let Some(mut q) = self.typing.take() {
            match key.code {
                KeyCode::Esc => self.query.clear(),
                KeyCode::Enter => {
                    self.query = q;
                    self.jump(false);
                }
                KeyCode::Backspace => {
                    q.pop();
                    self.typing = Some(q);
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    q.push(c);
                    self.typing = Some(q);
                }
                _ => self.typing = Some(q),
            }
            return true;
        }
        let page = self.page.max(1);
        let last = self.lines.len().saturating_sub(1);
        let top = || self.lines.len().saturating_sub(page);
        match key.code {
            KeyCode::Char('/') => self.typing = Some(String::new()),
            KeyCode::Char('n') => self.jump(true),
            KeyCode::Char('N') => self.jump(false),
            KeyCode::Char('f') => self.follow = !self.follow,
            KeyCode::Char('w') => {
                self.wrap = !self.wrap;
                self.sideways = 0;
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => {
                let step = if key.code == KeyCode::PageUp { page } else { 1 };
                if self.follow {
                    self.offset = top();
                    self.follow = false;
                }
                self.offset = self.offset.saturating_sub(step);
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => {
                let step = if key.code == KeyCode::PageDown { page } else { 1 };
                if !self.follow {
                    self.offset = (self.offset + step).min(last);
                    if self.offset >= top() {
                        self.follow = true;
                    }
                }
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.follow = false;
                self.offset = 0;
            }
            KeyCode::End | KeyCode::Char('G') => self.follow = true,
            KeyCode::Char('>') if !self.wrap => self.sideways += 8,
            KeyCode::Char('<') => self.sideways = self.sideways.saturating_sub(8),
            KeyCode::Esc if !self.query.is_empty() => self.query.clear(),
            _ => return false,
        }
        true
    }

    pub fn mouse(&mut self, m: MouseEvent) {
        let code = match m.kind {
            MouseEventKind::ScrollUp => KeyCode::Up,
            MouseEventKind::ScrollDown => KeyCode::Down,
            _ => return,
        };
        for _ in 0..3 {
            self.key(KeyEvent::from(code));
        }
    }

    pub fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        if area.height == 0 {
            return;
        }
        let body = Rect::new(area.x, area.y, area.width, area.height - 1);
        self.page = body.height as usize;
        let rows_of = |line: &LogLine, view: &LogView| {
            let mut segments = line.segments.clone();
            if view.matches(line) {
                for (_, style) in &mut segments {
                    *style = style.add_modifier(Modifier::REVERSED);
                }
            }
            if view.wrap { wrap(&segments, body.width) } else { vec![skip_columns(&segments, view.sideways)] }
        };
        let mut rows: Vec<Vec<Segment>> = Vec::new();
        if self.follow {
            // Backwards from the end, until the pane is full.
            for line in self.lines.iter().rev() {
                let mut these = rows_of(line, self);
                these.extend(std::mem::take(&mut rows));
                rows = these;
                if rows.len() >= self.page {
                    break;
                }
            }
            let drop = rows.len().saturating_sub(self.page);
            rows.drain(..drop);
        } else {
            for line in self.lines.iter().skip(self.offset) {
                rows.extend(rows_of(line, self));
                if rows.len() >= self.page {
                    break;
                }
            }
            rows.truncate(self.page);
        }
        for (y, row) in rows.iter().enumerate() {
            draw_segments(buf, body.x, body.y + y as u16, body.width, row);
        }
        let foot = match &self.typing {
            Some(q) => format!("search: {q}{}", theme.glyph("▏", "_")),
            None => format!(
                "{}{} lines{}{}",
                if self.follow { "following · " } else { "paused · " },
                self.lines.len(),
                if self.wrap { " · wrap" } else { "" },
                if self.query.is_empty() { String::new() } else { format!(" · /{}", self.query) },
            ),
        };
        let foot = if theme.ascii { foot.replace('·', "|") } else { foot };
        put(buf, area.x, area.bottom() - 1, area.width, &foot, theme.fg(if self.typing.is_some() { Tone::Light } else { Tone::Faint }), theme);
    }
}

#[derive(Debug, Clone)]
pub struct Column {
    pub title: &'static str,
    /// The narrowest it is drawn.
    pub min: u16,
    /// Its share of the space left over; 0 keeps it at `min`.
    pub weight: u16,
    pub right: bool,
    /// Columns with the highest number go first when space runs out; 0 stays.
    pub drop: u8,
}

impl Column {
    pub const fn new(title: &'static str, min: u16) -> Column {
        Column { title, min, weight: 0, right: false, drop: 0 }
    }
    pub const fn grow(mut self, weight: u16) -> Column {
        self.weight = weight;
        self
    }
    pub const fn right(mut self) -> Column {
        self.right = true;
        self
    }
    pub const fn optional(mut self, drop: u8) -> Column {
        self.drop = drop;
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct Cell {
    /// Already safe to show (see `text::clean`).
    pub text: String,
    pub tone: Tone,
    /// Sorts by this number instead of the text.
    pub number: Option<f64>,
}

impl Cell {
    pub fn new(text: impl Into<String>) -> Cell {
        Cell { text: text.into(), tone: Tone::Normal, number: None }
    }
    /// Anyone's text (a name from the engine), cleaned.
    pub fn clean(text: &str) -> Cell {
        Cell::new(text::clean(text))
    }
    pub fn tone(mut self, tone: Tone) -> Cell {
        self.tone = tone;
        self
    }
    pub fn number(mut self, n: f64) -> Cell {
        self.number = Some(n);
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct Row {
    /// What the row is, stable across refreshes: the cursor and marks follow it.
    pub id: String,
    pub cells: Vec<Cell>,
    /// Rows of one group are drawn together under its name; "" for none.
    pub group: String,
    /// Extra text the filter matches, beyond the cells.
    pub search: String,
}

#[derive(Debug, Default)]
pub struct Table {
    columns: Vec<Column>,
    rows: Vec<Row>,
    /// Indexes of the rows shown, filtered and sorted.
    order: Vec<usize>,
    cursor: usize,
    marked: BTreeSet<String>,
    filter: String,
    sort: Option<(usize, bool)>,
    offset: usize,
    page: usize,
    /// Where each row was last drawn, for the mouse.
    spots: Vec<(u16, usize)>,
}

impl Table {
    pub fn new(columns: Vec<Column>) -> Table {
        Table { columns, ..Table::default() }
    }

    /// New data: the cursor stays on the same row, marks of rows gone are dropped.
    pub fn set_rows(&mut self, rows: Vec<Row>) {
        let at = self.current_id().map(str::to_owned);
        self.rows = rows;
        self.marked.retain(|id| self.rows.iter().any(|r| &r.id == id));
        self.arrange(at);
    }

    pub fn set_filter(&mut self, filter: &str) {
        let at = self.current_id().map(str::to_owned);
        self.filter = filter.to_lowercase();
        self.arrange(at);
    }

    fn arrange(&mut self, keep: Option<String>) {
        let matches = |r: &Row| {
            self.filter.is_empty()
                || r.cells.iter().map(|c| c.text.as_str()).chain([r.search.as_str(), r.group.as_str()]).any(|t| t.to_lowercase().contains(&self.filter))
        };
        let mut order: Vec<usize> = (0..self.rows.len()).filter(|&i| matches(&self.rows[i])).collect();
        // Groups keep the order they first appear in; rows sort within theirs.
        let mut groups: Vec<&str> = Vec::new();
        for r in &self.rows {
            if !groups.contains(&r.group.as_str()) {
                groups.push(&r.group);
            }
        }
        let group_of = |i: usize| groups.iter().position(|g| *g == self.rows[i].group).unwrap_or(0);
        order.sort_by(|&a, &b| {
            group_of(a).cmp(&group_of(b)).then_with(|| {
                let Some((col, reverse)) = self.sort else { return std::cmp::Ordering::Equal };
                let (x, y) = (self.rows[a].cells.get(col), self.rows[b].cells.get(col));
                let by = match (x.and_then(|c| c.number), y.and_then(|c| c.number)) {
                    (Some(x), Some(y)) => x.total_cmp(&y),
                    _ => x.map(|c| c.text.to_lowercase()).cmp(&y.map(|c| c.text.to_lowercase())),
                };
                if reverse { by.reverse() } else { by }
            })
        });
        self.order = order;
        let at = keep.and_then(|id| self.order.iter().position(|&i| self.rows[i].id == id));
        self.cursor = at.unwrap_or(self.cursor).min(self.order.len().saturating_sub(1));
    }

    pub fn current(&self) -> Option<&Row> {
        self.order.get(self.cursor).map(|&i| &self.rows[i])
    }

    pub fn current_id(&self) -> Option<&str> {
        self.current().map(|r| r.id.as_str())
    }

    /// What an action applies to: the marked rows, else the one under the cursor.
    pub fn targets(&self) -> Vec<String> {
        if self.marked.is_empty() {
            return self.current_id().map(str::to_owned).into_iter().collect();
        }
        self.rows.iter().filter(|r| self.marked.contains(&r.id)).map(|r| r.id.clone()).collect()
    }

    pub fn marked(&self) -> usize {
        self.marked.len()
    }

    pub fn clear_marks(&mut self) {
        self.marked.clear();
    }

    /// After a right click: the marks stay only if its row is one of them, so
    /// a menu never acts on rows other than the one it was opened on.
    pub fn mark_follows_cursor(&mut self) {
        if !self.current_id().is_some_and(|id| self.marked.contains(id)) {
            self.marked.clear();
        }
    }

    /// Where the menu of the cursor's row opens: at `click` if the row is
    /// there, else under the row. `area` is where the table was drawn.
    pub fn menu_spot(&self, area: Rect, click: Option<(u16, u16)>) -> Option<(u16, u16)> {
        self.current()?;
        let row = self.spots.iter().find(|(_, n)| *n == self.cursor).map(|(y, _)| *y);
        match click {
            Some((x, y)) => (row == Some(y) && x >= area.x && x < area.right()).then_some((x, y)),
            None => Some((area.x + 4, row.unwrap_or(area.y) + 1)),
        }
    }

    #[allow(dead_code)] // for the screens still to be written
    pub fn shown(&self) -> usize {
        self.order.len()
    }

    #[allow(dead_code)] // for the screens still to be written
    pub fn total(&self) -> usize {
        self.rows.len()
    }

    #[allow(dead_code)] // for the screens still to be written
    /// The ids of the rows shown, top to bottom.
    pub fn visible_ids(&self) -> Vec<&str> {
        self.order.iter().map(|&i| self.rows[i].id.as_str()).collect()
    }

    /// Moving, marking (space, a, Esc) and sorting (o, O); true when used.
    pub fn key(&mut self, key: KeyEvent) -> bool {
        let page = self.page.max(1);
        let last = self.order.len().saturating_sub(1);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.cursor = (self.cursor + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::PageDown => self.cursor = (self.cursor + page).min(last),
            KeyCode::PageUp => self.cursor = self.cursor.saturating_sub(page),
            KeyCode::Home | KeyCode::Char('g') => self.cursor = 0,
            KeyCode::End | KeyCode::Char('G') => self.cursor = last,
            KeyCode::Char(' ') => {
                if let Some(id) = self.current_id().map(str::to_owned) {
                    if !self.marked.remove(&id) {
                        self.marked.insert(id);
                    }
                    self.cursor = (self.cursor + 1).min(last);
                }
            }
            KeyCode::Char('a') => {
                let all: BTreeSet<String> = self.order.iter().map(|&i| self.rows[i].id.clone()).collect();
                self.marked = if self.marked == all { BTreeSet::new() } else { all };
            }
            KeyCode::Char('o') => {
                let next = match self.sort {
                    None => Some((0, false)),
                    Some((c, r)) => (c + 1 < self.columns.len()).then_some((c + 1, r)),
                };
                self.sort = next;
                let at = self.current_id().map(str::to_owned);
                self.arrange(at);
            }
            KeyCode::Char('O') => {
                if let Some((c, r)) = self.sort {
                    self.sort = Some((c, !r));
                    let at = self.current_id().map(str::to_owned);
                    self.arrange(at);
                }
            }
            KeyCode::Esc if !self.marked.is_empty() => self.marked.clear(),
            _ => return false,
        }
        true
    }

    /// A click moves the cursor (true when it hit a row); the wheel scrolls.
    pub fn mouse(&mut self, m: MouseEvent) -> bool {
        match m.kind {
            MouseEventKind::ScrollDown => {
                self.key(KeyEvent::from(KeyCode::Down));
            }
            MouseEventKind::ScrollUp => {
                self.key(KeyEvent::from(KeyCode::Up));
            }
            MouseEventKind::Down(_) => {
                let hit = self.spots.iter().find(|(y, _)| *y == m.row).map(|(_, i)| *i);
                if let Some(i) = hit {
                    self.cursor = i;
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    /// The columns drawn in `cells`, with their widths.
    fn layout(&self, cells: u16) -> Vec<(usize, u16)> {
        let mut shown: Vec<usize> = (0..self.columns.len()).collect();
        let need = |shown: &[usize]| shown.iter().map(|&i| self.columns[i].min + 1).sum::<u16>();
        while need(&shown) > cells {
            let Some(worst) = shown.iter().copied().filter(|&i| self.columns[i].drop > 0).max_by_key(|&i| self.columns[i].drop) else { break };
            shown.retain(|&i| i != worst);
        }
        let spare = cells.saturating_sub(need(&shown));
        let weights: u16 = shown.iter().map(|&i| self.columns[i].weight).sum();
        let mut out: Vec<(usize, u16)> = shown.iter().map(|&i| (i, self.columns[i].min + (spare * self.columns[i].weight).checked_div(weights).unwrap_or(0))).collect();
        // What the division left over goes to the first column that grows.
        let used: u16 = out.iter().map(|&(i, w)| w - self.columns[i].min).sum();
        if let Some(first) = out.iter_mut().find(|&&mut (i, _)| self.columns[i].weight > 0) {
            first.1 += spare - used;
        }
        out
    }

    pub fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool, empty: &str) {
        self.spots.clear();
        if area.height == 0 || area.width < 4 {
            return;
        }
        // Two columns on the left: the cursor bar and the mark.
        let layout = self.layout(area.width.saturating_sub(2));
        let mut x = area.x + 2;
        for &(i, w) in &layout {
            let col = &self.columns[i];
            let arrow = match self.sort {
                Some((c, reverse)) if c == i => theme.glyph(if reverse { "▼" } else { "▲" }, if reverse { "v" } else { "^" }),
                _ => "",
            };
            let title = format!("{}{arrow}", col.title);
            let pad = if col.right { w.saturating_sub(width(&title)) } else { 0 };
            put(buf, x + pad, area.y, w - pad, &title, theme.bold(Tone::Faint), theme);
            x += w + 1;
        }
        let body = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
        if self.order.is_empty() {
            let why = if self.filter.is_empty() { empty } else { "Nothing matches the filter (Esc clears it)" };
            put(buf, body.x + 2, body.y, body.width.saturating_sub(2), why, theme.fg(Tone::Muted), theme);
            return;
        }
        // The lines to draw: a heading where the group changes, then rows.
        let mut lines: Vec<Result<usize, &str>> = Vec::new();
        let mut group = "";
        let grouped = self.order.iter().any(|&i| !self.rows[i].group.is_empty());
        for (n, &i) in self.order.iter().enumerate() {
            if grouped && (n == 0 || self.rows[i].group != group) {
                group = &self.rows[i].group;
                lines.push(Err(if group.is_empty() { "other" } else { group }));
            }
            lines.push(Ok(n));
        }
        let height = body.height as usize;
        self.page = height;
        let at = lines.iter().position(|l| *l == Ok(self.cursor)).unwrap_or(0);
        // Keep the cursor on screen, its group's heading with it when possible.
        let top = if at > 0 && lines[at - 1].is_err() { at - 1 } else { at };
        if top < self.offset {
            self.offset = top;
        } else if at >= self.offset + height {
            self.offset = at + 1 - height;
        }
        self.offset = self.offset.min(lines.len().saturating_sub(height));
        for (row_y, line) in lines.iter().skip(self.offset).take(height).enumerate() {
            let y = body.y + row_y as u16;
            let n = match line {
                Err(name) => {
                    put(buf, body.x + 1, y, body.width - 1, &format!("{} {name}", theme.glyph("▾", "-")), theme.bold(Tone::Accent), theme);
                    continue;
                }
                Ok(n) => *n,
            };
            self.spots.push((y, n));
            let row = &self.rows[self.order[n]];
            let selected = n == self.cursor;
            if selected {
                buf.set_style(Rect::new(body.x, y, body.width, 1), theme.selected(focused));
                buf.set_stringn(body.x, y, theme.glyph("▌", ">"), 1, theme.selected(focused).patch(theme.fg(Tone::Light)));
            }
            if self.marked.contains(&row.id) {
                buf.set_stringn(body.x + 1, y, theme.glyph("✓", "*"), 1, theme.bold(Tone::Warn));
            }
            let mut x = body.x + 2;
            for &(i, w) in &layout {
                if let Some(cell) = row.cells.get(i) {
                    let style = if selected { theme.selected(focused) } else { Style::new() };
                    let style = if cell.tone == Tone::Normal { style } else { style.patch(theme.fg(cell.tone)) };
                    let pad = if self.columns[i].right { w.saturating_sub(width(&cell.text)) } else { 0 };
                    put(buf, x + pad, y, w - pad, &cell.text, style, theme);
                }
                x += w + 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::theme::Depth;

    const THEME: Theme = Theme { depth: Depth::Ansi256, ascii: false };

    fn key(c: char) -> KeyEvent {
        KeyEvent::from(KeyCode::Char(c))
    }

    fn table() -> Table {
        let mut t = Table::new(vec![Column::new("NAME", 8).grow(1), Column::new("SIZE", 6).right(), Column::new("NOTE", 20).optional(1)]);
        let row = |id: &str, size: f64, group: &str| Row {
            id: id.into(),
            cells: vec![Cell::new(id), Cell::new(format!("{size}")).number(size), Cell::new("n")],
            group: group.into(),
            search: String::new(),
        };
        t.set_rows(vec![row("beta", 9.0, ""), row("alpha", 100.0, ""), row("gamma", 1.0, "")]);
        t
    }

    #[test]
    fn a_table_sorts_filters_marks_and_keeps_its_place() {
        let mut t = table();
        assert_eq!(t.visible_ids(), ["beta", "alpha", "gamma"]);
        t.key(key('o'));
        assert_eq!(t.visible_ids(), ["alpha", "beta", "gamma"]);
        t.key(key('o'));
        assert_eq!(t.visible_ids(), ["gamma", "beta", "alpha"], "numbers sort as numbers");
        t.key(key('O'));
        assert_eq!(t.visible_ids(), ["alpha", "beta", "gamma"]);
        assert_eq!(t.current_id(), Some("beta"), "the cursor follows its row through sorts");
        t.key(key(' '));
        assert_eq!(t.targets(), ["beta"]);
        assert_eq!(t.current_id(), Some("gamma"));
        t.set_filter("AL");
        assert_eq!(t.visible_ids(), ["alpha"]);
        assert_eq!(t.targets(), ["beta"], "a mark outlives the filter");
        t.set_filter("");
        t.key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(t.marked(), 0);
    }

    #[test]
    fn marks_of_rows_that_are_gone_are_dropped() {
        let mut t = table();
        t.key(key('a'));
        assert_eq!(t.marked(), 3);
        t.set_rows(vec![Row { id: "alpha".into(), ..Row::default() }]);
        assert_eq!(t.targets(), ["alpha"]);
    }

    #[test]
    fn optional_columns_give_way_on_a_narrow_pane() {
        let t = table();
        assert_eq!(t.layout(60).len(), 3);
        assert_eq!(t.layout(30).iter().map(|c| c.0).collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn a_log_keeps_a_bounded_tail() {
        let mut log = LogView::new();
        for i in 0..LOG_LINES + 50 {
            log.push(false, &format!("line {i}\n"), &THEME);
        }
        assert_eq!(log.len(), LOG_LINES);
        assert!(log.text().starts_with("line 50\n"));
        log.clear();
        let huge = "x".repeat(1 << 16);
        for _ in 0..100 {
            log.push(false, &format!("{huge}\n"), &THEME);
        }
        assert!(log.len() <= (2 << 20) / LINE_CHARS + 1);
    }

    #[test]
    fn a_log_joins_split_lines_searches_and_follows() {
        let mut log = LogView::new();
        log.push(false, "hel", &THEME);
        log.push(true, "oops\n", &THEME);
        log.push(false, "lo\nnext\n", &THEME);
        assert_eq!(log.text(), "oops\nhello\nnext");
        for c in "/hell".chars() {
            log.key(key(c));
        }
        assert!(log.typing());
        log.key(KeyEvent::from(KeyCode::Enter));
        assert!(!log.follow);
        assert_eq!(log.offset, 1);
        log.key(key('G'));
        assert!(log.follow);
    }

    #[test]
    fn wrapping_and_meters() {
        let rows = wrap(&[("abcdefg".into(), Style::new())], 3);
        assert_eq!(rows.iter().map(|r| r[0].0.clone()).collect::<Vec<_>>(), ["abc", "def", "g"]);
        let words = |s: &str, cells| wrap_words(&[(s.into(), Style::new())], cells).iter().map(|r| r.iter().map(|s| s.0.as_str()).collect::<String>()).collect::<Vec<_>>();
        assert_eq!(words("shop-web, old and more", 10), ["shop-web,", "old and", "more"]);
        assert_eq!(words("abcdefg hi", 3), ["abc", "def", "g", "hi"]);
        assert_eq!(words("  indented line", 9), ["  indente", "d line"]);
        assert_eq!(words("full row ", 8), ["full row"]);
        assert_eq!(words("", 5), [""]);
        let two = wrap_words(&[("one ".into(), Style::new()), ("two three".into(), THEME.bold(Tone::Warn))], 8);
        assert_eq!((two[0].len(), two[1][0].0.as_str()), (2, "three"));
        let v: VecDeque<f64> = [0.0, 50.0, 100.0].into();
        assert_eq!(sparkline(&v, 4, 100.0, &THEME), "▁▁▅█");
        assert_eq!(gauge(0.5, 4, &Theme { ascii: true, ..THEME }), "##--");
    }
}
