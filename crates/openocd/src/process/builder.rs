//! The description of a session: binary, command line, environment and time limits.

use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::binary::{self, OpenOcd};
use super::error::Error;
use super::ports::{Port, Service};
use super::session::Session;

/// How much OpenOCD writes to its log.
///
/// The levels below [`DebugLevel::Info`] do not exist here: OpenOCD then does not write
/// the line with the Tcl port, and the session cannot find that port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugLevel {
    /// Errors, warnings and information (`-d2`). This is the default of OpenOCD.
    Info,
    /// Also debug messages (`-d3`). The log becomes long.
    Debug,
    /// Also the debug messages of the adapter communication (`-d4`).
    DebugIo,
}

impl DebugLevel {
    /// Returns the command line option for the level.
    fn option(self) -> &'static str {
        match self {
            Self::Info => "-d2",
            Self::Debug => "-d3",
            Self::DebugIo => "-d4",
        }
    }
}

/// One entry of the command line whose position has a meaning for OpenOCD.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// A config script (`-f`).
    Config(PathBuf),
    /// A command (`-c`).
    Command(String),
}

/// The time limits of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Timeouts {
    /// The time from the start of the process to the ready condition.
    pub(super) ready: Duration,
    /// The time that OpenOCD has to end after the command `shutdown`.
    pub(super) shutdown: Duration,
    /// The time that OpenOCD has to end after the terminate request.
    pub(super) terminate: Duration,
    /// The time that the operating system has to remove a killed process.
    pub(super) kill: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            ready: Duration::from_secs(10),
            shutdown: Duration::from_secs(5),
            terminate: Duration::from_secs(3),
            kill: Duration::from_secs(3),
        }
    }
}

/// The description of a session.
///
/// # Command line
///
/// [`Builder::spawn`] builds this command line:
///
/// 1. the debug level (`-d`), when set;
/// 2. the search directories (`-s`);
/// 3. the port commands `-c "tcl_port N"`, `-c "gdb_port N"` and `-c "telnet_port N"`;
/// 4. the config scripts (`-f`) and commands (`-c`), in the sequence of the calls to
///    [`Builder::config`] and [`Builder::command`];
/// 5. the raw arguments.
///
/// The port commands come first, because OpenOCD refuses them after `init`. A config
/// script or a command can set a port again. The session reads the ports from the log,
/// so it knows the ports that OpenOCD really uses.
///
/// # No config script
///
/// OpenOCD loads `openocd.cfg` from its working directory only when the command line
/// has no `-f` and no `-c`. The port commands are `-c` options. Thus a session never
/// loads `openocd.cfg` by itself: call `config("openocd.cfg")` to load it. This was
/// checked with OpenOCD 0.12.0.
///
/// A session without a config script and without a command starts OpenOCD without an
/// adapter. OpenOCD then ends with an error, and [`Builder::spawn`] reports
/// [`Error::ExitedBeforeReady`].
///
/// # Options that stop the readiness check
///
/// The session finds the Tcl port in the log on the standard error. Do not send the log
/// to a file (`-l`, `log_output`), do not set a debug level below 2, and do not turn the
/// Tcl port off. Do not use `tcl_port pipe`. With each of these, [`Builder::spawn`] ends
/// with [`Error::ReadyTimeout`]. The session connects to `127.0.0.1`, so a `bindto`
/// command with another address has the same effect.
#[derive(Debug, Clone)]
#[must_use = "a builder does nothing until `spawn` is called"]
pub struct Builder {
    /// The explicit path of the binary. `None` selects the discovery rules.
    binary: Option<PathBuf>,
    /// The debug level. `None` leaves the default of OpenOCD.
    debug_level: Option<DebugLevel>,
    /// The search directories (`-s`), in call sequence.
    search_dirs: Vec<PathBuf>,
    /// The Tcl port. `0` lets the operating system select a free port.
    tcl_port: u16,
    /// The setting of the GDB port.
    gdb_port: Port,
    /// The setting of the Telnet port.
    telnet_port: Port,
    /// The config scripts and commands, in call sequence.
    steps: Vec<Step>,
    /// The raw arguments at the end of the command line.
    args: Vec<OsString>,
    /// The working directory of OpenOCD. `None` keeps the directory of this process.
    current_dir: Option<PathBuf>,
    /// The environment variables that are added for OpenOCD.
    envs: Vec<(OsString, OsString)>,
    /// The time limits.
    timeouts: Timeouts,
}

impl Default for Builder {
    fn default() -> Self {
        Self::new()
    }
}

