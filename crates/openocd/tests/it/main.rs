//! Integration tests. All of them need OpenOCD and are ignored by default.
//!
//! - `live`: tests of the Tcl client against an OpenOCD process that runs already.
//! - `live_client`: tests of the typed client against the same process.
//! - `process`: tests that start OpenOCD themselves (feature `process`).

mod live;
mod live_client;
#[cfg(all(test, feature = "process"))]
mod process;
