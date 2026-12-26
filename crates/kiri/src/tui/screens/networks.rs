//! Networks: not written yet.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::Value;

use super::{Ctx, Screen, Theme, placeholder};

#[derive(Debug, Default)]
pub struct Networks {
    count: Option<usize>,
}

impl Screen for Networks {
    fn id(&self) -> &'static str {
        "networks"
    }
    fn title(&self) -> &'static str {
        "Networks"
    }
    fn on_event(&mut self, kind: &str, event: &Value, _ctx: &mut Ctx) {
        if kind == "lists" {
            self.count = event["networks"].as_array().map(Vec::len);
        }
    }
    fn count(&self) -> Option<usize> {
        self.count
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        placeholder(area, buf, theme, focused, self.title());
    }
}
