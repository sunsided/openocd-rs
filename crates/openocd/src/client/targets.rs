//! Targets and run control.

use std::time::Duration;

use futures_lite::io::{AsyncRead, AsyncWrite};

use super::quote::word;
use super::{Client, Error};
use crate::tcl::parse_list;

/// The target state, as OpenOCD names it.
///
/// The names are the table `nvp_target_state` in `src/target/target.c` of OpenOCD
/// 0.12.0. `unknown` was observed, the other names are from the source.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TargetState {
    /// `unknown`: OpenOCD does not know the state, for example before the examination.
    Unknown,

    /// `running`: the target runs code.
    Running,

    /// `halted`: the target is stopped and the debugger controls it.
    Halted,

    /// `reset`: the target is held in reset.
    Reset,

    /// `debug-running`: the target runs code that the debugger started, for example a
    /// flash algorithm.
    DebugRunning,

    /// A state name that this version of the crate does not know. The value is the name.
    Other(String),
}

impl TargetState {
    /// Converts a state name of OpenOCD. An unknown name gives [`TargetState::Other`].
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        match name {
            "unknown" => Self::Unknown,
            "running" => Self::Running,
            "halted" => Self::Halted,
            "reset" => Self::Reset,
            "debug-running" => Self::DebugRunning,
            other => Self::Other(other.to_owned()),
        }
    }

    /// Returns the name that OpenOCD uses for the state.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Unknown => "unknown",
            Self::Running => "running",
            Self::Halted => "halted",
            Self::Reset => "reset",
            Self::DebugRunning => "debug-running",
            Self::Other(name) => name,
        }
    }
}

/// The reset mode: what a target does after a reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResetMode {
    /// `run`: the target runs after the reset.
    Run,

    /// `halt`: the target halts directly after the reset.
    Halt,

    /// `init`: the target halts, then OpenOCD runs the `reset-init` event of the target.
    Init,
}

impl ResetMode {
    /// Converts a reset mode name of OpenOCD. Returns `None` for other names.
    ///
    /// OpenOCD also has the name `unknown`. It is not a mode that a caller can request,
    /// thus it gives `None`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "run" => Some(Self::Run),
            "halt" => Some(Self::Halt),
            "init" => Some(Self::Init),
            _ => None,
        }
    }

    /// Returns the name that OpenOCD uses for the mode.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Halt => "halt",
            Self::Init => "init",
        }
    }
}

/// The byte order of a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Endian {
    /// `little`: the least significant byte is at the lowest address.
    Little,

    /// `big`: the most significant byte is at the lowest address.
    Big,
}

/// Fixed properties of a target.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TargetProperties {
    /// The target type, for example `cortex_m`. The command `target types` lists them.
    pub target_type: String,

    /// The byte order of the target.
    pub endian: Endian,
}

