# Changelog

All notable changes to this crate are in this file. release-plz writes the entries from
the commit subjects. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the crate uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.0](https://github.com/sunsided/openocd-rs/compare/openocd-v0.3.0...openocd-v0.4.0) - 2026-12-01

### Changed

- Document the OpenSDA firmware update of old FRDM boards on Linux
- Skip probe-rs on the STLINK-V3 profile and check the adapter serial
- Put the SWO commands in a code block and link the compatibility matrix
- Check SWO on the STM32F3 Discovery through an STLINK-V3
- Describe the tested hardware and its findings in the README
- Wait for the verdict of the hardware example on RTT
- Decode ITM packets and set up SWO through the TPIU of OpenOCD
- Test the STM32F3 Discovery through an OpenOCD of each test
- Test split_first with text outside ASCII and sharpen the errorCode docs
- Read $errorCode for typed errors on newer OpenOCD

## [0.3.0](https://github.com/sunsided/openocd-rs/compare/openocd-v0.2.1...openocd-v0.3.0) - 2026-11-30

### Highlights

- `openocd::svd` (feature `svd`): read CMSIS-SVD files, find registers by name or address, decode fields, and read registers through OpenOCD with a guard against read side effects.
- `openocd::config::adapters`: map a USB adapter (vendor ID, product ID, product string) to the interface script of OpenOCD.
- `client::Client::services` for OpenOCD builds that have the command `services`.
- Capabilities are probed with `exists -command`, and `adapter_drivers` reads the format of newer OpenOCD; both were wrong on upstream master.
- Feature `probe-rs-cmsisdap-v1` for CMSIS-DAP v1 (USB HID) adapters in the probe-rs backend.
- Tested against OpenOCD 0.12.0, upstream master and the Espressif fork in CI, and by hand with a SAMD21 (CMSIS-DAP), an STM32F3Discovery (ST-LINK/V2) and an ESP32-S3 (built-in USB-JTAG).

### Added

- Add the feature probe-rs-cmsisdap-v1 to openocd

### Changed

- Document the return code of newer OpenOCD and install libusb for the fork
- Say that openocd-cli is released too
- Run the live tests against upstream master and the Espressif fork
- Probe capabilities with exists -command instead of info commands
- Read the adapter list of newer OpenOCD and add Client::services
- Say in the README that the crates are released and were used on real targets
- Document the editor setup of the debug adapter
- Map USB adapters to the interface scripts of OpenOCD
- Refuse a peripheral path whose registers are all refused
- Bound the copies of enumerated values in the SVD expansion
- Read SVD files to name and decode peripheral registers
- Write the docs of the fixture tests in the active voice
- Test the client parsers with replies from a real SAMD21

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
