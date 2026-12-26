//! Machines: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Machines {}

impl Screen for Machines {
    fn id(&self) -> &'static str {
        "machines"
    }
    fn title(&self) -> &'static str {
        "Machines"
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