impl<S> Client<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Returns the names of all targets, in the order of their creation.
    ///
    /// Sends `target names`. The reply is a Tcl list. Observed on OpenOCD 0.12.0: `t.cpu`
    /// with one target, an empty text without a target.
    ///
    /// # Errors
    ///
    /// [`Error::UnexpectedReply`] when the reply is not a Tcl list. See [`Error`] for the
    /// other errors.
    pub async fn target_names(&mut self) -> Result<Vec<String>, Error> {
        self.run_list("target names").await
    }

    /// Returns the name of the current target of this connection.
    ///
    /// Sends `target current`. Observed on OpenOCD 0.12.0: the name, or an empty text
    /// without a target. An empty text gives `None`.
    ///
    /// # Errors
    ///
    /// See [`Error`].
    pub async fn current_target(&mut self) -> Result<Option<String>, Error> {
        let reply = self.run("target current").await?;
        let name = reply.trim();

        Ok((!name.is_empty()).then(|| name.to_owned()))
    }

    /// Makes `name` the current target of this connection.
    ///
    /// Sends `targets <name>`. Observed on OpenOCD 0.12.0: an empty reply for a target
    /// that exists. For an unknown name, the return code `-4` and a text that starts with
    /// `Target: <name> is unknown`, which gives [`Error::Command`].
    ///
    /// # Errors
    ///
    /// See [`Error`].
    pub async fn select_target(&mut self, name: &str) -> Result<(), Error> {
        let command = format!("targets {}", word(name)?);
        self.run(&command).await?;

        Ok(())
    }

    /// Returns the state of the target `name`.
    ///
    /// Sends `<name> curstate`. Observed on OpenOCD 0.12.0: `unknown` for a `testee`
    /// target. The other names are from the source, see [`TargetState`].
    ///
    /// The value is the state that OpenOCD saw in its last poll. The command does not
    /// poll the target.
    ///
    /// # Errors
    ///
    /// [`Error::UnknownCommand`] when no target has this name. See [`Error`] for the other
    /// errors.
    pub async fn target_state(&mut self, name: &str) -> Result<TargetState, Error> {
        let command = format!("{} curstate", word(name)?);
        let reply = self.run(&command).await?;

        Ok(TargetState::from_name(reply.trim()))
    }

    /// Returns the type and the byte order of the target `name`.
    ///
    /// Sends one request: `list [<name> cget -type] [<name> cget -endian]`. Observed on
    /// OpenOCD 0.12.0: `testee little`.
    ///
    /// # Errors
    ///
    /// - [`Error::UnknownCommand`] when no target has this name.
    /// - [`Error::UnexpectedReply`] when the reply is not a list of two elements, or the
    ///   byte order is not `little` or `big`.
    /// - See [`Error`] for the other errors.
    pub async fn target_properties(&mut self, name: &str) -> Result<TargetProperties, Error> {
        let name = word(name)?;
        let command = format!("list [{name} cget -type] [{name} cget -endian]");
        let reply = self.run(&command).await?;

        parse_properties(&reply).ok_or_else(|| Error::unexpected(&command, &reply))
    }

    /// Halts the current target and waits until it is halted.
    ///
    /// Sends `halt <milliseconds>`. With a `wait` of zero, OpenOCD requests the halt and
    /// does not wait. A `wait` below one millisecond counts as zero. The request holds the
    /// command connection for up to `wait`.
    ///
    /// From the source of OpenOCD 0.12.0 (`handle_halt_command`), not observed: the reply
    /// is empty. A target that does not halt in time gives the return code `-4` without a
    /// text, thus [`Error::NoDetail`].
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when `wait` is longer than `i32::MAX` milliseconds. See
    /// [`Error`] for the other errors.
    pub async fn halt(&mut self, wait: Duration) -> Result<(), Error> {
        let command = format!("halt {}", milliseconds(wait)?);
        self.run(&command).await?;

        Ok(())
    }

    /// Resumes the current target at its current program counter.
    ///
    /// Sends `resume`. From the source of OpenOCD 0.12.0 (`handle_resume_command`), not
    /// observed: the reply is empty, and the command does not wait for the new state.
    ///
    /// OpenOCD 0.12.0 ends itself when a `testee` target gets this command. Observed.
    ///
    /// # Errors
    ///
    /// See [`Error`].
    pub async fn resume(&mut self) -> Result<(), Error> {
        self.run("resume").await?;

        Ok(())
    }

    /// Runs one instruction on the current target.
    ///
    /// Sends `step`. From the source of OpenOCD 0.12.0 (`handle_step_command`), not
    /// observed: the reply is empty. The target must be halted.
    ///
    /// # Errors
    ///
    /// [`Error::TargetNotHalted`] when OpenOCD gives the return code for it. See [`Error`]
    /// for the other errors.
    pub async fn step(&mut self) -> Result<(), Error> {
        self.run("step").await?;

        Ok(())
    }

    /// Resets all targets.
    ///
    /// Sends `reset run`, `reset halt` or `reset init`. The command acts on each target,
    /// not only on the current target. It returns when the reset sequence is complete,
    /// thus the request can hold the command connection for seconds.
    ///
    /// From the source of OpenOCD 0.12.0 (`handle_reset_command`, and the Tcl procedure
    /// `ocd_process_reset` in `src/target/startup.tcl`), not observed. The reply text is
    /// not specified and this method drops it.
    ///
    /// # Errors
    ///
    /// See [`Error`].
    pub async fn reset(&mut self, mode: ResetMode) -> Result<(), Error> {
        let command = format!("reset {}", mode.name());
        self.run(&command).await?;

        Ok(())
    }

    /// Waits until the target `name` is in `state`, for `timeout` at most.
    ///
    /// Sends `<name> arp_waitstate <state> <milliseconds>`. OpenOCD polls the target until
    /// the state matches. The request holds the command connection for up to `timeout`,
    /// because Tcl-RPC handles one request at a time. Use a second connection for work
    /// that must not wait.
    ///
    /// Observed on OpenOCD 0.12.0: a state that does not come gives the return code `1`
    /// and the text `target: t.cpu wait halted fails (-4) unknown`. A state name that
    /// OpenOCD does not know gives a text that lists the names. From the source
    /// (`jim_target_wait_state`), not observed: the reply is empty on success.
    ///
    /// # Errors
    ///
    /// - [`Error::StateNotReached`] when the target is not in the state after `timeout`.
    /// - [`Error::UnknownCommand`] when no target has this name.
    /// - [`Error::InvalidArgument`] when `timeout` is longer than `i32::MAX` milliseconds.
    /// - See [`Error`] for the other errors.
    pub async fn wait_for_state(
        &mut self,
        name: &str,
        state: &TargetState,
        timeout: Duration,
    ) -> Result<(), Error> {
        let command = format!(
            "{} arp_waitstate {} {}",
            word(name)?,
            word(state.name())?,
            milliseconds(timeout)?
        );
        self.run(&command).await?;

        Ok(())
    }
}

