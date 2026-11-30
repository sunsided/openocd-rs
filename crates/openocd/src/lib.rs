//! Control plane for [OpenOCD](https://openocd.org/).
//!
//! This crate talks to a separate OpenOCD process. It contains no SWD, JTAG or flash
//! algorithm code.
//!
//! - [`config`]: catalogue of the config scripts that OpenOCD can find.
//! - [`tcl`]: client for the Tcl-RPC interface of OpenOCD.
//! - `process` (feature `process`): start, supervision and stop of an OpenOCD process.

#![forbid(unsafe_code)]

pub mod config;
#[cfg(feature = "process")]
pub mod process;
pub mod tcl;
