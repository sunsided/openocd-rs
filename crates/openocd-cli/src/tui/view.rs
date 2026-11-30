//! The screen: the layout of the panes, the status line and the windows above them.
//!
//! [`draw`] is a pure function of the [`State`]. The tests draw on the `TestBackend` of
//! ratatui and compare the text.
//!
//! ```text
//! +-USB adapters---------------------------------+
//! +-OpenOCD-------------+-OpenOCD log------------+
//! +-Targets-------------+                        |
//! |                     +-Peripheral registers---+
//! |                     |                        |
//! +-RTT channel 0--------------------------------+
//!  status line
//! ```

use openocd::config::Catalogue;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Clear, List, ListState, Paragraph, Wrap};

use super::keys::{BINDINGS, choices};
use super::pane::{adapters, link, log, peripheral, rtt, targets};
use super::state::{Overlay, Pane, Picker, Prompt, Purpose, State};

/// The largest number of rows that the adapters pane takes, frame included.
const ADAPTER_ROWS: u16 = 9;

/// The number of rows of the RTT pane, frame included.
const RTT_ROWS: u16 = 8;

/// Draws the complete screen for `state`.
pub fn draw(frame: &mut Frame<'_>, state: &State) {
    let device_rows = u16::try_from(state.adapters.devices.len()).unwrap_or(u16::MAX);
    let [usb, middle, rtt_area, status] = Layout::vertical([
        Constraint::Length(device_rows.saturating_add(3).min(ADAPTER_ROWS)),
        Constraint::Fill(1),
        Constraint::Length(RTT_ROWS),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(45), Constraint::Fill(1)]).areas(middle);
    let [link_area, targets_area] =
        Layout::vertical([Constraint::Length(5), Constraint::Fill(1)]).areas(left);
    let [log_area, peripheral_area] =
        Layout::vertical([Constraint::Fill(1), Constraint::Fill(1)]).areas(right);
    let focus = |pane| state.focus == pane;

    adapters::render(frame, usb, &state.adapters, focus(Pane::Adapters));
    link::render(frame, link_area, &state.link, state.busy);
    targets::render(frame, targets_area, &state.targets, focus(Pane::Targets));
    log::render(
        frame,
        log_area,
        &state.log,
        state.link.is_started(),
        focus(Pane::Log),
    );
    peripheral::render(
        frame,
        peripheral_area,
        &state.peripheral,
        focus(Pane::Peripheral),
    );
    rtt::render(frame, rtt_area, &state.rtt, focus(Pane::Rtt));
    status_line(frame, status, state);

    if let Some(overlay) = &state.overlay {
        draw_overlay(frame, overlay, &state.catalogue);
    }
}

/// Draws the status line: the last result and the hint for the help.
fn status_line(frame: &mut Frame<'_>, area: Rect, state: &State) {
    let [text, hint] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(8)]).areas(area);

    frame.render_widget(Paragraph::new(state.status.as_str()), text);
    frame.render_widget(Line::raw("? help").right_aligned(), hint);
}

/// Draws an open window in the middle of the screen.
fn draw_overlay(frame: &mut Frame<'_>, overlay: &Overlay, catalogue: &Result<Catalogue, String>) {
    match overlay {
        Overlay::Help => help(frame),
        Overlay::Prompt(prompt) => prompt_window(frame, prompt),
        Overlay::Confirm { question, .. } => {
            let area = centered(frame.area(), 60, 6);
            let text = vec![
                Line::raw(question.as_str()),
                Line::raw(""),
                Line::raw("y: yes   other key: no"),
            ];

            window(
                frame,
                area,
                "Confirm",
                Paragraph::new(text).wrap(Wrap { trim: true }),
            );
        }
        Overlay::Picker(picker) => picker_window(frame, picker, catalogue),
    }
}

/// Draws the help window from the key table.
fn help(frame: &mut Frame<'_>) {
    let rows = u16::try_from(BINDINGS.len())
        .unwrap_or(u16::MAX)
        .saturating_add(4);
    let area = centered(frame.area(), 64, rows);
    let mut lines: Vec<Line<'_>> = BINDINGS
        .iter()
        .map(|binding| Line::raw(format!("{:<11} {}", binding.label, binding.help)))
        .collect();
    lines.push(Line::raw(""));
    lines.push(Line::raw("Any key closes this help."));

    window(frame, area, "Keys", Paragraph::new(lines));
}

/// Draws a prompt with its question and its text.
fn prompt_window(frame: &mut Frame<'_>, prompt: &Prompt) {
    let question = match prompt.purpose {
        Purpose::Attach => "Attach to OpenOCD at HOST:PORT (Tcl port)",
        Purpose::Flash => "Image file to write to flash (path on the computer of OpenOCD)",
        Purpose::Tcl => "Tcl command",
        Purpose::Rtt => "RTT: ADDRESS SIZE PORT (search range, TCP port for channel 0)",
        Purpose::Peripheral => {
            "Peripheral or register of the SVD file, for example PORT or DSU.DID"
        }
    };
    let text = vec![
        Line::raw(question),
        Line::styled(
            format!("> {}_", prompt.text),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        Line::raw("Enter: accept   Esc: cancel"),
    ];

    window(
        frame,
        centered(frame.area(), 70, 5),
        "Input",
        Paragraph::new(text),
    );
}

/// Draws the script selection: the search text and the matching scripts.
fn picker_window(frame: &mut Frame<'_>, picker: &Picker, catalogue: &Result<Catalogue, String>) {
    let area = centered(frame.area(), 70, 20);
    frame.render_widget(Clear, area);

    let block = Block::bordered().title(" Board or target script ");
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [search, list_area] =
        Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).areas(inner);
    let search_text = format!("search: {}_   (Enter: start, Esc: cancel)", picker.query);
    frame.render_widget(Paragraph::new(search_text), search);

    let names: Vec<String> = match catalogue {
        Ok(catalogue) => choices(catalogue, &picker.query)
            .iter()
            .map(|entry| entry.name().to_owned())
            .collect(),
        Err(error) => vec![format!("no config scripts: {error}")],
    };
    let list = List::new(names).highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    let mut selection = ListState::default().with_selected(Some(picker.selected));

    frame.render_stateful_widget(list, list_area, &mut selection);
}

