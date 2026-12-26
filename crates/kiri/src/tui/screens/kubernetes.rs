//! Kubernetes: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Kubernetes {}

impl Screen for Kubernetes {
    fn id(&self) -> &'static str {
        "kubernetes"
    }
    fn title(&self) -> &'static str {
        "Kubernetes"
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
