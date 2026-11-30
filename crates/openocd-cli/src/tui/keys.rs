//! The keys of the UI: one table for the dispatch and for the help window.
//!
//! [`BINDINGS`] maps each key to an [`Action`]. [`on_key`] uses it when no window is
//! open, and the help window lists it, so that the help is always correct. An open
//! window ([`Overlay`]) takes all keys except Ctrl-C.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use openocd::config::{Catalogue, ConfigEntry, ConfigKind};

use super::pane::link::Link;
use super::state::{Command, Overlay, Pane, Picker, Prompt, Purpose, RttSetup, State};
use crate::cli::{Plan, Step, number, number_u32};

/// The first text of the RTT prompt: the start of the RAM of many Cortex-M targets, 32
/// KiB, and a port above the ports of OpenOCD.
const RTT_DEFAULT: &str = "0x20000000 0x8000 19021";

/// What a key does when no window is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// End the UI.
    Quit,
    /// Open the help window.
    Help,
    /// Give the focus to the next pane.
    NextPane,
    /// Give the focus to the pane before.
    PreviousPane,
    /// Move the selection or the text of the focused pane up.
    Up,
    /// Move the selection or the text of the focused pane down.
    Down,
    /// Attach to a running OpenOCD.
    Attach,
    /// Start a session from the selected adapter.
    Start,
    /// Close the instance.
    Close,
    /// Halt the selected target.
    Halt,
    /// Resume the selected target.
    Resume,
    /// Reset all targets.
    Reset,
    /// Write an image to flash.
    Flash,
    /// Run a Tcl command.
    Tcl,
    /// Set up and start RTT.
    Rtt,
    /// Read the registers of a peripheral.
    Peripheral,
}

/// One row of the key table.
#[derive(Debug)]
pub struct Binding {
    /// The keys as the help window shows them.
    pub label: &'static str,
    /// The key codes, each with `true` when it needs the Ctrl key.
    keys: &'static [(KeyCode, bool)],
    /// What the keys do.
    action: Action,
    /// The text of the help window.
    pub help: &'static str,
}

/// The key table.
pub static BINDINGS: [Binding; 16] = [
    bind(
        "q  Ctrl-C",
        &[(KeyCode::Char('q'), false), (KeyCode::Char('c'), true)],
        Action::Quit,
        "quit; a session that ocdctl started stops",
    ),
    bind(
        "?",
        &[(KeyCode::Char('?'), false)],
        Action::Help,
        "show this help",
    ),
    bind(
        "Tab",
        &[(KeyCode::Tab, false)],
        Action::NextPane,
        "focus the next pane",
    ),
    bind(
        "Shift-Tab",
        &[(KeyCode::BackTab, false)],
        Action::PreviousPane,
        "focus the pane before",
    ),
    bind(
        "Up  k",
        &[(KeyCode::Up, false), (KeyCode::Char('k'), false)],
        Action::Up,
        "select up, or scroll to older text",
    ),
    bind(
        "Down  j",
        &[(KeyCode::Down, false), (KeyCode::Char('j'), false)],
        Action::Down,
        "select down, or scroll to newer text",
    ),
    bind(
        "a",
        &[(KeyCode::Char('a'), false)],
        Action::Attach,
        "attach to a running OpenOCD",
    ),
    bind(
        "s",
        &[(KeyCode::Char('s'), false)],
        Action::Start,
        "start OpenOCD for the selected adapter",
    ),
    bind(
        "x",
        &[(KeyCode::Char('x'), false)],
        Action::Close,
        "stop the session, or detach",
    ),
    bind(
        "h",
        &[(KeyCode::Char('h'), false)],
        Action::Halt,
        "halt the selected target",
    ),
    bind(
        "c",
        &[(KeyCode::Char('c'), false)],
        Action::Resume,
        "resume the selected target",
    ),
    bind(
        "r",
        &[(KeyCode::Char('r'), false)],
        Action::Reset,
        "reset all targets (asks first)",
    ),
    bind(
        "f",
        &[(KeyCode::Char('f'), false)],
        Action::Flash,
        "write an image to flash (asks first)",
    ),
    bind(
        "t",
        &[(KeyCode::Char('t'), false)],
        Action::Tcl,
        "run a Tcl command",
    ),
    bind(
        "R",
        &[(KeyCode::Char('R'), false)],
        Action::Rtt,
        "set up and start RTT, show channel 0",
    ),
    bind(
        "p",
        &[(KeyCode::Char('p'), false)],
        Action::Peripheral,
        "read the registers of a peripheral (needs --svd)",
    ),
];

