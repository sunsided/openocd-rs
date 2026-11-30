# Changelog

All notable changes to this crate are in this file. release-plz writes the entries from
the commit subjects. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the crate uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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
