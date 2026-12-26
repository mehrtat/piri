//! Compose: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Compose {}

impl Screen for Compose {
    fn id(&self) -> &'static str {
        "compose"
    }
    fn title(&self) -> &'static str {
        "Compose"
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