/// Reads the reply `<type> <endian>` of [`Client::target_properties`].
fn parse_properties(reply: &str) -> Option<TargetProperties> {
    let elements = parse_list(reply).ok()?;
    let [target_type, endian] = elements.as_slice() else {
        return None;
    };

    let endian = match endian.as_str() {
        "little" => Endian::Little,
        "big" => Endian::Big,
        _ => return None,
    };

    Some(TargetProperties {
        target_type: target_type.clone(),
        endian,
    })
}

/// Converts a duration to the whole milliseconds that OpenOCD reads.
///
/// OpenOCD keeps the value in a C `int`, thus the limit is `i32::MAX`.
///
/// # Errors
///
/// [`Error::InvalidArgument`] when the duration is longer than `i32::MAX` milliseconds.
fn milliseconds(duration: Duration) -> Result<i32, Error> {
    i32::try_from(duration.as_millis()).map_err(|_| Error::InvalidArgument {
        reason: "the duration is longer than i32::MAX milliseconds",
    })
}

#[cfg(test)]
mod tests {
    use super::super::testing::{assert_sent, block_on, scripted};
    use super::*;

    /// Each known state name converts to its variant and back.
    #[test]
    fn state_names_round_trip() {
        for name in ["unknown", "running", "halted", "reset", "debug-running"] {
            let state = TargetState::from_name(name);

            assert!(!matches!(state, TargetState::Other(_)), "{name}");
            assert_eq!(state.name(), name);
        }

        let other = TargetState::from_name("tap-disabled");
        assert_eq!(other, TargetState::Other("tap-disabled".to_owned()));
        assert_eq!(other.name(), "tap-disabled");
    }

    /// Each reset mode converts to its name and back. `unknown` is not a mode.
    #[test]
    fn reset_mode_names_round_trip() {
        for mode in [ResetMode::Run, ResetMode::Halt, ResetMode::Init] {
            assert_eq!(ResetMode::from_name(mode.name()), Some(mode));
        }

        assert_eq!(ResetMode::from_name("unknown"), None);
    }

