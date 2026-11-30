# Changelog

All notable changes to this crate are in this file. release-plz writes the entries from
the commit subjects. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the crate uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.1](https://github.com/sunsided/openocd-rs/compare/openocd-v0.2.0...openocd-v0.2.1) - 2026-11-30

### Added

- Add a probe-rs backend for target control

### Changed

- Skip the board tests in the live job again and state the byte order limit

## [0.2.0](https://github.com/sunsided/openocd-rs/compare/openocd-v0.1.0...openocd-v0.2.0) - 2026-11-30

### Added

- Add a security policy and changelogs for both crates
- Add shell completions and document the output of ocdctl
- Add a hardware test example for the STM32F3 Discovery
- Add the harness helpers for hardware tests
- Add the control module with the TargetControl trait
- Add property tests for the Tcl-RPC parsers and the client
- Add live tests for the typed client
- Add the typed client for OpenOCD commands
- Add the process module for the lifecycle of OpenOCD
- Add the config script catalogue
- Add a parser for Tcl lists and dicts
- Add connections and timeouts behind the features `async-net` and `tokio`

### Changed

- Document the MCP server, its scopes and its security
- Use the language and library features of Rust 1.89 where clippy asks
- Use an absolute link to the security policy in the README
- Show the shutdown in the builder example and name the branch in the README
- Say that crates.io has version 0.1.0 with the Tcl-RPC client
- Rewrite the README status and add getting started
- Update the crate and Tcl-RPC module docs and add entry-point doctests
- Document the lost test value and test a failure line in the marker wait
- Mark the facts about OpenOCD that were not observed
- Check for flash commands before program runs
- Wait for the port queue to close in the reader thread test
- Run the process lifecycle against a real OpenOCD in the live job
- Make the module docs build without the optional features
- Check the client state in the live test for dropped requests
- Test a long orphan reply and check the client state in the live test
- Discard orphan replies instead of poisoning the client

### Highlights

- `openocd::client`: typed commands for targets, memory, registers, flash, discovery and RTT.
- `openocd::config`: the catalogue of OpenOCD config scripts.
- `openocd::process` (feature `process`): start, readiness, log capture and shutdown of OpenOCD.
- `openocd::control`: the `TargetControl` trait with an OpenOCD backend and a mock backend.
- `openocd::tcl`: features `async-net` and `tokio` with `connect` and `timeout`, a parser
  for Tcl lists and dicts, and the discard of replies to dropped requests.

## [0.1.0] - 2026-11-30

### Added

- `openocd::tcl`: the Tcl-RPC client with a command connection and a notification connection.