/// Clears `area` and draws `content` in a frame with `title`.
fn window(frame: &mut Frame<'_>, area: Rect, title: &str, content: Paragraph<'_>) {
    frame.render_widget(Clear, area);
    frame.render_widget(
        content.block(Block::bordered().title(format!(" {title} "))),
        area,
    );
}

/// Returns a rectangle of `width` by `height` in the middle of `area`, at most `area`.
fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [row] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(area);
    let [cell] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(row);

    cell
}

/// Returns the text of a buffer, one line for each row, without spaces at the line ends.
#[must_use]
pub fn text(buffer: &Buffer) -> String {
    let width = usize::from(buffer.area.width).max(1);

    let mut text = String::new();

    for row in buffer.content.chunks(width) {
        let line: String = row.iter().map(ratatui::buffer::Cell::symbol).collect();
        text.push_str(line.trim_end());
        text.push('\n');
    }

    text
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::tui::pane::adapters::UsbDevice;
    use crate::tui::pane::targets::Target;
    use crate::tui::state::Message;

    /// Draws `state` on a test terminal of 100 by 30 cells and returns the text.
    fn screen(state: &State) -> String {
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| draw(frame, state)).unwrap();

        text(terminal.backend().buffer())
    }

    /// Makes the state of the board setup: the adapter, the board and one halted target.
    fn board() -> State {
        let mut state = State::new(Err("no scripts".to_owned()), "127.0.0.1:6666".to_owned());
        let device = |vendor_id, product_id, product: &str| UsbDevice {
            vendor_id,
            product_id,
            manufacturer: Some("ARM".to_owned()),
            product: Some(product.to_owned()),
            serial: Some("0001A0000000".to_owned()),
            adapter: openocd::config::adapters::identify(vendor_id, product_id, Some(product)),
        };

        state.update(Message::Devices(Ok(vec![
            device(0x2341, 0x8054, "Arduino MKR WiFi 1010"),
            device(0xc251, 0xf001, "CMSIS-DAP_LU"),
        ])));
        state.update(Message::Opened {
            address: "127.0.0.1:46900".to_owned(),
            started: false,
        });
        state.update(Message::Targets(vec![Target {
            name: "at91samd21g18.cpu".to_owned(),
            state: "halted".to_owned(),
            current: true,
        }]));
        state.update(Message::Rtt(b"boot\nready\n".to_vec()));

        state
    }

    /// The main screen has each pane with its content.
    #[test]
    fn main_screen_has_all_panes() {
        let text = screen(&board());

        for expected in [
            "USB adapters",
            "c251:f001",
            "CMSIS-DAP_LU",
            "interface/cmsis-dap.cfg",
            "2341:8054",
            "Tcl port 127.0.0.1:46900",
            "at91samd21g18.cpu",
            "halted",
            "only a session that ocdctl started has a log here",
            "RTT channel 0",
            "ready",
            "? help",
        ] {
            assert!(text.contains(expected), "{expected} is not in:\n{text}");
        }

        let adapter = text.find("c251:f001").unwrap();
        let board = text.find("2341:8054").unwrap();
        assert!(adapter < board, "the known adapter is first:\n{text}");
    }

    /// The help window lists each key of the table.
    #[test]
    fn help_lists_each_key() {
        let mut state = board();
        state.overlay = Some(Overlay::Help);
        let text = screen(&state);

        for binding in &BINDINGS {
            assert!(
                text.contains(binding.help),
                "{} is not in:\n{text}",
                binding.help
            );
        }
    }

    /// The confirmation window shows the question and the answers.
    #[test]
    fn confirmation_shows_the_question() {
        let mut state = board();
        state.overlay = Some(Overlay::Confirm {
            question: "Write fw.elf to flash?".to_owned(),
            command: crate::tui::state::Command::Flash("fw.elf".to_owned()),
        });
        let text = screen(&state);

        assert!(text.contains("Write fw.elf to flash?"), "{text}");
        assert!(text.contains("y: yes"), "{text}");
    }

    /// Without an instance, the OpenOCD pane tells how to get one.
    #[test]
    fn closed_link_shows_the_keys() {
        let mut state = board();
        state.update(Message::Closed);
        let text = screen(&state);

        assert!(text.contains("no instance"), "{text}");
        assert!(text.contains("a: attach"), "{text}");
    }

    /// The text of a buffer has one line for each row.
    #[test]
    fn text_has_one_line_for_each_row() {
        let buffer = Buffer::with_lines(["ab  ", "c   "]);

        assert_eq!(text(&buffer), "ab\nc\n");
    }
}