    /// The observed replies for the list and the current target.
    #[test]
    fn names_and_current_target() {
        let mut client = scripted(None, &["0 t.cpu", "0 a.cpu0 a.cpu1", "0 ", "0 t.cpu", "0 "]);

        assert_eq!(block_on(client.target_names()).unwrap(), ["t.cpu"]);
        assert_eq!(
            block_on(client.target_names()).unwrap(),
            ["a.cpu0", "a.cpu1"]
        );
        assert_eq!(
            block_on(client.target_names()).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            block_on(client.current_target()).unwrap().as_deref(),
            Some("t.cpu")
        );
        assert_eq!(block_on(client.current_target()).unwrap(), None);

        assert_sent(
            client,
            &[
                "target names",
                "target names",
                "target names",
                "target current",
                "target current",
            ],
        );
    }

    /// A reply to `target names` that is not a list is refused.
    #[test]
    fn malformed_target_names() {
        let mut client = scripted(None, &["0 \"open"]);

        assert!(matches!(
            block_on(client.target_names()),
            Err(Error::UnexpectedReply { .. })
        ));
        assert_sent(client, &["target names"]);
    }

    /// The target name goes into the command as a quoted word.
    #[test]
    fn select_and_state() {
        let mut client = scripted(
            None,
            &[
                "0 ",
                "0 unknown",
                "0 halted\n",
                "0 new-state",
                "1 NONE invalid command name \"nosuch\"",
            ],
        );

        block_on(client.select_target("t.cpu")).unwrap();
        assert_eq!(
            block_on(client.target_state("t.cpu")).unwrap(),
            TargetState::Unknown
        );
        assert_eq!(
            block_on(client.target_state("t.cpu")).unwrap(),
            TargetState::Halted
        );
        assert_eq!(
            block_on(client.target_state("t.cpu")).unwrap(),
            TargetState::Other("new-state".to_owned())
        );
        assert!(matches!(
            block_on(client.target_state("nosuch")),
            Err(Error::UnknownCommand { .. })
        ));

        assert_sent(
            client,
            &[
                "targets \"t.cpu\"",
                "\"t.cpu\" curstate",
                "\"t.cpu\" curstate",
                "\"t.cpu\" curstate",
                "\"nosuch\" curstate",
            ],
        );
    }

