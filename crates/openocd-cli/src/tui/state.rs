//! The state of the UI, the messages that change it and the commands that it gives.
//!
//! [`State::update`] is the only function that changes the state after the start. It
//! takes one [`Message`] and returns the [`Command`] for the worker, if the message
//! needs one. It does no I/O, thus the tests run it without a terminal and without
//! OpenOCD.

use std::num::NonZeroU16;

use crossterm::event::KeyEvent;
use openocd::client::{TargetState, TypedNotification};
use openocd::config::Catalogue;

use super::keys;
use super::pane::adapters::{Adapters, UsbDevice};
use super::pane::link::Link;
use super::pane::log::Log;
use super::pane::peripheral::Peripheral;
use super::pane::rtt::Rtt;
use super::pane::targets::{Target, Targets};
use crate::cli::{Plan, Step};

/// A pane that can have the keyboard focus, in the sequence of the Tab key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    /// The USB adapters.
    Adapters,
    /// The targets.
    Targets,
    /// The OpenOCD log.
    Log,
    /// The RTT output.
    Rtt,
    /// The peripheral registers.
    Peripheral,
}

impl Pane {
    /// The panes in the sequence of the Tab key.
    const ALL: [Self; 5] = [
        Self::Adapters,
        Self::Targets,
        Self::Log,
        Self::Peripheral,
        Self::Rtt,
    ];

    /// Returns the pane after this one, or before it when `back` is `true`.
    #[must_use]
    pub fn cycle(self, back: bool) -> Self {
        let count = Self::ALL.len();
        let index = Self::ALL.iter().position(|pane| *pane == self).unwrap_or(0);
        let step = if back { count.saturating_sub(1) } else { 1 };
        let next = index.saturating_add(step).checked_rem(count).unwrap_or(0);

        Self::ALL.get(next).copied().unwrap_or(self)
    }
}

/// What the worker must do. The worker sends one [`Message::Finished`] for each command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Close the current instance, then attach or start a session as the plan says.
    Open(Plan),
    /// Close the current instance: stop a session, or forget an attached instance.
    Close,
    /// Ask OpenOCD for the targets and their states again.
    Refresh,
    /// Halt the target with this name.
    Halt(String),
    /// Resume the target with this name.
    Resume(String),
    /// Reset all targets and let them run.
    Reset,
    /// Write the image file at this path to flash, verify it and reset the targets.
    Flash(String),
    /// Run this Tcl command.
    Tcl(String),
    /// Set up and start RTT, and show channel 0.
    Rtt(RttSetup),
    /// Read the registers of this peripheral or register path from the SVD file.
    Peripheral(String),
}

/// Where RTT looks for its control block, and the TCP port for channel 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RttSetup {
    /// The address at which the search starts.
    pub address: u64,
    /// The number of bytes to search.
    pub size: u32,
    /// The TCP port on the computer of OpenOCD for channel 0.
    pub port: NonZeroU16,
}

/// One thing that occurred: a key, a USB change, or news from the worker.
#[derive(Debug)]
pub enum Message {
    /// A key press.
    Key(KeyEvent),
    /// The end of the scripted keys of the test mode. The UI ends.
    Quit,
    /// The current list of USB devices, or the reason why there is none.
    Devices(Result<Vec<UsbDevice>, String>),
    /// An OpenOCD instance is open at this address. `started` is `true` for a session.
    Opened {
        /// The address of the Tcl port.
        address: String,
        /// `true` when the UI started OpenOCD itself.
        started: bool,
    },
    /// The instance is closed.
    Closed,
    /// The targets and their states, from a query.
    Targets(Vec<Target>),
    /// A notification of OpenOCD.
    Notification(TypedNotification),
    /// One line of the OpenOCD log.
    Log(String),
    /// Bytes from RTT channel 0.
    Rtt(Vec<u8>),
    /// The text of a peripheral read.
    Peripheral(String),
    /// A text for the status line that is not the end of a command.
    Note(String),
    /// The end of one command: a result text, or the error text.
    Finished(Result<String, String>),
}

/// A window above the panes that takes the keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overlay {
    /// The key list.
    Help,
    /// A line of text for a command.
    Prompt(Prompt),
    /// A yes or no question before a destructive command.
    Confirm {
        /// The question.
        question: String,
        /// The command for the answer yes.
        command: Command,
    },
    /// The selection of a config script for a new session.
    Picker(Picker),
}

