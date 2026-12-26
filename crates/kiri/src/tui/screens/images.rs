//! Images: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::Value;

use super::{Ctx, Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Images {
    count: Option<usize>,
}

impl Screen for Images {
    fn id(&self) -> &'static str {
        "images"
    }
    fn title(&self) -> &'static str {
        "Images"
    }
    fn on_event(&mut self, kind: &str, event: &Value, _ctx: &mut Ctx) {
        if kind == "lists" {
            self.count = event["images"].as_array().map(Vec::len);
        }
    }
    fn count(&self) -> Option<usize> {
        self.count
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
