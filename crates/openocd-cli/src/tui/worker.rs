//! The worker: it owns the OpenOCD instance and runs the commands of the UI.
//!
//! The worker takes one [`Command`] at a time and sends one [`Message::Finished`] for
//! each. While it waits for a command, and while it runs a target action, it also reads
//! the feeds of the instance: the notifications, the log and RTT channel 0. Each read is
//! cancel-safe, thus a feed loses no data when a command ends the wait.

use std::time::Duration;

use async_channel::{Receiver, Sender};
use async_net::TcpStream;
use futures_lite::future;
use openocd::client::{Client, ProgramOptions, ResetMode, TypedNotifications};

use super::feeds::Feeds;
use super::pane::targets::Target;
use super::state::{Command, Message, RttSetup};
use crate::cli::Plan;
use crate::failure::{Failure, Kind};
use crate::instance::{Instance, Setup};

/// The time that OpenOCD waits until a target is halted.
const HALT_WAIT: Duration = Duration::from_secs(5);

/// The owner of the OpenOCD instance of the UI.
#[derive(Debug)]
pub struct Worker<'a> {
    /// The binary, the search directories and the time limit for a new instance.
    setup: &'a Setup<'a>,
    /// The queue to the UI.
    messages: Sender<Message>,
    /// The instance. `None` before the first open and after a close.
    instance: Option<Instance>,
    /// The feeds of the instance.
    feeds: Feeds,
    /// The device of the SVD file, for the peripheral pane.
    #[cfg(feature = "svd")]
    pub svd: Option<openocd::svd::Device>,
}

impl<'a> Worker<'a> {
    /// Makes a worker without an instance.
    #[must_use]
    pub fn new(setup: &'a Setup<'a>, messages: Sender<Message>) -> Self {
        Self {
            setup,
            messages,
            instance: None,
            feeds: Feeds::default(),
            #[cfg(feature = "svd")]
            svd: None,
        }
    }

    /// Runs the commands of `commands` until the UI drops the queue.
    ///
    /// # Errors
    ///
    /// None. A failed command is a [`Message::Finished`] with the error text.
    pub async fn run(&mut self, commands: &Receiver<Command>) -> Result<(), Failure> {
        loop {
            let next = async { commands.recv().await.ok() };
            let Some(command) = future::or(next, self.feeds.pump(&self.messages)).await else {
                return Ok(());
            };

            let outcome = self.execute(command).await;
            self.send(Message::Finished(
                outcome.map_err(|failure| failure.message),
            ));
        }
    }

    /// Closes the instance: stops a session, or sends the commands of
    /// [`Instance::at_close`] to an attached instance.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of [`Instance::close`].
    pub async fn close(&mut self) -> Result<(), Failure> {
        self.feeds = Feeds::default();

        match self.instance.take() {
            Some(instance) => instance.close().await,
            None => Ok(()),
        }
    }

    /// Runs one command and returns the text for the status line.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of the command.
    async fn execute(&mut self, command: Command) -> Result<String, Failure> {
        match command {
            Command::Open(plan) => self.open(&plan).await,
            Command::Close => {
                self.close().await?;
                self.send(Message::Closed);
                Ok("closed".to_owned())
            }
            Command::Rtt(setup) => self.rtt(setup).await,
            Command::Peripheral(path) => self.peripheral(&path).await,
            action => {
                let Some(instance) = &self.instance else {
                    return Err(no_instance());
                };

                let work = act(instance, action, &self.messages);
                future::or(work, self.feeds.pump(&self.messages)).await
            }
        }
    }

    /// Closes the current instance and opens the one of `plan`.
    ///
    /// The instance is open when its notification connection is open. A session whose
    /// connection fails is stopped again. A failed target query is not a failure of the
    /// open: the status line tells it.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of the close, of the start or of the notification connection.
    async fn open(&mut self, plan: &Plan) -> Result<String, Failure> {
        if self.instance.is_some() {
            self.close().await?;
            self.send(Message::Closed);
        }

        let instance = Instance::open(plan, self.setup).await?;
        let notifications = match instance.notifications(false).await {
            Ok(notifications) => notifications,
            Err(failure) => {
                // The failure of the connection is the news, not the failure of the stop.
                drop(instance.close().await);
                return Err(failure);
            }
        };

        let started = matches!(plan, Plan::Spawn(_));
        let address = instance.address().to_owned();
        self.feeds.notifications = Some(TypedNotifications::new(notifications));
        self.feeds.log = instance.log_lines();
        self.send(Message::Opened {
            address: address.clone(),
            started,
        });

        let listed = targets(self.instance.insert(instance)).await;
        let opened = if started {
            format!("started OpenOCD, Tcl port {address}")
        } else {
            format!("attached to {address}")
        };

        Ok(match listed {
            Ok(list) => {
                self.send(Message::Targets(list));
                opened
            }
            Err(failure) => format!("{opened}; no target list: {}", failure.message),
        })
    }

