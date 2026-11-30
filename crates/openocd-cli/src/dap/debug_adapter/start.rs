//! The requests that start and configure the debug run: `initialize`, `launch`,
//! `attach`, `configurationDone`, and `threads`.

use std::path::Path;
use std::time::Duration;

use async_io::Timer;

use openocd::client::ProgramOptions;
use openocd::process::Port;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{DebugAdapter, LineBase, Link};
use crate::cli::Plan;
use crate::dap::config::{self, Attach, Launch};
use crate::dap::gdb::{self, Gdb};
use crate::dap::mi::{self, Tuple};
use crate::failure::{Failure, Kind};
use crate::instance::{Instance, Setup, limited};

/// The interval of the checks for the end of a GDB whose first command failed.
const START_END_POLL: Duration = Duration::from_millis(50);

/// The number of checks for the end of GDB: together 1 second. An end in this time shows
/// a GDB that refused `-i=mi3`.
const START_END_POLLS: u32 = 20;

/// The arguments of `initialize` that the debug adapter reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitializeArguments {
    /// The DAP client counts lines from 1. The default is `true`.
    #[serde(default = "yes")]
    lines_start_at1: bool,

    /// The DAP client counts columns from 1. The default is `true`.
    #[serde(default = "yes")]
    columns_start_at1: bool,
}

/// Returns `true`, the default of the line bases.
const fn yes() -> bool {
    true
}

/// The DAP capabilities of the debug adapter. Each other capability is off.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is one independent capability flag of DAP"
)]
struct Capabilities {
    /// The debug adapter takes `configurationDone`.
    supports_configuration_done_request: bool,

    /// The debug adapter takes `restart`: the reset of the target.
    supports_restart_request: bool,

    /// `next` and `stepIn` take the granularity `instruction`.
    supports_stepping_granularity: bool,

    /// The debug adapter takes `readMemory`.
    supports_read_memory_request: bool,

    /// The debug adapter takes `writeMemory`.
    supports_write_memory_request: bool,

    /// The debug adapter takes `disassemble`.
    supports_disassemble_request: bool,

    /// The debug adapter takes `setFunctionBreakpoints`.
    supports_function_breakpoints: bool,

    /// The debug adapter takes `setInstructionBreakpoints`.
    supports_instruction_breakpoints: bool,

    /// The debug adapter takes `setVariable`.
    supports_set_variable: bool,

    /// The debug adapter takes `evaluate` with the context `hover`.
    supports_evaluate_for_hovers: bool,
}

/// One thread in the response to `threads`.
#[derive(Debug, Serialize)]
struct Thread {
    /// The GDB thread number.
    id: i64,
    /// The name that GDB gives, or the target id.
    name: String,
}