/// What a prompt asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// The address of a running OpenOCD.
    Attach,
    /// The path of an image file for flash.
    Flash,
    /// A Tcl command.
    Tcl,
    /// The RTT search range and the port.
    Rtt,
    /// A peripheral or a register path of the SVD file.
    Peripheral,
}

/// A line of text that the user types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// What the text is for.
    pub purpose: Purpose,
    /// The text so far.
    pub text: String,
    /// `true` while the text is the first text of the prompt. The first typed character
    /// then replaces the text instead of extending it.
    pub fresh: bool,
}

/// The selection of a board or target script for a new session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picker {
    /// The steps for the adapter: its interface script and its serial number.
    pub adapter: Vec<Step>,
    /// The search text. The case is ignored.
    pub query: String,
    /// The index of the selected script in the search result.
    pub selected: usize,
}

/// All that the UI shows.
#[derive(Debug)]
pub struct State {
    /// The USB adapters pane.
    pub adapters: Adapters,
    /// The OpenOCD instance pane.
    pub link: Link,
    /// The targets pane.
    pub targets: Targets,
    /// The log pane.
    pub log: Log,
    /// The RTT pane.
    pub rtt: Rtt,
    /// The peripheral pane.
    pub peripheral: Peripheral,
    /// The pane with the keyboard focus.
    pub focus: Pane,
    /// The window above the panes, if one is open.
    pub overlay: Option<Overlay>,
    /// The text of the status line.
    pub status: String,
    /// The number of commands that the worker did not finish.
    pub busy: usize,
    /// `true` when a state notification came while a command was in progress. The UI
    /// asks for the target states again when the worker is idle.
    pub stale: bool,
    /// The last error of the commands since the worker was last idle. A later result
    /// does not hide it.
    pub error: Option<String>,
    /// `true` when the UI must end.
    pub quit: bool,
    /// The config scripts for a new session, or the reason why there are none.
    pub catalogue: Result<Catalogue, String>,
    /// The address that the attach prompt shows first.
    pub address: String,
}

impl State {
    /// Makes the state of a UI that has no instance yet.
    #[must_use]
    pub fn new(catalogue: Result<Catalogue, String>, address: String) -> Self {
        Self {
            adapters: Adapters::default(),
            link: Link::Closed,
            targets: Targets::default(),
            log: Log::default(),
            rtt: Rtt::default(),
            peripheral: Peripheral::default(),
            focus: Pane::Adapters,
            overlay: None,
            status: "press ? for the keys".to_owned(),
            busy: 0,
            stale: false,
            error: None,
            quit: false,
            catalogue,
            address,
        }
    }

    /// Changes the state for `message` and returns the command for the worker, if any.
    pub fn update(&mut self, message: Message) -> Option<Command> {
        match message {
            Message::Key(key) => keys::on_key(self, key),
            Message::Quit => {
                self.quit = true;
                None
            }
            Message::Devices(devices) => {
                self.adapters.replace(devices);
                None
            }
            Message::Opened { address, started } => {
                self.opened(address, started);
                None
            }
            Message::Closed => {
                self.link = Link::Closed;
                self.forget_instance();
                None
            }
            Message::Targets(targets) => {
                self.targets.replace(targets);
                None
            }
            Message::Notification(notification) => self.notified(notification),
            Message::Log(line) => {
                self.log.lines.push_line(line);
                None
            }
            Message::Rtt(bytes) => {
                self.rtt.lines.push_text(&String::from_utf8_lossy(&bytes));
                None
            }
            Message::Peripheral(text) => {
                self.peripheral.replace(&text);
                None
            }
            Message::Note(text) => {
                self.status = text;
                None
            }
            Message::Finished(outcome) => self.finished(outcome),
        }
    }

    /// Counts `command` as given to the worker and returns it.
    pub fn request(&mut self, command: Command) -> Command {
        self.busy = self.busy.saturating_add(1);

        command
    }

    /// Shows `text` in the status line.
    pub fn say(&mut self, text: &str) {
        text.clone_into(&mut self.status);
    }