impl Builder {
    /// Makes a description with the defaults: the binary from the discovery rules, a
    /// free Tcl port, no GDB port and no Telnet port.
    pub fn new() -> Self {
        Self {
            binary: None,
            debug_level: None,
            search_dirs: Vec::new(),
            tcl_port: 0,
            gdb_port: Port::Disabled,
            telnet_port: Port::Disabled,
            steps: Vec::new(),
            args: Vec::new(),
            current_dir: None,
            envs: Vec::new(),
            timeouts: Timeouts::default(),
        }
    }

    /// Uses the binary at `path`. Without this call the discovery rules of [`OpenOcd`]
    /// apply.
    pub fn binary(mut self, path: impl Into<PathBuf>) -> Self {
        self.binary = Some(path.into());
        self
    }

    /// Adds a config script (`-f`). OpenOCD searches it in its search directories.
    pub fn config(mut self, script: impl Into<PathBuf>) -> Self {
        self.steps.push(Step::Config(script.into()));
        self
    }

    /// Adds a command (`-c`). OpenOCD runs config scripts and commands in call sequence.
    pub fn command(mut self, command: impl Into<String>) -> Self {
        self.steps.push(Step::Command(command.into()));
        self
    }

    /// Adds a directory in which OpenOCD searches config scripts (`-s`).
    pub fn search_dir(mut self, directory: impl Into<PathBuf>) -> Self {
        self.search_dirs.push(directory.into());
        self
    }

    /// Uses a fixed Tcl port. The value `0` selects a free port, which is the default.
    ///
    /// Prefer the default. With a fixed port that another process uses,
    /// [`Builder::spawn`] reports [`Error::PortUnavailable`].
    pub fn tcl_port(mut self, port: u16) -> Self {
        self.tcl_port = port;
        self
    }

    /// Sets the GDB port. The default is [`Port::Disabled`].
    ///
    /// OpenOCD opens a GDB port for each target, and only when a target exists.
    pub fn gdb_port(mut self, port: Port) -> Self {
        self.gdb_port = port;
        self
    }

    /// Sets the Telnet port. The default is [`Port::Disabled`].
    pub fn telnet_port(mut self, port: Port) -> Self {
        self.telnet_port = port;
        self
    }

    /// Sets how much OpenOCD writes to its log (`-d`).
    pub fn debug_level(mut self, level: DebugLevel) -> Self {
        self.debug_level = Some(level);
        self
    }

    /// Adds one argument without changes at the end of the command line.
    pub fn arg(mut self, argument: impl Into<OsString>) -> Self {
        self.args.push(argument.into());
        self
    }

