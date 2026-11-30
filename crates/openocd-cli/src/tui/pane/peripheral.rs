//! The peripheral pane: the registers of one peripheral, read by their SVD names.
//!
//! `p` asks for a peripheral or a register path, for example `PORT` or `DSU.DID`. The
//! worker reads each register that is safe to read (`ReadPolicy::SafeOnly`) and decodes
//! its fields. It needs the feature `svd` and `--svd FILE`.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::Paragraph;

use super::{Lines, block};

/// The state of the peripheral pane.
#[derive(Debug, Default)]
pub struct Peripheral {
    /// The text of the last read: one line for each register and each field.
    pub lines: Lines,
}

impl Peripheral {
    /// Replaces the text with the result of a new read.
    pub fn replace(&mut self, text: &str) {
        self.lines = Lines::default();
        self.lines.push_text(text.trim_end());
    }
}

/// Draws the peripheral pane.
pub fn render(frame: &mut Frame<'_>, area: Rect, peripheral: &Peripheral, focused: bool) {
    let frame_block = block("Peripheral registers (SVD)", focused);
    let height = frame_block.inner(area).height;

    let paragraph = if peripheral.lines.is_empty() {
        Paragraph::new("press p and a peripheral name; needs the feature svd and --svd FILE")
    } else {
        Paragraph::new(peripheral.lines.visible(height))
    };

    frame.render_widget(paragraph.block(frame_block), area);
}