    /// Reports if the worker has finished all commands.
    #[must_use]
    pub const fn is_idle(&self) -> bool {
        self.busy == 0
    }

    /// Shows a new instance. The targets and the RTT output of the instance before are
    /// gone.
    fn opened(&mut self, address: String, started: bool) {
        self.link = Link::Open { address, started };
        self.forget_instance();
    }

    /// Clears what belongs to the instance before: the targets, RTT and the registers.
    fn forget_instance(&mut self) {
        self.targets = Targets::default();
        self.rtt = Rtt::default();
        self.peripheral = Peripheral::default();
        self.stale = false;
    }

    /// Applies a notification to the targets.
    ///
    /// A state notification does not name its target. With one target, the state is the
    /// state of that target. With more targets, the UI asks OpenOCD for all states.
    fn notified(&mut self, notification: TypedNotification) -> Option<Command> {
        let state = match notification {
            TypedNotification::TargetState(state) => state,
            TypedNotification::TargetEvent(event) => {
                self.targets.last_event = Some(event.name().to_owned());
                return None;
            }
            TypedNotification::TargetReset(mode) => {
                self.targets.last_event = Some(format!("reset {}", mode.name()));
                return None;
            }
            _ => return None,
        };

        self.set_state(&state)
    }

    /// Sets the state of the only target, or asks for all states.
    ///
    /// A target list that a command in progress asks for can be older than the
    /// notification. While the worker is busy, the UI thus marks the states as stale and
    /// asks again when the worker is idle.
    fn set_state(&mut self, state: &TargetState) -> Option<Command> {
        if !self.is_idle() {
            self.stale = true;
        }

        match self.targets.list.as_mut_slice() {
            [] => None,
            [only] => {
                state.name().clone_into(&mut only.state);
                None
            }
            _ if self.stale => None,
            _ => Some(self.request(Command::Refresh)),
        }
    }

    /// Shows the end of a command in the status line, and asks for the target states
    /// when they are stale and the worker is idle.
    ///
    /// An error stays visible until the worker is idle: a later result shows it too.
    fn finished(&mut self, outcome: Result<String, String>) -> Option<Command> {
        self.busy = self.busy.saturating_sub(1);
        self.status = match (outcome, &self.error) {
            (Err(text), _) => {
                self.error = Some(text.clone());
                format!("error: {text}")
            }
            (Ok(text), Some(error)) => format!("{text} (earlier error: {error})"),
            (Ok(text), None) => text,
        };

        if !self.is_idle() {
            return None;
        }

        self.error = None;

        if !self.stale || self.targets.list.is_empty() {
            self.stale = false;
            return None;
        }

        self.stale = false;
        Some(self.request(Command::Refresh))
    }
}

#[cfg(test)]
mod tests {
    use openocd::client::{ResetMode, TargetEvent};

    use super::*;

    /// Makes a state without a catalogue.
    pub fn state() -> State {
        State::new(Err("no scripts".to_owned()), "127.0.0.1:6666".to_owned())
    }

    /// Makes a target row.
    pub fn target(name: &str, state: &str) -> Target {
        Target {
            name: name.to_owned(),
            state: state.to_owned(),
            current: false,
        }
    }

    /// Tab goes through all panes and back.
    #[test]
    fn panes_cycle_both_ways() {
        let mut pane = Pane::Adapters;

        for expected in [
            Pane::Targets,
            Pane::Log,
            Pane::Peripheral,
            Pane::Rtt,
            Pane::Adapters,
        ] {
            pane = pane.cycle(false);
            assert_eq!(pane, expected);
        }

        for expected in [
            Pane::Rtt,
            Pane::Peripheral,
            Pane::Log,
            Pane::Targets,
            Pane::Adapters,
        ] {
            pane = pane.cycle(true);
            assert_eq!(pane, expected);
        }
    }

    /// A state notification during a command makes the states stale, and the UI asks
    /// for them when the worker is idle again.
    #[test]
    fn notification_while_busy_refreshes_later() {
        let mut state = state();
        state.update(Message::Targets(vec![
            target("a", "running"),
            target("b", "running"),
        ]));
        state.request(Command::Halt("a".to_owned()));

        let during = state.update(Message::Notification(TypedNotification::TargetState(
            TargetState::Halted,
        )));
        assert_eq!(during, None, "no second query while the worker is busy");
        assert!(state.stale, "the states are stale");

        let after = state.update(Message::Finished(Ok("a halted".to_owned())));
        assert_eq!(after, Some(Command::Refresh));
        assert!(!state.stale, "the refresh is requested once");
        assert_eq!(state.busy, 1);
    }

