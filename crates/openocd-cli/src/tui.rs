//! `ocdctl tui`: an interactive terminal UI.
//!
//! The UI shows the USB adapters of this computer, the OpenOCD instance, its targets
//! with their states, the log of a session and the output of RTT channel 0. It attaches
//! to a running OpenOCD or starts a session from a selected adapter and a config script.
//! With an SVD file, it reads and decodes the registers of a peripheral.
//! It halts, resumes and resets targets, writes images to flash and runs Tcl commands.
//! Flash and reset ask for a confirmation first.
//!
//! - [`state`] has the state, the messages and the commands. It does no I/O.
//! - [`keys`] has the key table and the reaction to each key.
//! - [`view`] draws the state; [`pane`] has one module for each pane.
//! - [`worker`] owns the OpenOCD instance and runs the commands; [`feeds`] reads its
//!   notifications, its log and RTT.
//! - [`usb`] lists the USB devices again after each hot-plug event.
//! - [`screen`] has the terminal and the test mode.
//!
//! ```mermaid
//! flowchart LR
//!     keys[terminal keys] --> ui[UI loop: State::update, view::draw]
//!     usb[usb::watch] -- Message --> ui
//!     ui -- Command --> worker[Worker]
//!     worker -- Message --> ui
//!     worker -- Tcl-RPC --> openocd[OpenOCD]
//!     openocd -- notifications, log, RTT --> worker
//! ```
//!
//! # Decisions
//!
//! Checked in November 2026.
//!
//! - **UI stack:** `ratatui` 0.30.2 with its crossterm backend, and `crossterm` 0.29
//!   for the key events. ratatui 0.30.2 declares Rust 1.88, crossterm 0.29 Rust 1.63;
//!   both have the licence MIT, and `cargo deny --all-features check` passes. ratatui
//!   is used without its default features: only `crossterm_0_29`, which also selects
//!   the crossterm version, so that the tree has one crossterm. The feature `tui` adds
//!   about 60 crates; the default build gets none of them.
//! - **No runtime:** crossterm's `EventStream` (feature `event-stream`) is a
//!   `futures-core` stream that a crossterm thread wakes. It needs no tokio. The UI
//!   loop, the worker and the USB watch are three futures on the main thread under
//!   `async_io::block_on`, joined with `futures_lite::future::or`, as the other
//!   commands of the tool are. `cargo tree -i tokio --features tui` finds no tokio.
//! - **One state, pure rendering:** each source sends a [`state::Message`] into one
//!   unbounded queue, and only [`state::State::update`] changes the state. The UI
//!   gives [`state::Command`] values to the worker through a second unbounded queue.
//!   Unbounded queues cannot block the one thread; the text panes keep at most
//!   [`pane::MAX_LINES`] lines. [`view::draw`] is a function of the state only.
//! - **USB:** `nusb` 0.2.9 (Rust 1.85, Apache-2.0 OR MIT, no C code, no unsafe code in
//!   this crate) lists the devices and has hot-plug events on Linux, macOS and Windows.
//!   It is already in the lock file through `probe-rs`.
//! - **Adapter table:** in the library, as [`openocd::config::adapters`]. It is
//!   std-only and has no USB dependency, so that the MCP server and a future
//!   `ocdctl adapters --usb` can use it. The USB enumeration stays here.
//! - **Target states:** a query when an instance opens, then the notifications. A state
//!   notification does not name its target; with more than one target, the UI asks
//!   OpenOCD for the states again after it (an event, not a poll).
//! - **Confirmation:** flash and reset ask first. Halt and resume do not change memory
//!   and do not ask.
//! - **Peripherals:** with the feature `svd` and `--svd FILE`, `p` reads the registers
//!   of a peripheral with `ReadPolicy::SafeOnly` and decodes their fields. The read does
//!   not halt the target. Without the feature, the pane says what it needs.
//! - **Test mode:** the hidden option `--keys` draws on ratatui's `TestBackend`, takes
//!   the keys from its text and prints the last screen. The smoke tests use it, so
//!   they need no pseudo-terminal and no extra dev-dependency.
//!
//! # End
//!
//! The UI ends with `q` or the key Ctrl-C, with the exit code 0. The terminal is in raw
//! mode, thus Ctrl-C is a key and not a signal. A signal from outside, for example
//! `SIGTERM`, ends the UI with the exit code 130. In each case, the UI restores the
//! terminal first and then stops a session that it started, as the other commands do.
//! A panic restores the terminal through the panic hook of ratatui. `--json` changes
//! only the error report after the end.

pub mod feeds;
pub mod keys;
pub mod pane;
pub mod screen;
pub mod state;
pub mod usb;
pub mod view;
pub mod worker;

use std::fmt::Display;

use async_channel::{Receiver, Sender};
use clap::Args;
use futures_lite::future;
use openocd::config::Catalogue;
use ratatui::Terminal;
use ratatui::backend::Backend;

use crate::cli::{DEFAULT_ADDRESS, Options, Plan};
use crate::commands::discovery::search_path;
use crate::failure::{Failure, Kind};
use crate::instance::Setup;
use crate::interrupt::Interrupt;

use self::screen::{Input, Screen};
use self::state::{Command, Message, State};
use self::worker::Worker;

