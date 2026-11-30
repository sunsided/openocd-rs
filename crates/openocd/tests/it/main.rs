//! Integration tests. All of them need OpenOCD and are ignored by default.
//!
//! - `live`: tests against an OpenOCD process that runs already.
//! - `process`: tests that start OpenOCD themselves (feature `process`).

mod live;
#[cfg(all(test, feature = "process"))]
mod process;
