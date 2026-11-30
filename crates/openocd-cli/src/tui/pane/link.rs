//! The OpenOCD pane: the link to the instance that the UI talks to.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::Paragraph;

use super::block;

/// The OpenOCD instance of the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// No instance: the UI has not opened one, or it closed it.
    Closed,
    /// An instance at this address.
    Open {
        /// The address of the Tcl port.
        address: String,
        /// `true` for a session that the UI started and stops at its end.
        started: bool,
    },
}

impl Link {
    /// Reports if the UI started the instance itself.
    #[must_use]
    pub const fn is_started(&self) -> bool {
        matches!(self, Self::Open { started: true, .. })
    }
}

/// Draws the OpenOCD pane. `busy` is the number of commands in progress.
pub fn render(frame: &mut Frame<'_>, area: Rect, link: &Link, busy: usize) {
    let mut lines = match link {
        Link::Closed => vec![
            Line::raw("no instance"),
            Line::raw("a: attach   s: start from the selected adapter"),
        ],
        Link::Open { address, started } => vec![
            Line::raw(if *started {
                "session started by ocdctl"
            } else {
                "attached"
            }),
            Line::raw(format!("Tcl port {address}")),
        ],
    };

    if busy > 0 {
        lines.push(Line::raw(format!("{busy} command(s) in progress")));
    }

    frame.render_widget(Paragraph::new(lines).block(block("OpenOCD", false)), area);
}
