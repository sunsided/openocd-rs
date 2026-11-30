//! The targets pane: each target with its state.
//!
//! A query fills the list when an instance opens. After that, the notifications of
//! OpenOCD change the states; the UI does not poll.

use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Row, Table, TableState};

use super::block;

/// One target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The name that OpenOCD gives the target.
    pub name: String,
    /// The state, as OpenOCD names it.
    pub state: String,
    /// `true` for the current target of OpenOCD.
    pub current: bool,
}

/// The state of the targets pane.
#[derive(Debug, Default)]
pub struct Targets {
    /// The targets, in the sequence of their creation.
    pub list: Vec<Target>,
    /// The index of the selected target. Halt and resume act on it.
    pub selected: usize,
    /// The name of the last target event or reset, from the notifications.
    pub last_event: Option<String>,
}

impl Targets {
    /// Replaces the list. The selection goes to the current target of OpenOCD.
    pub fn replace(&mut self, list: Vec<Target>) {
        self.selected = list.iter().position(|target| target.current).unwrap_or(0);
        self.list = list;
    }

    /// Moves the selection one row up, or down when `up` is `false`.
    pub fn select(&mut self, up: bool) {
        let last = self.list.len().saturating_sub(1);

        self.selected = if up {
            self.selected.saturating_sub(1)
        } else {
            self.selected.saturating_add(1).min(last)
        };
    }

    /// Returns the name of the selected target.
    #[must_use]
    pub fn selected_name(&self) -> Option<&str> {
        self.list
            .get(self.selected)
            .map(|target| target.name.as_str())
    }
}

/// Draws the targets pane.
pub fn render(frame: &mut Frame<'_>, area: Rect, targets: &Targets, focused: bool) {
    let rows = targets.list.iter().map(|target| {
        Row::new([
            target.name.clone(),
            target.state.clone(),
            if target.current { "*" } else { "" }.to_owned(),
        ])
    });
    let event = targets.last_event.as_deref().unwrap_or("none");
    let title = format!("Targets (last event: {event})");
    let widths = [
        Constraint::Fill(1),
        Constraint::Length(13),
        Constraint::Length(7),
    ];
    let table = Table::new(rows, widths)
        .header(Row::new(["TARGET", "STATE", "CURRENT"]))
        .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED))
        .block(block(&title, focused));
    let mut selection = TableState::new().with_selected(Some(targets.selected));

    frame.render_stateful_widget(table, area, &mut selection);
}