impl DebugAdapter<'_> {
    /// Answers `initialize`: starts GDB, checks its version and returns the DAP
    /// capabilities.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the arguments are invalid, GDB is not found, does not start, is
    /// older than version 9, or when `initialize` was sent before.
    pub(super) async fn initialize(&mut self, arguments: &Value) -> Result<Value, Failure> {
        let arguments: InitializeArguments = config::read(arguments)?;

        if self.gdb.is_some() {
            return Err(Failure::new(Kind::Usage, "initialize was sent before"));
        }

        self.lines = LineBase::new(arguments.lines_start_at1, arguments.columns_start_at1);

        let started = self.start_gdb().await;

        if started.is_err() {
            self.gdb = None;
        }

        started?;
        self.initialized = true;

        Ok(json!(Capabilities {
            supports_configuration_done_request: true,
            supports_restart_request: true,
            supports_stepping_granularity: true,
            supports_read_memory_request: true,
            supports_write_memory_request: true,
            supports_disassemble_request: true,
            supports_function_breakpoints: true,
            supports_instruction_breakpoints: true,
            supports_set_variable: true,
            supports_evaluate_for_hovers: true,
        }))
    }

    /// Starts GDB, checks its version and enables the async mode of GDB/MI.
    ///
    /// In the async mode GDB reads commands while the target runs. `pause` needs this.
    ///
    /// # Errors
    ///
    /// See [`DebugAdapter::initialize`].
    async fn start_gdb(&mut self) -> Result<(), Failure> {
        let gdb = Gdb::start(self.gdb_program, self.queue.clone())?;
        let program = gdb.program().to_owned();
        self.gdb = Some(gdb);

        self.capture = Some(String::new());
        let version = self.execute("-gdb-version").await;
        let text = self.capture.take().unwrap_or_default();

        // A GDB that refused `-i=mi3` ends at once. The first write can then fail before
        // the end of its output arrives.
        if version.is_err() && (self.gdb_ended || self.gdb_ends_soon().await) {
            return Err(Failure::new(
                Kind::Other,
                format!(
                    "GDB {} ended at the start; GDB/MI 3 needs GDB {} or later",
                    program.display(),
                    gdb::FIRST_MI3_VERSION
                ),
            ));
        }

        version?;
        gdb::check_version(&program, &text)?;
        self.execute("-gdb-set mi-async on").await?;
        // `evaluate` must not run code of the target.
        self.execute("-gdb-set may-call-functions off").await?;

        Ok(())
    }

    /// Reports if GDB ends in [`START_END_POLLS`] checks.
    async fn gdb_ends_soon(&mut self) -> bool {
        let Some(gdb) = self.gdb.as_mut() else {
            return true;
        };

        for _ in 0..START_END_POLLS {
            if gdb.has_ended() {
                return true;
            }

            Timer::after(START_END_POLL).await;
        }

        gdb.has_ended()
    }

    /// Answers `launch`: starts a session with a GDB port, writes the program to flash
    /// on request, connects GDB to the GDB port and sets up RTT on request.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the configuration is invalid, OpenOCD does not start or opens no
    /// GDB port, the write to flash fails, GDB does not connect, or the RTT setup fails.
    pub(super) async fn launch(&mut self, arguments: &Value) -> Result<Value, Failure> {
        let launch: Launch = config::read(arguments)?;
        let openocd = config::openocd_args(&launch.openocd_args)?;
        let image = flash_image(&launch)?;
        self.require_start()?;

        let mut search = self.options.search.clone();
        search.extend(openocd.search);

        let setup = Setup {
            binary: self.options.openocd.as_ref(),
            search: &search,
            limit: self.limit(),
            gdb: Port::Any,
        };
        let instance = Box::pin(Instance::open(&Plan::Spawn(openocd.steps), &setup)).await?;
        self.log = Some(instance.log(self.options.verbose));

        // The session is kept also when it has no GDB port, so that the stop reaches it.
        let host = instance.host().to_owned();
        let port = instance.wait_gdb_port().await;
        self.instance = Some(instance);
        let address = format!("{host}:{}", port?);

        if let Some(image) = image {
            self.flash(image).await?;
        }

        let body = self.connect(launch.program.as_deref(), &address).await?;

        if let Some(rtt) = &launch.rtt {
            self.start_rtt(rtt).await;
        }

        if let Some(swo) = &launch.swo {
            self.start_swo(swo).await;
        }

        Ok(body)
    }

    /// Answers `attach`: connects GDB to the GDB port of a running OpenOCD instance. With
    /// `rtt` or `swo`, sets up RTT or SWO through the Tcl port at `tclAddress`.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the configuration is invalid, `rtt` or `swo` comes without
    /// `tclAddress`, GDB does not connect, or the Tcl port does not accept a connection.
    pub(super) async fn attach(&mut self, arguments: &Value) -> Result<Value, Failure> {
        let attach: Attach = config::read(arguments)?;
        let output = attach.rtt.is_some() || attach.swo.is_some();
        let address = match (output, &attach.tcl_address) {
            (true, Some(address)) => Some(address.clone()),
            (true, None) => {
                return Err(Failure::new(
                    Kind::Usage,
                    "rtt and swo in attach need tclAddress, the Tcl port of the OpenOCD instance",
                ));
            }
            (false, _) => None,
        };
        self.require_start()?;

        let body = self
            .connect(attach.program.as_deref(), &attach.gdb_address)
            .await?;

        if let Some(address) = address {
            let setup = Setup {
                binary: self.options.openocd.as_ref(),
                search: &self.options.search,
                limit: self.limit(),
                gdb: Port::Disabled,
            };
            self.instance = Some(Instance::open(&Plan::Attach(address), &setup).await?);

            if let Some(rtt) = &attach.rtt {
                self.start_rtt(rtt).await;
            }

            if let Some(swo) = &attach.swo {
                self.start_swo(swo).await;
            }
        }

        Ok(body)
    }

    /// Checks that GDB runs and that no `launch` or `attach` was successful before.
    ///
    /// # Errors
    ///
    /// A usage [`Failure`] otherwise.
    fn require_start(&self) -> Result<(), Failure> {
        if self.gdb.is_none() || self.gdb_ended {
            return Err(Failure::new(Kind::Usage, "send initialize first"));
        }

        if self.target.connected() || self.instance.is_some() {
            return Err(Failure::new(
                Kind::Usage,
                "the debug run has started already",
            ));
        }

        Ok(())
    }

    /// Writes `program` to flash with the `program` procedure of OpenOCD.
    ///
    /// The write has a time limit only when `--timeout` is given, as `ocdctl flash` has.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the write fails.
    async fn flash(&mut self, program: &Path) -> Result<(), Failure> {
        let path = program.to_string_lossy().into_owned();
        let instance = self
            .instance
            .as_ref()
            .ok_or_else(|| Failure::new(Kind::Other, "no session"))?;

        let write = async {
            let mut client = instance.client().await?;

            client
                .program(&path, &ProgramOptions::default())
                .await
                .map_err(Failure::from)
        };
        let work = limited(self.options.timeout, Box::pin(write));

        match &mut self.log {
            Some(log) => log.during(work).await,
            None => work.await,
        }
    }

    /// Loads the symbols of `program` and connects GDB to the GDB port at `address`.
    ///
    /// The `initialized` event follows the response.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of a GDB command.
    async fn connect(&mut self, program: Option<&Path>, address: &str) -> Result<Value, Failure> {
        if let Some(program) = program {
            let path = mi::quote(&program.to_string_lossy());
            self.execute(&format!("-file-exec-and-symbols {path}"))
                .await?;
        }

        // GDB reads the address as one bare word: a quoted address is a host name with
        // quotes in it. Thus the address goes unquoted, and only these characters pass.
        if address.is_empty() || !address.chars().all(is_address_char) {
            return Err(Failure::new(
                Kind::Usage,
                format!("not a GDB port address of the form host:port: {address:?}"),
            ));
        }

        self.execute(&format!("-target-select extended-remote {address}"))
            .await?;

        // GDB stops the target when it connects.
        self.target.link = Link::Halted;
        self.variables.forget_registers();
        self.defer("initialized", Value::Null);

        Ok(Value::Null)
    }

    /// Answers `configurationDone`. When the target is halted, the DAP event `stopped`
    /// with the reason `entry` follows: GDB stops the target when it connects.
    pub(super) fn configuration_done(&mut self) -> Value {
        self.target.configured = true;

        if let Some(stop) = self.entry_stop() {
            self.defer("stopped", stop);
        }

        Value::Null
    }

    /// Answers `threads` with the threads of GDB. Before the connection the list is
    /// empty. While the target runs, the list is the one of the last stop.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of `-thread-info`.
    pub(super) async fn threads(&mut self) -> Result<Value, Failure> {
        if !self.target.connected() {
            return Ok(json!({ "threads": [] }));
        }

        if self.target.running() && !self.threads.is_null() {
            return Ok(self.threads.clone());
        }

        let results = self.execute("-thread-info").await?;
        self.threads = json!({ "threads": thread_list(&results) });

        Ok(self.threads.clone())
    }
}

