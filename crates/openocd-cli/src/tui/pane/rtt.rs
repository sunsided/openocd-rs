//! The RTT pane: the text of RTT channel 0, after `R` set up and started RTT.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::Paragraph;

use super::{Lines, block};

/// The state of the RTT pane.
#[derive(Debug, Default)]
pub struct Rtt {
    /// The text of the channel, split into lines. Invalid UTF-8 shows as U+FFFD.
    pub lines: Lines,
}

/// Draws the RTT pane.
pub fn render(frame: &mut Frame<'_>, area: Rect, rtt: &Rtt, focused: bool) {
    let frame_block = block("RTT channel 0", focused);
    let height = frame_block.inner(area).height;

    let paragraph = if rtt.lines.is_empty() {
        Paragraph::new("no RTT data: press R to set up and start RTT")
    } else {
        Paragraph::new(rtt.lines.visible(height))
    };

    frame.render_widget(paragraph.block(frame_block), area);
}
