//! Control plane for [OpenOCD](https://openocd.org/).
//!
//! This crate talks to a separate OpenOCD process. It contains no SWD, JTAG or flash
//! algorithm code.
//!
//! - [`client`]: typed commands on top of the Tcl-RPC client.
//! - [`control`]: target control for hardware tests, with OpenOCD as one backend.
//! - [`config`]: catalogue of the config scripts that OpenOCD can find.
//! - [`tcl`]: client for the Tcl-RPC interface of OpenOCD.
//! - `process` (feature `process`): start, supervision and stop of an OpenOCD process.

#![forbid(unsafe_code)]

pub mod client;
pub mod config;
pub mod control;
#[cfg(feature = "process")]
pub mod process;
pub mod tcl;