/// Makes one row of the key table.
const fn bind(
    label: &'static str,
    keys: &'static [(KeyCode, bool)],
    action: Action,
    help: &'static str,
) -> Binding {
    Binding {
        label,
        keys,
        action,
        help,
    }
}

/// Returns the action of `key`, if the table has one.
#[must_use]
pub fn action_of(key: KeyEvent) -> Option<Action> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

    BINDINGS
        .iter()
        .find(|binding| binding.keys.contains(&(key.code, ctrl)))
        .map(|binding| binding.action)
}

/// Changes the state for a key press and returns the command for the worker, if any.
pub fn on_key(state: &mut State, key: KeyEvent) -> Option<Command> {
    if action_of(key) == Some(Action::Quit) && key.modifiers.contains(KeyModifiers::CONTROL) {
        state.quit = true;
        return None;
    }

    match state.overlay.take() {
        Some(overlay) => on_overlay(state, overlay, key),
        None => action_of(key).and_then(|action| act(state, action)),
    }
}

/// Runs an action of the key table.
fn act(state: &mut State, action: Action) -> Option<Command> {
    match action {
        Action::Quit => state.quit = true,
        Action::Help => state.overlay = Some(Overlay::Help),
        Action::NextPane | Action::PreviousPane => {
            state.focus = state.focus.cycle(action == Action::PreviousPane);
        }
        Action::Up | Action::Down => move_in_pane(state, action == Action::Up),
        Action::Attach => prompt(state, Purpose::Attach, state.address.clone()),
        Action::Start => start(state),
        _ => return act_on_instance(state, action),
    }

    None
}

/// Runs an action that needs an OpenOCD instance.
fn act_on_instance(state: &mut State, action: Action) -> Option<Command> {
    if state.link == Link::Closed {
        state.say("no OpenOCD instance: press a to attach or s to start one");
        return None;
    }

    match action {
        Action::Close => return Some(state.request(Command::Close)),
        Action::Halt | Action::Resume => return target_command(state, action),
        Action::Reset => {
            state.overlay = Some(Overlay::Confirm {
                question: "Reset all targets? They run after the reset.".to_owned(),
                command: Command::Reset,
            });
        }
        Action::Flash => prompt(state, Purpose::Flash, String::new()),
        Action::Tcl => prompt(state, Purpose::Tcl, String::new()),
        Action::Rtt => prompt(state, Purpose::Rtt, RTT_DEFAULT.to_owned()),
        Action::Peripheral => prompt(state, Purpose::Peripheral, String::new()),
        _ => {}
    }

    None
}

/// Makes the halt or resume command for the selected target.
fn target_command(state: &mut State, action: Action) -> Option<Command> {
    let Some(name) = state.targets.selected_name().map(str::to_owned) else {
        state.say("no target");
        return None;
    };

    let command = if action == Action::Halt {
        Command::Halt(name)
    } else {
        Command::Resume(name)
    };

    Some(state.request(command))
}

/// Moves the selection or the scroll position of the focused pane.
fn move_in_pane(state: &mut State, up: bool) {
    match state.focus {
        Pane::Adapters => state.adapters.select(up),
        Pane::Targets => state.targets.select(up),
        Pane::Log => state.log.lines.scroll(up),
        Pane::Rtt => state.rtt.lines.scroll(up),
        Pane::Peripheral => state.peripheral.lines.scroll(up),
    }
}

/// Opens a prompt with the first text `text`.
fn prompt(state: &mut State, purpose: Purpose, text: String) {
    let fresh = !text.is_empty();
    state.overlay = Some(Overlay::Prompt(Prompt {
        purpose,
        text,
        fresh,
    }));
}

/// Opens the script selection for a session with the selected adapter.
fn start(state: &mut State) {
    let Some(device) = state.adapters.selected_device() else {
        state.say("no USB device to start OpenOCD with");
        return;
    };

    let Some(script) = device.adapter.and_then(|adapter| adapter.interface) else {
        state.say("no interface script is known for this device: start ocdctl with -f");
        return;
    };

    let mut adapter = vec![Step::File(PathBuf::from(script))];

    // The serial number selects one of several equal adapters. With one adapter it is
    // left out: OpenOCD 0.12.0 ends with "buffer overflow detected" for `adapter serial`
    // with a CMSIS-DAP v1 adapter (observed with `c251:f001`).
    let twins = state
        .adapters
        .devices
        .iter()
        .filter(|other| {
            (other.vendor_id, other.product_id) == (device.vendor_id, device.product_id)
        })
        .count();

    if twins > 1
        && let Some(serial) = device.serial.as_deref().filter(|serial| is_plain(serial))
    {
        adapter.push(Step::Command(format!("adapter serial {serial}")));
    }

    state.overlay = Some(Overlay::Picker(Picker {
        adapter,
        query: String::new(),
        selected: 0,
    }));
}

