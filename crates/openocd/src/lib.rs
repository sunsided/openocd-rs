//! Control plane for [OpenOCD](https://openocd.org/).
//!
//! This crate talks to a separate OpenOCD process. It contains no SWD, JTAG or flash
//! algorithm code. The optional backend `control::ProbeRsTarget` uses probe-rs instead
//! of OpenOCD.
//!
//! - [`tcl`]: client for the Tcl-RPC interface of OpenOCD.
//! - [`client`]: typed commands on top of the Tcl-RPC client.
//! - [`control`]: target control for hardware tests, with OpenOCD and probe-rs as backends.
//! - [`config`]: catalogue of the config scripts that OpenOCD can find.
//! - [`itm`]: a decoder for the ITM packets that SWO carries.
//! - `process` (feature `process`): start, supervision and stop of an OpenOCD process.
//! - `svd` (feature `svd`): peripheral registers from CMSIS-SVD files.
//!
//! # Features
//!
//! | Feature | Effect |
//! |---|---|
//! | `async-net` | The module `tcl::async_net`: TCP connections and timeouts for each executor. |
//! | `tokio` | The module `tcl::tokio`: TCP connections and timeouts for the tokio runtime. |
//! | `process` | The module `process`: starts and stops OpenOCD. Enables `async-net`. |
//! | `svd` | The module `svd`: reads SVD files, decodes peripheral registers and reads them through OpenOCD. |
//! | `probe-rs` | `control::ProbeRsTarget`: target control through probe-rs, without OpenOCD. See its docs for chip names. |
//! | `probe-rs-cmsisdap-v1` | `control::ProbeRsTarget` also finds CMSIS-DAP v1 (USB HID) adapters. Enables `probe-rs`. Compiles C code on macOS and Windows. |
//!
//! No feature is on by default. Without features, the crate opens no connections and
//! needs no runtime: the caller supplies the stream.
//!
//! # Connections
//!
//! Each Tcl-RPC connection is one of two kinds. A command connection
//! ([`tcl::TclClient`], [`client::Client`]) carries requests and replies. A notification
//! connection ([`tcl::Notifications`]) carries notifications from OpenOCD. Use a separate
//! connection for each kind. The module docs of [`tcl`] give the details:
//!
//! - [two connections](tcl#two-connections);
//! - [dropped requests, orphan replies and poisoning](tcl#dropped-requests-and-poisoning);
//! - [the request limit and the frame limit](tcl#limits);
//! - [timeouts](tcl#connections-and-timeouts).
//!
//! # Security
//!
//! Tcl-RPC has no authentication and no encryption. Each program that can connect to the
//! Tcl port controls the OpenOCD instance and, through it, the target: it can halt the
//! target, write memory and erase the flash. OpenOCD 0.12.0 listens on `127.0.0.1` only, unless a config script or the command
//! `bindto` changes the address. Do not make the Tcl port reachable from other computers.

#![forbid(unsafe_code)]

pub mod client;
pub mod config;
pub mod control;
pub mod itm;
#[cfg(feature = "process")]
pub mod process;
#[cfg(feature = "svd")]
pub mod svd;
pub mod tcl;
