# Changelog

All notable changes to this crate are in this file. release-plz writes the entries from
the commit subjects. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the crate uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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
