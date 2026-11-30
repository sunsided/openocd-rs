//! Integration tests. All of them need OpenOCD or hardware and are ignored by default.
//!
//! - `live`: tests of the Tcl client against an OpenOCD process that runs already.
//! - `live_client`: tests of the typed client against the same process.
//! - `process`: tests that start OpenOCD themselves (feature `process`).
//! - `probe_rs`: a test on an STM32F3 Discovery board, without OpenOCD (feature
//!   `probe-rs`). Its name starts with `hardware_`, and the live job of the CI skips it.

mod live;
mod live_client;
#[cfg(all(test, feature = "probe-rs"))]
mod probe_rs;
#[cfg(all(test, feature = "process"))]
mod process;