    /// Sets up and starts RTT, starts the TCP server for channel 0 and reads it.
    ///
    /// The instance stops the server when it closes.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of a command or of the connection to the port.
    async fn rtt(&mut self, setup: RttSetup) -> Result<String, Failure> {
        let Some(instance) = &self.instance else {
            return Err(no_instance());
        };

        let mut client = instance.client().await?;
        client
            .rtt_setup(setup.address, setup.size, "SEGGER RTT")
            .await?;
        client.rtt_start().await?;
        // The same command text as `Client::rtt_server_stop` sends.
        instance.at_close(format!("rtt server stop {}", setup.port));
        client.rtt_server_start(setup.port, 0).await?;
        self.feeds.rtt = Some(instance.data_stream(setup.port).await?);

        Ok(format!("RTT started, channel 0 on port {}", setup.port))
    }

    /// Reads the registers of `path` and sends their text to the peripheral pane.
    ///
    /// # Errors
    ///
    /// A [`Failure`] without an SVD file or an instance, when the path names nothing,
    /// or when a read fails.
    #[cfg(feature = "svd")]
    async fn peripheral(&self, path: &str) -> Result<String, Failure> {
        let Some(device) = &self.svd else {
            return Err(Failure::new(
                Kind::Usage,
                "start ocdctl tui with --svd FILE",
            ));
        };
        let Some(instance) = &self.instance else {
            return Err(no_instance());
        };

        let mut client = instance.client().await?;
        let text = crate::commands::peripheral::read_text(&mut client, device, path).await?;
        self.send(Message::Peripheral(text));

        Ok(format!("{path} read"))
    }

    /// Refuses the peripheral pane: this build cannot read SVD files. The pane says so.
    ///
    /// # Errors
    ///
    /// Always a usage [`Failure`].
    #[cfg(not(feature = "svd"))]
    fn peripheral(&self, _path: &str) -> std::future::Ready<Result<String, Failure>> {
        let text = "this build of ocdctl has no feature svd";
        self.send(Message::Peripheral(text.to_owned()));

        std::future::ready(Err(Failure::new(Kind::Usage, text)))
    }

    /// Sends a message to the UI.
    fn send(&self, message: Message) {
        send(&self.messages, message);
    }
}

/// Sends a message to the UI. The UI reads until it ends, and then nobody needs it.
pub fn send(messages: &Sender<Message>, message: Message) {
    drop(messages.try_send(message));
}

/// Runs a command that acts on the targets or runs Tcl.
///
/// # Errors
///
/// The [`Failure`] of the connection or of the command.
async fn act(
    instance: &Instance,
    command: Command,
    messages: &Sender<Message>,
) -> Result<String, Failure> {
    let mut client = instance.client().await?;

    match command {
        Command::Halt(name) => {
            client.select_target(&name).await?;
            client.halt(HALT_WAIT).await?;
            Ok(format!("{name} halted"))
        }
        Command::Resume(name) => {
            client.select_target(&name).await?;
            client.resume().await?;
            Ok(format!("{name} resumed"))
        }
        Command::Reset => {
            client.reset(ResetMode::Run).await?;
            Ok("targets reset".to_owned())
        }
        Command::Flash(path) => flash(&mut client, &path).await,
        Command::Tcl(text) => Ok(client.tcl().execute(&text).await?),
        Command::Refresh => {
            send(messages, Message::Targets(query(&mut client).await?));
            Ok("targets updated".to_owned())
        }
        Command::Open(_) | Command::Close | Command::Rtt(_) | Command::Peripheral(_) => Err(
            Failure::new(Kind::Other, "this command is not a target action"),
        ),
    }
}

/// Writes an image to flash, verifies it and resets the targets.
///
/// # Errors
///
/// The [`Failure`] of the write.
async fn flash(client: &mut Client<TcpStream>, path: &str) -> Result<String, Failure> {
    let options = ProgramOptions {
        address: None,
        verify: true,
        reset: true,
    };
    client.program(path, &options).await?;

    Ok(format!("{path}: written, verified, targets reset"))
}

/// Asks the instance for the targets and their states, on a new connection.
///
/// # Errors
///
/// The [`Failure`] of the connection or of a command.
async fn targets(instance: &Instance) -> Result<Vec<Target>, Failure> {
    query(&mut instance.client().await?).await
}

/// Asks OpenOCD for each target, its state and the current target.
///
/// # Errors
///
/// The [`Failure`] of a command.
async fn query(client: &mut Client<TcpStream>) -> Result<Vec<Target>, Failure> {
    let current = client.current_target().await?;
    let mut list = Vec::new();

    for name in client.target_names().await? {
        let state = client.target_state(&name).await?;

        list.push(Target {
            current: current.as_deref() == Some(name.as_str()),
            state: state.name().to_owned(),
            name,
        });
    }

    Ok(list)
}

/// Returns the failure of a command that needs an instance when there is none.
fn no_instance() -> Failure {
    Failure::new(Kind::Other, "no OpenOCD instance")
}
