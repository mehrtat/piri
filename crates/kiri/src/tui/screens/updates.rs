//! Updates: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Updates {}

impl Screen for Updates {
    fn id(&self) -> &'static str {
        "updates"
    }
    fn title(&self) -> &'static str {
        "Updates"
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