    /// A target name cannot add a command, and a frame byte is refused before a send.
    #[test]
    fn target_name_is_not_a_script() {
        let mut client = scripted(None, &["1 NONE invalid command name \"x; shutdown\""]);

        assert!(matches!(
            block_on(client.target_state("x; shutdown [exit] $y")),
            Err(Error::UnknownCommand { .. })
        ));
        assert!(matches!(
            block_on(client.select_target("a\u{1a}b")),
            Err(Error::InvalidArgument { .. })
        ));

        assert_sent(client, &[r#""x; shutdown \[exit\] \$y" curstate"#]);
    }

    /// The observed reply for the properties, and replies with a wrong shape.
    #[test]
    fn properties() {
        let mut client = scripted(None, &["0 testee little", "0 cortex_m big"]);

        assert_eq!(
            block_on(client.target_properties("t.cpu")).unwrap(),
            TargetProperties {
                target_type: "testee".to_owned(),
                endian: Endian::Little,
            }
        );
        assert_eq!(
            block_on(client.target_properties("t.cpu")).unwrap().endian,
            Endian::Big
        );
        assert_sent(
            client,
            &[
                "list [\"t.cpu\" cget -type] [\"t.cpu\" cget -endian]",
                "list [\"t.cpu\" cget -type] [\"t.cpu\" cget -endian]",
            ],
        );

        for reply in ["0 ", "0 testee", "0 testee middle", "0 a b c", "0 {a"] {
            let mut client = scripted(None, &[reply]);

            assert!(
                matches!(
                    block_on(client.target_properties("t.cpu")),
                    Err(Error::UnexpectedReply { .. })
                ),
                "{reply}"
            );
        }
    }

    /// Run control sends the plain commands, with the time in milliseconds.
    #[test]
    fn run_control_commands() {
        let mut client = scripted(None, &["0 ", "0 ", "0 ", "0 ", "0 ", "0 ", "0 "]);

        block_on(client.halt(Duration::ZERO)).unwrap();
        block_on(client.halt(Duration::from_millis(1500))).unwrap();
        block_on(client.resume()).unwrap();
        block_on(client.step()).unwrap();
        block_on(client.reset(ResetMode::Run)).unwrap();
        block_on(client.reset(ResetMode::Halt)).unwrap();
        block_on(client.reset(ResetMode::Init)).unwrap();

        assert_sent(
            client,
            &[
                "halt 0",
                "halt 1500",
                "resume",
                "step",
                "reset run",
                "reset halt",
                "reset init",
            ],
        );
    }

    /// The return codes of OpenOCD for run control failures give typed errors.
    #[test]
    fn run_control_failures() {
        let mut client = scripted(None, &["-304 NONE ", "-311 NONE ", "-4 NONE "]);

        assert!(matches!(
            block_on(client.step()),
            Err(Error::TargetNotHalted { .. })
        ));
        assert!(matches!(
            block_on(client.resume()),
            Err(Error::TargetNotExamined { .. })
        ));
        assert!(matches!(
            block_on(client.halt(Duration::from_millis(10))),
            Err(Error::NoDetail { code: -4 })
        ));
        assert_sent(client, &["step", "resume", "halt 10"]);
    }

    /// Upstream master and the Espressif fork give the return code `1` and the code in
    /// `errorCode`. The typed errors are the same as on 0.12.0.
    #[test]
    fn run_control_failures_with_error_code() {
        let mut client = scripted(
            None,
            &[
                "1 {OpenOCD -304} Error: [t.cpu] not halted",
                "1 {OpenOCD -311} ",
                "1 {OpenOCD -4} ",
            ],
        );

        assert!(matches!(
            block_on(client.step()),
            Err(Error::TargetNotHalted { message }) if message == "Error: [t.cpu] not halted"
        ));
        assert!(matches!(
            block_on(client.resume()),
            Err(Error::TargetNotExamined { .. })
        ));
        assert!(matches!(
            block_on(client.halt(Duration::from_millis(10))),
            Err(Error::NoDetail { code: -4 })
        ));
        assert_sent(client, &["step", "resume", "halt 10"]);
    }

    /// The wait command carries the state name and the timeout. The observed failure
    /// text gives `StateNotReached`.
    #[test]
    fn wait_for_state_command_and_timeout() {
        let mut client = scripted(
            None,
            &["0 ", "1 NONE target: t.cpu wait halted fails (-4) unknown"],
        );

        block_on(client.wait_for_state("t.cpu", &TargetState::Running, Duration::from_secs(2)))
            .unwrap();
        assert!(matches!(
            block_on(client.wait_for_state(
                "t.cpu",
                &TargetState::Halted,
                Duration::from_millis(10)
            )),
            Err(Error::StateNotReached { .. })
        ));

        assert_sent(
            client,
            &[
                "\"t.cpu\" arp_waitstate \"running\" 2000",
                "\"t.cpu\" arp_waitstate \"halted\" 10",
            ],
        );
    }

    /// A duration above the limit of OpenOCD is refused and nothing is sent.
    #[test]
    fn long_durations_are_refused() {
        let mut client = scripted(None, &[]);
        let long = Duration::from_millis(1 << 31);

        assert!(matches!(
            block_on(client.halt(long)),
            Err(Error::InvalidArgument { .. })
        ));
        assert!(matches!(
            block_on(client.wait_for_state("t", &TargetState::Halted, long)),
            Err(Error::InvalidArgument { .. })
        ));
        assert_eq!(
            milliseconds(Duration::from_millis(0x7fff_ffff)).unwrap(),
            i32::MAX
        );
        assert_sent(client, &[]);
    }
}