/// Reports if a serial number can go into a Tcl command without quotes.
fn is_plain(serial: &str) -> bool {
    !serial.is_empty()
        && serial
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.:".contains(character))
}

/// Gives a key to the open window.
fn on_overlay(state: &mut State, overlay: Overlay, key: KeyEvent) -> Option<Command> {
    match overlay {
        Overlay::Help => None,
        Overlay::Confirm { command, .. } if key.code == KeyCode::Char('y') => {
            Some(state.request(command))
        }
        Overlay::Confirm { .. } => {
            state.say("cancelled");
            None
        }
        Overlay::Prompt(prompt) => on_prompt(state, prompt, key),
        Overlay::Picker(picker) => on_picker(state, picker, key),
    }
}

/// Changes the text of a prompt, or submits or cancels it.
fn on_prompt(state: &mut State, mut prompt: Prompt, key: KeyEvent) -> Option<Command> {
    match key.code {
        KeyCode::Esc => return None,
        KeyCode::Enter => return submit(state, &prompt),
        KeyCode::Backspace => {
            prompt.text.pop();
        }
        KeyCode::Char(character) => {
            if prompt.fresh {
                prompt.text.clear();
            }

            prompt.text.push(character);
        }
        _ => {}
    }

    prompt.fresh = false;
    state.overlay = Some(Overlay::Prompt(prompt));
    None
}

/// Makes the command for the text of a prompt.
fn submit(state: &mut State, prompt: &Prompt) -> Option<Command> {
    let text = prompt.text.trim().to_owned();

    match prompt.purpose {
        Purpose::Attach => {
            state.address.clone_from(&text);
            Some(state.request(Command::Open(Plan::Attach(text))))
        }
        Purpose::Flash => {
            state.overlay = Some(Overlay::Confirm {
                question: format!(
                    "Write {text} to flash? OpenOCD erases each sector that the image touches, \
                     then verifies the image and resets the targets."
                ),
                command: Command::Flash(text),
            });
            None
        }
        Purpose::Tcl => Some(state.request(Command::Tcl(text))),
        Purpose::Peripheral => Some(state.request(Command::Peripheral(text))),
        Purpose::Rtt => match rtt_setup(&text) {
            Ok(setup) => Some(state.request(Command::Rtt(setup))),
            Err(error) => {
                state.status = error;
                None
            }
        },
    }
}

/// Reads the RTT prompt: the address, the size and the port, with spaces between them.
///
/// # Errors
///
/// A text for the status line when a value is absent or not valid.
pub fn rtt_setup(text: &str) -> Result<RttSetup, String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let [address, size, port] = words.as_slice() else {
        return Err("RTT needs three values: ADDRESS SIZE PORT".to_owned());
    };

    Ok(RttSetup {
        address: number(address)?,
        size: number_u32(size)?,
        port: port
            .parse()
            .map_err(|_| format!("`{port}` is not a TCP port from 1 to 65535"))?,
    })
}

/// Changes the search text or the selection of the script selection, or starts the
/// session.
fn on_picker(state: &mut State, mut picker: Picker, key: KeyEvent) -> Option<Command> {
    match key.code {
        KeyCode::Esc => return None,
        KeyCode::Enter => return pick(state, picker),
        KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
        KeyCode::Down => picker.selected = picker.selected.saturating_add(1),
        KeyCode::Backspace => {
            picker.query.pop();
            picker.selected = 0;
        }
        KeyCode::Char(character) => {
            picker.query.push(character);
            picker.selected = 0;
        }
        _ => {}
    }

    state.overlay = Some(Overlay::Picker(picker));
    None
}

