//! MCP: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Mcp {}

impl Screen for Mcp {
    fn id(&self) -> &'static str {
        "mcp"
    }
    fn title(&self) -> &'static str {
        "MCP"
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
