# Changelog

All notable changes to this crate are in this file. release-plz writes the entries from
the commit subjects. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the crate uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.2](https://github.com/sunsided/openocd-rs/compare/openocd-cli-v0.2.1...openocd-cli-v0.2.2) - 2026-12-14

### Changed

- update Cargo.lock dependencies

## [0.2.1](https://github.com/sunsided/openocd-rs/compare/openocd-cli-v0.2.0...openocd-cli-v0.2.1) - 2026-12-01

### Changed

- Record SWO output of ocdctl dap on real hardware
- Clarify the SWO port default and wait for the whole GDB log in a DAP test
- Show ITM stimulus port output over SWO in ocdctl dap
- Read $errorCode for typed errors on newer OpenOCD

## [0.2.0](https://github.com/sunsided/openocd-rs/compare/openocd-cli-v0.1.1...openocd-cli-v0.2.0) - 2026-11-30

### Highlights

- `ocdctl dap` (feature `dap`): a debug adapter for editors over GDB/MI, with run control, breakpoints, variables, memory, disassembly and RTT output; a VS Code extension in `editors/vscode`.
- `ocdctl tui` (feature `tui`): an interactive terminal UI with live USB adapters, targets, log, RTT and peripherals.
- `ocdctl peripheral` (feature `svd`): read and decode peripheral registers by their SVD names.
- `ocdctl rpc` has no time limit by default; `rtt setup` accepts hexadecimal sizes.

### Added

- Add a VS Code extension for the debug type ocdctl
- Add ocdctl tui, an interactive terminal UI
- Add breakpoints, scopes, variables and evaluate to ocdctl dap
- Add ocdctl peripheral to read registers by their SVD names
- Add readMemory, writeMemory and disassemble to ocdctl dap
- Add run control and stop events to ocdctl dap
- Add the debug adapter ocdctl dap with GDB/MI

### Changed

- Probe capabilities with exists -command instead of info commands
- Name the request in the editor tests and clarify the editor docs
- Document the editor setup of the debug adapter
- Keep target states, errors and prompts right in ocdctl tui
- Pass the adapter serial only for equal adapters and join the address accessors
- Split the joined-line test text where typos accepts it
- Show peripheral registers in ocdctl tui
- Make the DAP view tests wait for the GDB log and assert all capabilities
- Hold RTT searches while halted and drop rbp all from disconnect
- Refuse a peripheral path whose registers are all refused
- Send RTT channel output as DAP output events in ocdctl dap
- Bound the copies of enumerated values in the SVD expansion
- Handle refused breakpoint inserts and C++ access groups in ocdctl dap
- Accept hexadecimal sizes in ocdctl rtt setup
- Give ocdctl rpc no time limit by default
- Format the test of the launch address

### Fixed

- Fix attach of ocdctl dap on a real board and resume at detach

### Security

- Harden ocdctl dap against GDB timing and refusals

## [0.1.1](https://github.com/sunsided/openocd-rs/compare/openocd-cli-v0.1.0...openocd-cli-v0.1.1) - 2026-11-30

### Changed

- updated the following local packages: openocd

## [0.1.0](https://github.com/sunsided/openocd-rs/releases/tag/openocd-cli-v0.1.0) - 2026-11-30

### Added

- Add the MCP server ocdctl mcp with scoped tools
- Add a security policy and changelogs for both crates
- Add live tests of ocdctl against a real OpenOCD
- Add shell completions and document the output of ocdctl
- Add the events and RTT commands to ocdctl
- Add the discovery commands to ocdctl
- Add the flash commands to ocdctl
- Add the run-control commands to ocdctl
- Add the openocd-cli package with the ocdctl skeleton

### Changed

- Refuse an empty image path and an unknown config kind in MCP tools
- Test the tool list on the wire and the revision without a handshake
- Say which failure ends the MCP server at its start
- Test the MCP server end to end
- Document the MCP server, its scopes and its security
- Return the results of status, targets and flash banks as values
- Register the stop of the RTT server before its start
- Give halt the time of its wait and test Ctrl-C for rtt stream
- Wait for the end of the session log before ocdctl ends

### Highlights

- The command line tool `ocdctl`.