/// Starts a session with the adapter and the selected script.
fn pick(state: &mut State, picker: Picker) -> Option<Command> {
    let Ok(catalogue) = &state.catalogue else {
        return None;
    };

    let Some(entry) = choices(catalogue, &picker.query)
        .get(picker.selected)
        .copied()
    else {
        state.say("no config script matches the search");
        return None;
    };

    let mut steps = picker.adapter;
    steps.push(Step::File(PathBuf::from(entry.name())));

    Some(state.request(Command::Open(Plan::Spawn(steps))))
}

/// Returns the board and target scripts whose names contain `query`, ignoring case.
#[must_use]
pub fn choices<'a>(catalogue: &'a Catalogue, query: &str) -> Vec<&'a ConfigEntry> {
    catalogue
        .search(query)
        .filter(|entry| matches!(entry.kind(), ConfigKind::Board | ConfigKind::Target))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use super::*;
    use crate::tui::pane::adapters::UsbDevice;
    use crate::tui::state::Message;

    /// Makes a state without a catalogue.
    fn state() -> State {
        State::new(Err("no scripts".to_owned()), "127.0.0.1:6666".to_owned())
    }

    /// Sends the keys of `text` to `state` and returns the commands.
    fn type_keys(state: &mut State, text: &str) -> Vec<Command> {
        text.chars()
            .filter_map(|character| {
                let code = match character {
                    '\n' => KeyCode::Enter,
                    '\u{1b}' => KeyCode::Esc,
                    other => KeyCode::Char(other),
                };

                state.update(Message::Key(KeyEvent::from(code)))
            })
            .collect()
    }

    /// Makes a state with an attached instance and one target.
    fn attached() -> State {
        let mut state = state();
        state.update(Message::Opened {
            address: "127.0.0.1:6666".to_owned(),
            started: false,
        });
        state.update(Message::Targets(vec![crate::tui::pane::targets::Target {
            name: "samd21.cpu".to_owned(),
            state: "running".to_owned(),
            current: true,
        }]));

        state
    }

    /// Each binding has a key, and no key is in two bindings.
    #[test]
    fn keys_are_unique() {
        let keys: Vec<_> = BINDINGS.iter().flat_map(|binding| binding.keys).collect();

        for (index, key) in keys.iter().enumerate() {
            assert!(!keys[index + 1..].contains(key), "{key:?} is bound twice");
        }
    }

    /// q and Ctrl-C quit, also from an open window.
    #[test]
    fn quit_keys() {
        let mut plain = state();
        type_keys(&mut plain, "q");
        assert!(plain.quit, "q quits");

        let mut window = state();
        type_keys(&mut window, "a");
        window.update(Message::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )));
        assert!(window.quit, "Ctrl-C quits from a prompt");
    }

    /// The actions on a target need an instance.
    #[test]
    fn actions_need_an_instance() {
        let mut state = state();

        assert_eq!(type_keys(&mut state, "hcrft"), Vec::<Command>::new());
        assert!(
            state.status.starts_with("no OpenOCD instance"),
            "{}",
            state.status
        );
        assert_eq!(state.overlay, None);
    }

    /// Halt and resume act on the selected target.
    #[test]
    fn halt_and_resume_name_the_target() {
        let mut state = attached();

        assert_eq!(
            type_keys(&mut state, "hc"),
            [
                Command::Halt("samd21.cpu".to_owned()),
                Command::Resume("samd21.cpu".to_owned())
            ]
        );
        assert_eq!(state.busy, 2);
    }

    /// Flash needs a path and a yes; another key cancels it.
    #[test]
    fn flash_asks_first() {
        let mut state = attached();

        assert_eq!(type_keys(&mut state, "ffw.elf\n"), Vec::<Command>::new());
        assert!(
            matches!(state.overlay, Some(Overlay::Confirm { .. })),
            "{:?}",
            state.overlay
        );
        assert_eq!(
            type_keys(&mut state, "y"),
            [Command::Flash("fw.elf".to_owned())]
        );

        assert_eq!(type_keys(&mut state, "ffw.elf\nn"), Vec::<Command>::new());
        assert_eq!(state.status, "cancelled");
    }

    /// Reset asks first.
    #[test]
    fn reset_asks_first() {
        let mut state = attached();

        assert_eq!(type_keys(&mut state, "r"), Vec::<Command>::new());
        assert_eq!(type_keys(&mut state, "y"), [Command::Reset]);
    }

    /// The Tcl prompt sends its text, and Escape sends nothing.
    #[test]
    fn tcl_prompt_sends_the_text() {
        let mut state = attached();

        assert_eq!(
            type_keys(&mut state, "tversion\u{1b}"),
            Vec::<Command>::new()
        );
        assert_eq!(state.overlay, None);
        assert_eq!(
            type_keys(&mut state, "tversion\n"),
            [Command::Tcl("version".to_owned())]
        );
    }

    /// The attach prompt starts with the last address and replaces it.
    #[test]
    fn attach_prompt_has_the_address() {
        let mut state = state();
        type_keys(&mut state, "a");

        let Some(Overlay::Prompt(prompt)) = &state.overlay else {
            panic!("no prompt: {:?}", state.overlay);
        };
        assert_eq!(prompt.text, "127.0.0.1:6666");

        assert_eq!(
            type_keys(&mut state, "\n"),
            [Command::Open(Plan::Attach("127.0.0.1:6666".to_owned()))]
        );
    }

    /// A typed address replaces the first text; after that, the keys extend the text.
    #[test]
    fn typed_address_replaces_the_first_text() {
        let mut state = state();

        assert_eq!(
            type_keys(&mut state, "aprobe.local:7000\n"),
            [Command::Open(Plan::Attach("probe.local:7000".to_owned()))]
        );
        assert_eq!(state.address, "probe.local:7000");
    }

    /// The RTT prompt reads three values.
    #[test]
    fn rtt_values_are_checked() {
        assert_eq!(
            rtt_setup("0x20000000 0x8000 19021"),
            Ok(RttSetup {
                address: 0x2000_0000,
                size: 0x8000,
                port: NonZeroU16::new(19021).unwrap(),
            })
        );
        assert!(
            rtt_setup("0x20000000 0x8000").is_err(),
            "the port is absent"
        );
        assert!(
            rtt_setup("0x20000000 0x8000 0").is_err(),
            "port 0 is refused"
        );
        assert!(
            rtt_setup("ram 0x8000 1").is_err(),
            "the address is not a number"
        );
    }

    /// A device without an interface script cannot start a session.
    #[test]
    fn start_needs_a_script() {
        let mut state = state();
        state.update(Message::Devices(Ok(vec![UsbDevice {
            vendor_id: 0x2341,
            product_id: 0x8054,
            manufacturer: None,
            product: None,
            serial: None,
            adapter: None,
        }])));

        type_keys(&mut state, "s");

        assert_eq!(state.overlay, None);
        assert!(
            state.status.contains("no interface script"),
            "{}",
            state.status
        );
    }

    /// Returns a CMSIS-DAP adapter with the serial number `serial`.
    fn dap(serial: &str) -> UsbDevice {
        UsbDevice {
            vendor_id: 0xc251,
            product_id: 0xf001,
            manufacturer: None,
            product: Some("CMSIS-DAP_LU".to_owned()),
            serial: Some(serial.to_owned()),
            adapter: openocd::config::adapters::identify(0xc251, 0xf001, Some("CMSIS-DAP_LU")),
        }
    }

    /// With one adapter of its kind, the script selection gets the interface script only:
    /// OpenOCD 0.12.0 crashes on `adapter serial` with a CMSIS-DAP v1 adapter.
    #[test]
    fn single_adapter_has_no_serial() {
        let mut state = state();
        state.update(Message::Devices(Ok(vec![dap("ABC123")])));

        type_keys(&mut state, "s");

        let Some(Overlay::Picker(picker)) = &state.overlay else {
            panic!("no picker: {:?}", state.overlay);
        };
        assert_eq!(
            picker.adapter,
            [Step::File(PathBuf::from("interface/cmsis-dap.cfg"))]
        );
    }

    /// With two equal adapters, the script selection also gets the serial number.
    #[test]
    fn start_has_the_adapter_steps() {
        let mut state = state();
        state.update(Message::Devices(Ok(vec![dap("ABC123"), dap("XYZ789")])));

        type_keys(&mut state, "s");

        let Some(Overlay::Picker(picker)) = &state.overlay else {
            panic!("no picker: {:?}", state.overlay);
        };
        assert_eq!(
            picker.adapter,
            [
                Step::File(PathBuf::from("interface/cmsis-dap.cfg")),
                Step::Command("adapter serial ABC123".to_owned())
            ]
        );
    }

    /// A serial number with Tcl syntax in it is left out.
    #[test]
    fn serial_numbers_are_plain() {
        assert!(is_plain("066DFF495051717867163327"));
        assert!(!is_plain("a b"));
        assert!(!is_plain("[exit]"));
        assert!(!is_plain(""));
    }
}
