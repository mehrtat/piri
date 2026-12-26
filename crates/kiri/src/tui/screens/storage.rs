//! Storage: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Storage {}

impl Screen for Storage {
    fn id(&self) -> &'static str {
        "storage"
    }
    fn title(&self) -> &'static str {
        "Storage"
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