/// The arguments of `tui`.
#[derive(Debug, Args)]
pub struct TuiArgs {
    /// Test mode: draw on a screen in memory, take these keys and print the last screen
    ///
    /// Each character is one key; a tab is Tab, a line end is Enter and U+001B is
    /// Escape. The UI takes a key when no command is in progress, and ends after the
    /// last key.
    #[arg(long, value_name = "KEYS", hide = true)]
    pub keys: Option<String>,

    /// The SVD file of the chip, for the peripheral pane (key p)
    #[cfg(feature = "svd")]
    #[arg(long, value_name = "FILE")]
    pub svd: Option<std::path::PathBuf>,
}

/// The queues between the UI, the worker and the USB watch.
#[derive(Debug)]
struct Queues {
    /// The UI gives commands to the worker here.
    commands: Sender<Command>,
    /// The worker takes the commands here.
    jobs: Receiver<Command>,
    /// The worker and the USB watch send messages here.
    sender: Sender<Message>,
    /// The UI takes the messages here.
    messages: Receiver<Message>,
}

/// Runs the UI until the user ends it or a signal arrives. Then it restores the terminal
/// and stops a session that it started.
///
/// The instance of `plan` opens first. A failure to open it is shown in the UI.
///
/// # Errors
///
/// The first [`Failure`] in this order, as with the other commands: the failure of the
/// UI (no terminal, a terminal error or a signal), then the failure of the terminal
/// restore, then the failure of the stop.
pub async fn run(
    plan: &Plan,
    setup: &Setup<'_>,
    options: &Options,
    arguments: &TuiArgs,
) -> Result<(), Failure> {
    let mut interrupt = Interrupt::install()?;
    let (commands, jobs) = async_channel::unbounded();
    let (sender, messages) = async_channel::unbounded();
    let queues = Queues {
        commands,
        jobs,
        sender,
        messages,
    };
    let mut state = State::new(catalogue(options), attach_address(plan));
    let mut worker = Worker::new(setup, queues.sender.clone());

    #[cfg(feature = "svd")]
    if let Some(path) = &arguments.svd {
        worker.svd =
            Some(openocd::svd::Device::load(path).map_err(|error| {
                Failure::new(Kind::Usage, format!("{}: {error}", path.display()))
            })?);
    }

    give(&queues.commands, state.request(Command::Open(plan.clone())));

    let (mut screen, mut input) = Screen::open(arguments.keys.as_deref())?;
    let result = match &mut screen {
        Screen::Terminal(terminal) => {
            let work = tasks(terminal, &mut input, &mut state, &mut worker, &queues);
            interrupt.guard(Box::pin(work)).await
        }
        Screen::Test(terminal) => {
            let work = tasks(terminal, &mut input, &mut state, &mut worker, &queues);
            interrupt.guard(Box::pin(work)).await
        }
    };
    let restored = screen.close();

    // A second signal drops this future, and the dropped session kills OpenOCD.
    let closed = interrupt.guard(Box::pin(worker.close())).await;

    // `and` keeps the first error: the failure of the UI comes before the others.
    result.and(restored).and(closed)
}

/// Reads the config scripts for a new session. The error is a text for the UI.
fn catalogue(options: &Options) -> Result<Catalogue, String> {
    Catalogue::scan(&search_path(options)).map_err(|error| error.to_string())
}

/// Returns the address that the attach prompt shows first.
fn attach_address(plan: &Plan) -> String {
    match plan {
        Plan::Attach(address) => address.clone(),
        Plan::Spawn(_) => DEFAULT_ADDRESS.to_owned(),
    }
}

/// Gives a command to the worker. The worker reads until the UI ends.
fn give(commands: &Sender<Command>, command: Command) {
    drop(commands.try_send(command));
}

/// Runs the UI loop, the worker and the USB watch until the UI loop ends.
///
/// # Errors
///
/// The [`Failure`] of the terminal.
async fn tasks<B>(
    terminal: &mut Terminal<B>,
    input: &mut Input,
    state: &mut State,
    worker: &mut Worker<'_>,
    queues: &Queues,
) -> Result<(), Failure>
where
    B: Backend,
    B::Error: Display,
{
    let ui = ui(terminal, input, state, queues);
    let background = future::or(worker.run(&queues.jobs), usb::watch(&queues.sender));

    future::or(ui, background).await
}

/// Draws the state, waits for a key or a message, and changes the state, until the
/// state asks for the end.
///
/// # Errors
///
/// The [`Failure`] of the terminal.
async fn ui<B>(
    terminal: &mut Terminal<B>,
    input: &mut Input,
    state: &mut State,
    queues: &Queues,
) -> Result<(), Failure>
where
    B: Backend,
    B::Error: Display,
{
    loop {
        terminal
            .draw(|frame| view::draw(frame, state))
            .map_err(|error| Failure::new(Kind::Other, format!("the terminal failed: {error}")))?;

        let message = async { Ok(queues.messages.recv().await.ok()) };
        let first = future::or(input.next(state.is_idle()), message).await?;

        // The queue can hold more messages. One screen shows all of them.
        let pending = std::iter::from_fn(|| queues.messages.try_recv().ok());

        for message in first.into_iter().chain(pending) {
            if let Some(command) = state.update(message) {
                give(&queues.commands, command);
            }
        }

        if state.quit {
            return Ok(());
        }
    }
}
