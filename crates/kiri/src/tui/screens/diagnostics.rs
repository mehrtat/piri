//! Diagnostics: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Diagnostics {}

impl Screen for Diagnostics {
    fn id(&self) -> &'static str {
        "diagnostics"
    }
    fn title(&self) -> &'static str {
        "Diagnostics"
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
