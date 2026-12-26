//! Builds: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Builds {}

impl Screen for Builds {
    fn id(&self) -> &'static str {
        "builds"
    }
    fn title(&self) -> &'static str {
        "Builds"
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
