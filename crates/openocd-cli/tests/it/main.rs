//! End-to-end tests: each test runs the built `ocdctl` binary.
//!
//! - `server`: a scripted Tcl-RPC server that takes the place of OpenOCD (attach mode).
//! - `tool`: helpers that run the tool and find the stand-in binary `fake-openocd`
//!   (spawn mode).
//! - `usage`: the help texts, the usage errors and the exit codes.
//! - `attach` and `spawn`: the two ways to get an OpenOCD instance.
//! - `run_control`, `flash` and `discovery`: the commands of these groups.
//! - `streams`: `events` and the RTT commands.
//! - `mcp`: the MCP server, with the feature `mcp`.
//! - `dap`: the debug adapter, with the feature `dap`, against the stand-in `fake-gdb`.
//! - `tui`: the terminal UI in its test mode, with the feature `tui`.
//! - `live`: ignored tests against a real OpenOCD with the dummy adapter.
//!
//! The modules are test code as a whole, so that the helpers can unwrap.

#[cfg(test)]
mod attach;
#[cfg(test)]
#[cfg(feature = "dap")]
mod dap;
#[cfg(test)]
mod discovery;
#[cfg(test)]
mod flash;
#[cfg(test)]
mod live;
#[cfg(test)]
#[cfg(feature = "mcp")]
mod mcp;
#[cfg(test)]
mod run_control;
#[cfg(test)]
mod server;
#[cfg(test)]
mod spawn;
#[cfg(test)]
mod streams;
#[cfg(test)]
mod tool;
#[cfg(test)]
#[cfg(feature = "tui")]
mod tui;
#[cfg(test)]
mod usage;