    /// Adds arguments without changes at the end of the command line.
    pub fn args<I>(mut self, arguments: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<OsString>,
    {
        self.args.extend(arguments.into_iter().map(Into::into));
        self
    }

    /// Sets the working directory of OpenOCD.
    ///
    /// A relative path of the binary then has a meaning that depends on the platform.
    /// Use an absolute path for the binary, or the search on `PATH`.
    pub fn current_dir(mut self, directory: impl Into<PathBuf>) -> Self {
        self.current_dir = Some(directory.into());
        self
    }

    /// Adds an environment variable for OpenOCD. OpenOCD also gets the environment of
    /// this process.
    pub fn env(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.envs.push((name.into(), value.into()));
        self
    }

    /// Sets the time from the start of the process to the ready condition. The default
    /// is 10 seconds.
    ///
    /// The time includes the work of all config scripts and commands, for example `init`.
    pub fn ready_timeout(mut self, limit: Duration) -> Self {
        self.timeouts.ready = limit;
        self
    }

    /// Sets the time that OpenOCD has to end after the command `shutdown`. The default
    /// is 5 seconds.
    pub fn shutdown_timeout(mut self, limit: Duration) -> Self {
        self.timeouts.shutdown = limit;
        self
    }

    /// Sets the time that OpenOCD has to end after the terminate request. The default
    /// is 3 seconds.
    pub fn terminate_timeout(mut self, limit: Duration) -> Self {
        self.timeouts.terminate = limit;
        self
    }

    /// Sets the time that the operating system has to remove the killed process. The
    /// default is 3 seconds.
    pub fn kill_timeout(mut self, limit: Duration) -> Self {
        self.timeouts.kill = limit;
        self
    }

    /// Starts OpenOCD and waits until the session is ready.
    ///
    /// The session is ready when OpenOCD wrote its Tcl port to the log and replied to an
    /// empty command on that port. The builder is not consumed, so it can start more
    /// than one session.
    ///
    /// # Errors
    ///
    /// - [`Error::BinaryNotFound`] when the operating system does not find the binary.
    /// - [`Error::Io`] when the process or the reader thread does not start.
    /// - [`Error::PortUnavailable`] when OpenOCD ended because it could not bind a port.
    /// - [`Error::ExitedBeforeReady`] when OpenOCD ended for another reason.
    /// - [`Error::ReadyTimeout`] when the session is not ready in the permitted time.
    ///
    /// In each case no OpenOCD process stays behind.
    pub async fn spawn(&self) -> Result<Session, Error> {
        Session::start(self).await
    }

    /// Returns the path of the binary by the discovery rules.
    pub(super) fn binary_path(&self) -> PathBuf {
        binary::resolve(self.binary.as_deref(), env::var_os(OpenOcd::ENV))
    }

    /// Returns the working directory for OpenOCD, when one is set.
    pub(super) fn working_dir(&self) -> Option<&Path> {
        self.current_dir.as_deref()
    }

    /// Returns the added environment variables.
    pub(super) fn environment(&self) -> impl Iterator<Item = (&OsStr, &OsStr)> {
        self.envs
            .iter()
            .map(|(name, value)| (name.as_os_str(), value.as_os_str()))
    }

    /// Returns the time limits.
    pub(super) fn timeouts(&self) -> Timeouts {
        self.timeouts
    }

    /// Builds the arguments of the OpenOCD command line.
    pub(super) fn arguments(&self) -> Vec<OsString> {
        let mut arguments = Vec::new();

        if let Some(level) = self.debug_level {
            arguments.push(level.option().into());
        }

        for directory in &self.search_dirs {
            arguments.extend(["-s".into(), directory.clone().into_os_string()]);
        }

        arguments.extend(self.port_arguments());

        for step in &self.steps {
            let (option, value) = match step {
                Step::Config(script) => ("-f", script.clone().into_os_string()),
                Step::Command(command) => ("-c", command.into()),
            };
            arguments.extend([option.into(), value]);
        }

        arguments.extend(self.args.iter().cloned());

        arguments
    }

    /// Builds the three port commands.
    fn port_arguments(&self) -> Vec<OsString> {
        let ports = [
            (Service::Tcl, Port::Fixed(self.tcl_port)),
            (Service::Gdb, self.gdb_port),
            (Service::Telnet, self.telnet_port),
        ];

        ports
            .into_iter()
            .flat_map(|(service, port)| ["-c".into(), format!("{service}_port {port}").into()])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the command line of a builder as text.
    fn command_line(builder: &Builder) -> Vec<String> {
        builder
            .arguments()
            .into_iter()
            .map(|argument| argument.into_string().unwrap())
            .collect()
    }

    /// The default command line has only the port commands, with a free Tcl port.
    #[test]
    fn default_arguments() {
        assert_eq!(
            command_line(&Builder::new()),
            [
                "-c",
                "tcl_port 0",
                "-c",
                "gdb_port disabled",
                "-c",
                "telnet_port disabled"
            ]
        );
    }

    /// Scripts and commands keep the call sequence, after the ports and before raw
    /// arguments.
    #[test]
    fn arguments_keep_sequence() {
        let builder = OpenOcd::builder()
            .arg("--raw")
            .command("adapter speed 1000")
            .config("interface/stlink.cfg")
            .search_dir("/opt/scripts")
            .command("init")
            .config("target/stm32f3x.cfg")
            .debug_level(DebugLevel::Debug)
            .tcl_port(6666)
            .gdb_port(Port::Any)
            .telnet_port(Port::Fixed(4444))
            .args(["-x", "y"]);

        assert_eq!(
            command_line(&builder),
            [
                "-d3",
                "-s",
                "/opt/scripts",
                "-c",
                "tcl_port 6666",
                "-c",
                "gdb_port 0",
                "-c",
                "telnet_port 4444",
                "-c",
                "adapter speed 1000",
                "-f",
                "interface/stlink.cfg",
                "-c",
                "init",
                "-f",
                "target/stm32f3x.cfg",
                "--raw",
                "-x",
                "y"
            ]
        );
    }

    /// Each debug level has its option.
    #[test]
    fn debug_level_options() {
        assert_eq!(DebugLevel::Info.option(), "-d2");
        assert_eq!(DebugLevel::Debug.option(), "-d3");
        assert_eq!(DebugLevel::DebugIo.option(), "-d4");
    }

    /// An explicit binary wins over the discovery rules.
    #[test]
    fn explicit_binary() {
        let builder = Builder::default().binary("/opt/openocd");

        assert_eq!(builder.binary_path(), Path::new("/opt/openocd"));
    }
}
