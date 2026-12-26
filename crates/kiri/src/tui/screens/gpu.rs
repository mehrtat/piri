//! GPU: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Gpu {}

impl Screen for Gpu {
    fn id(&self) -> &'static str {
        "gpu"
    }
    fn title(&self) -> &'static str {
        "GPU"
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
