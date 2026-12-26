//! Registries: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Registries {}

impl Screen for Registries {
    fn id(&self) -> &'static str {
        "registries"
    }
    fn title(&self) -> &'static str {
        "Registries"
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
