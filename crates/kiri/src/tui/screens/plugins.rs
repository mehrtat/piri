//! Plugins: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Plugins {}

impl Screen for Plugins {
    fn id(&self) -> &'static str {
        "plugins"
    }
    fn title(&self) -> &'static str {
        "Plugins"
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