/// Returns the image that `launch` writes to flash: `program` when `flash` is on.
///
/// # Errors
///
/// A usage [`Failure`] when `flash` is on and `program` is absent.
fn flash_image(launch: &Launch) -> Result<Option<&Path>, Failure> {
    match (launch.flash, launch.program.as_deref()) {
        (false, _) => Ok(None),
        (true, Some(program)) => Ok(Some(program)),
        (true, None) => Err(Failure::new(Kind::Usage, "flash needs program")),
    }
}

/// Converts the result of `-thread-info` into DAP threads. Threads without a numeric id
/// are left out.
fn thread_list(results: &Tuple) -> Vec<Thread> {
    let threads = results
        .get("threads")
        .and_then(mi::Value::as_list)
        .unwrap_or_default();

    threads
        .iter()
        .filter_map(mi::Value::as_tuple)
        .filter_map(|thread| {
            let id = thread.text("id")?.parse().ok()?;
            let name = thread
                .text("name")
                .or_else(|| thread.text("target-id"))
                .map_or_else(|| format!("Thread {id}"), ToOwned::to_owned);

            Some(Thread { id, name })
        })
        .collect()
}

/// Reports if `c` can be part of a GDB port address: a host name, an IPv4 or IPv6 address,
/// and a port number.
const fn is_address_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '_' | '[' | ']')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The threads of `-thread-info` keep their sequence and get a name.
    #[test]
    fn threads_from_thread_info() {
        let record = mi::parse(
            r#"3^done,threads=[{id="1",target-id="Thread 1.1",name="main"},{id="2",target-id="hwthread 2"},{id="x"}],current-thread-id="1""#,
        )
        .unwrap();
        let mi::Record::Result { results, .. } = record else {
            panic!("not a result");
        };

        let threads = thread_list(&results);

        assert_eq!(threads.len(), 2);
        assert_eq!((threads[0].id, threads[0].name.as_str()), (1, "main"));
        assert_eq!((threads[1].id, threads[1].name.as_str()), (2, "hwthread 2"));
    }
}
