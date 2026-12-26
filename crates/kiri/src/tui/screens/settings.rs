//! Settings: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Settings {}

impl Screen for Settings {
    fn id(&self) -> &'static str {
        "settings"
    }
    fn title(&self) -> &'static str {
        "Settings"
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
