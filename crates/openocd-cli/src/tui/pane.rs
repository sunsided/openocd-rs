//! The panes of the UI. Each pane has its state and its render function in one module.
//!
//! - [`adapters`]: the USB devices, the known adapters first.
//! - [`link`]: the OpenOCD instance, attached or started.
//! - [`targets`]: the targets and their states.
//! - [`log`]: the log of a session.
//! - [`rtt`]: the output of RTT channel 0.
//! - [`peripheral`]: the registers of a peripheral, from an SVD file.

pub mod adapters;
pub mod link;
pub mod log;
pub mod peripheral;
pub mod rtt;
pub mod targets;

use std::collections::VecDeque;

use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::Block;

/// The largest number of lines that a text pane keeps. The oldest line goes first.
pub const MAX_LINES: usize = 2000;

/// Returns the frame of a pane, with a bold title when the pane has the focus.
#[must_use]
pub fn block(title: &str, focused: bool) -> Block<'_> {
    let style = if focused {
        Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        Style::new()
    };

    Block::bordered().title(Line::styled(format!(" {title} "), style))
}

/// The lines of a text pane, with a scroll position.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Lines {
    /// The lines, the oldest first. At most [`MAX_LINES`].
    rows: VecDeque<String>,
    /// `true` when the last line has no line end yet, and the next text continues it.
    open: bool,
    /// The number of lines between the last line and the bottom line of the view.
    /// Zero shows the newest lines.
    pub back: usize,
}

impl Lines {
    /// Adds a complete line.
    pub fn push_line(&mut self, line: String) {
        self.open = false;
        self.push(line);
    }

    /// Adds text that can contain line ends. Text without a line end at its end stays
    /// open, and the next text continues it.
    pub fn push_text(&mut self, text: &str) {
        for (index, part) in text.split('\n').enumerate() {
            let continues = index == 0 && self.open;

            match self.rows.back_mut() {
                Some(last) if continues => last.push_str(part.trim_end_matches('\r')),
                _ => self.push(part.trim_end_matches('\r').to_owned()),
            }
        }

        // `split` gives an empty last part after a line end, and that part is the open line.
        self.open = true;
    }

    /// Reports if the pane has no lines.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() || self.rows.iter().all(String::is_empty)
    }

    /// Scrolls one line to older text, or to newer text when `older` is `false`.
    pub fn scroll(&mut self, older: bool) {
        self.back = if older {
            self.back
                .saturating_add(1)
                .min(self.rows.len().saturating_sub(1))
        } else {
            self.back.saturating_sub(1)
        };
    }

    /// Returns the lines that fit in `height` rows, with the scroll position applied.
    #[must_use]
    pub fn visible(&self, height: u16) -> Vec<Line<'_>> {
        let end = self.rows.len().saturating_sub(self.back);
        let start = end.saturating_sub(usize::from(height));

        self.rows
            .range(start..end)
            .map(|line| Line::raw(line.as_str()))
            .collect()
    }

    /// Adds one line and drops the oldest when the pane is full.
    fn push(&mut self, line: String) {
        if self.rows.len() >= MAX_LINES {
            self.rows.pop_front();
        }

        self.rows.push_back(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the text of the visible lines.
    fn text(lines: &Lines, height: u16) -> Vec<String> {
        lines
            .visible(height)
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    /// Text without a line end continues in the next text, and `\r` is removed.
    #[test]
    fn text_joins_parts_of_lines() {
        let mut lines = Lines::default();
        lines.push_text("hel");
        lines.push_text("lo\r\nwor");
        lines.push_text("ld\n");

        assert_eq!(text(&lines, 10), ["hello", "world", ""]);
    }

    /// The number of lines has a limit, and the oldest lines go first.
    #[test]
    fn lines_have_a_limit() {
        let mut lines = Lines::default();

        for number in 0..MAX_LINES + 5 {
            lines.push_line(number.to_string());
        }

        assert_eq!(text(&lines, 1), [(MAX_LINES + 4).to_string()]);
        assert_eq!(lines.rows.front().map(String::as_str), Some("5"));
    }

    /// The scroll position moves to older lines and stops at the oldest one.
    #[test]
    fn scroll_stops_at_the_ends() {
        let mut lines = Lines::default();
        for line in ["a", "b", "c"] {
            lines.push_line(line.to_owned());
        }

        lines.scroll(true);
        assert_eq!(text(&lines, 1), ["b"]);

        for _ in 0..5 {
            lines.scroll(true);
        }
        assert_eq!(text(&lines, 1), ["a"]);

        for _ in 0..5 {
            lines.scroll(false);
        }
        assert_eq!(text(&lines, 2), ["b", "c"]);
    }
}
