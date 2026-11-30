//! The log pane: the log lines of a session that the UI started.
//!
//! An attached OpenOCD writes its log somewhere else, and the pane then says so.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::Paragraph;

use super::{Lines, block};

/// The state of the log pane.
#[derive(Debug, Default)]
pub struct Log {
    /// The log lines.
    pub lines: Lines,
}

/// Draws the log pane. `started` is `true` when the instance is a session of the UI.
pub fn render(frame: &mut Frame<'_>, area: Rect, log: &Log, started: bool, focused: bool) {
    let frame_block = block("OpenOCD log", focused);
    let height = frame_block.inner(area).height;

    let paragraph = if log.lines.is_empty() && !started {
        Paragraph::new("only a session that ocdctl started has a log here")
    } else {
        Paragraph::new(log.lines.visible(height))
    };

    frame.render_widget(paragraph.block(frame_block), area);
}