    /// An error stays in the status line when a later command of the same batch works.
    #[test]
    fn earlier_error_stays_visible() {
        let mut state = state();
        state.request(Command::Tcl("bogus".to_owned()));
        state.request(Command::Refresh);

        state.update(Message::Finished(Err("invalid command".to_owned())));
        state.update(Message::Finished(Ok("targets updated".to_owned())));
        assert_eq!(
            state.status,
            "targets updated (earlier error: invalid command)"
        );

        state.request(Command::Refresh);
        state.update(Message::Finished(Ok("targets updated".to_owned())));
        assert_eq!(
            state.status, "targets updated",
            "an idle worker forgets the error"
        );
    }

    /// A state notification changes the only target, and no query is necessary.
    #[test]
    fn state_notification_updates_one_target() {
        let mut state = state();
        state.update(Message::Targets(vec![target("samd21.cpu", "running")]));

        let command = state.update(Message::Notification(TypedNotification::TargetState(
            TargetState::Halted,
        )));

        assert_eq!(command, None);
        assert_eq!(state.targets.list[0].state, "halted");
        assert!(state.is_idle(), "no command was given");
    }

    /// With two targets, a state notification asks for all states.
    #[test]
    fn state_notification_with_two_targets_refreshes() {
        let mut state = state();
        state.update(Message::Targets(vec![
            target("a", "running"),
            target("b", "running"),
        ]));

        let command = state.update(Message::Notification(TypedNotification::TargetState(
            TargetState::Halted,
        )));

        assert_eq!(command, Some(Command::Refresh));
        assert_eq!(state.busy, 1);
    }

    /// Events and resets are shown as the last event.
    #[test]
    fn events_are_remembered() {
        let mut state = state();

        state.update(Message::Notification(TypedNotification::TargetEvent(
            TargetEvent::Halted,
        )));
        assert_eq!(state.targets.last_event.as_deref(), Some("halted"));

        state.update(Message::Notification(TypedNotification::TargetReset(
            ResetMode::Init,
        )));
        assert_eq!(state.targets.last_event.as_deref(), Some("reset init"));
    }

    /// The end of a command counts down and shows the result or the error.
    #[test]
    fn finished_commands_count_down() {
        let mut state = state();
        state.request(Command::Reset);
        state.request(Command::Refresh);

        state.update(Message::Finished(Ok("reset".to_owned())));
        assert_eq!((state.busy, state.status.as_str()), (1, "reset"));

        state.update(Message::Finished(Err("lost".to_owned())));
        assert_eq!((state.busy, state.status.as_str()), (0, "error: lost"));

        state.update(Message::Finished(Ok("extra".to_owned())));
        assert_eq!(state.busy, 0, "the count does not go below zero");
    }

    /// A new instance clears the targets and the RTT output, and a close clears the link.
    #[test]
    fn open_and_close_change_the_link() {
        let mut state = state();
        state.update(Message::Targets(vec![target("a", "halted")]));
        state.update(Message::Rtt(b"hello\n".to_vec()));

        state.update(Message::Opened {
            address: "127.0.0.1:4444".to_owned(),
            started: true,
        });

        assert!(state.targets.list.is_empty(), "targets are cleared");
        assert!(state.rtt.lines.is_empty(), "RTT output is cleared");
        assert_eq!(
            state.link,
            Link::Open {
                address: "127.0.0.1:4444".to_owned(),
                started: true
            }
        );

        state.update(Message::Targets(vec![target("a", "halted")]));
        state.update(Message::Rtt(b"hello\n".to_vec()));
        state.update(Message::Peripheral("PORT.DIR = 0x0".to_owned()));

        state.update(Message::Closed);
        assert_eq!(state.link, Link::Closed);
        assert!(state.targets.list.is_empty(), "targets are cleared");
        assert!(state.rtt.lines.is_empty(), "RTT output is cleared");
        assert!(state.peripheral.lines.is_empty(), "registers are cleared");
    }
}
