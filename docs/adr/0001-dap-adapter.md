---
status: accepted
---

# A debug adapter that drives GDB through GDB/MI

`ocdctl dap` is a debug adapter that starts GDB, connects it to the GDB port of an
OpenOCD instance, and translates DAP requests into GDB/MI commands (option B). GDB does
the source-level work; the debug adapter adds the session lifecycle of OpenOCD and RTT
output, for each DAP client.

This record answers #74. The terms are in the [glossary](../../GLOSSARY.md). The
[sources](#sources) section gives each source and the date on which we read it. A source
key in brackets, for example [dap-spec], marks a claim from the docs. "Observed" marks a
claim that we ran on a computer. "Not checked" marks a claim that has neither.

## Context

### What a debug adapter must do

A debug adapter connects a DAP client to a debugger. The base protocol is a header with
`Content-Length`, an empty line and a JSON body [dap-overview]. The start sequence is
`initialize`, the DAP event `initialized`, the configuration DAP requests, then
`configurationDone`, and the response to `launch` or `attach` comes after it
[dap-overview].

The specification has no list of mandatory DAP requests. It marks optional DAP requests
with DAP capabilities, for example `supportsConfigurationDoneRequest`,
`supportsReadMemoryRequest`, `supportsDisassembleRequest`,
`supportsInstructionBreakpoints` and `supportsSteppingGranularity` [dap-spec]. A debug adapter
"must implement the threads request" even with one thread only [dap-overview]. A stack
frame can have no source: then `line` is 0 and the frame has an
`instructionPointerReference` [dap-spec].

Thus a useful debug adapter needs these DAP requests: `initialize`, `launch` or `attach`,
`setBreakpoints`, `configurationDone`, `threads`, `stackTrace`, `scopes`, `variables`,
`continue`, `next`, `stepIn`, `stepOut`, `pause` and `disconnect`. `readMemory` and
`disassemble` are optional [dap-spec]. This list is our selection, not a rule of the
specification.

### What OpenOCD gives

OpenOCD 0.12.0 has these commands for a debug adapter (from the docs [ocd-texi]):

- run control: `halt`, `resume`, `step`, `reset`; this repository has them in
  `openocd::client`;
- memory and registers: this repository has them in `openocd::client`;
- breakpoints: `bp address len [hw]`, `rbp all | address`;
- watchpoints: `wp address len [r|w|a [value [mask]]]`, `rwp address`;
- disassembly: `arm disassemble` and `aarch64 disassemble` only.

`arm disassemble` needs the Capstone library. Without Capstone, the command fails with
"capstone disassembly framework required" [ocd-armv4_5]. The Ubuntu package of OpenOCD
depends on `libcapstone5` (observed with `apt-cache show openocd`). Other target types,
for example `riscv`, `mips_m4k` and `xtensa`, have no disassembly command in OpenOCD.

OpenOCD has no DWARF reader and no stack unwinder. Source lines, stack frames and
variables come from GDB. The RTOS support of OpenOCD gives threads to GDB only, through
the GDB port [ocd-texi, section "RTOS Support"].

OpenOCD opens no GDB port for a target type without `get_gdb_reg_list` [ocd-gdb-server].
The `testee` target type has no `get_gdb_reg_list` [ocd-testee]. With the dummy adapter
and a `testee` target, OpenOCD 0.12.0 opened the Tcl port and no GDB port (observed). Thus
the dummy adapter cannot give CI a GDB connection. A simulator with a JTAG bridge can
possibly do it (not checked).

### What exists already

- **probe-rs.** `probe-rs dap-server` and a VS Code extension. The extension is "in
  pre-production/Alpha stage" [probe-rs-docs]. probe-rs talks to ARM, RISC-V and Xtensa
  cores over SWD or JTAG [probe-rs-readme]. Its debugger docs do not mention
  OpenOCD [probe-rs-docs]. A tool generates its DAP types into the source of
  probe-rs-tools, thus they are not a crate [probe-rs-dap-types].
- **Cortex-Debug.** A VS Code extension in TypeScript. It sends all DAP requests to GDB
  through GDB/MI. It supports the GDB server of OpenOCD, J-Link, ST-LINK, pyOCD and Black
  Magic Probe, with SWO, RTT, disassembly and RTOS threads [cortex-debug]. The last
  commit is from 2026-10-08 (observed through the GitHub API).
- **GDB.** GDB 14.1 added "initial built-in support for Debugger Adapter Protocol"
  [gdb-news]. The mode needs a GDB with Python [gdb-interp]. A DAP `attach` with `target`
  sends that text to `target remote` [gdb-dap]. GDB 17.1 answered `initialize` with
  `supportsReadMemoryRequest`, `supportsDisassembleRequest`,
  `supportsInstructionBreakpoints`, `supportsSteppingGranularity` and 20 more DAP
  capabilities (observed). Ubuntu 24.04 has `gdb-multiarch` 15.0.50 with Python
  [ubuntu-gdb].
- **VS Code.** VS Code finds a debug adapter only through an extension that declares a
  debug type; `launch.json` cannot declare one [vscode-debugger]. The extension KDAB DAP
  runs `gdb -i dap`, needs GDB 16.1 or later on Linux, and has `target` and
  `debuggerPath` for `attach` [kdab-dap]. Other DAP clients, for example nvim-dap, start a
  debug adapter from their own configuration (not checked for each client).

### What makes this project different

probe-rs supports ARM, RISC-V and Xtensa. Thus "RISC-V support" is not a difference.
OpenOCD has target types that probe-rs does not list: `mips_m4k`, `avr`, `or1k`, `stm8`,
`dsp563xx`, legacy ARM cores (`arm7tdmi`, `arm926ejs`), and soft cores behind FPGA JTAG
TAPs [ocd-texi, `target create`]. OpenOCD also has vendor forks. A user with such a target
needs OpenOCD, and then GDB for source lines.

Cortex-Debug covers that user in VS Code. It does not cover other DAP clients. The two
things that this project can add are:

1. the session lifecycle of `openocd::process`: start, ready, stop and clean up after a
   signal;
2. RTT and SWO data from the notification connection as DAP `output` events.

## Considered options

The effort figures are estimates in person-days for one developer who knows this
repository. They include tests and docs, not the board test time of #81.

### A: Tcl-only debug adapter with own DWARF handling

The debug adapter uses Tcl-RPC for run control, memory, registers and breakpoints. It reads
DWARF with `gimli`, `addr2line` and `object`.

- Crates: `gimli` 0.34.0 (MSRV 1.88), `addr2line` 0.27.1 (MSRV 1.88), `object` 0.41.0
  (MSRV 1.85). All are `MIT OR Apache-2.0`. With the `deny.toml` of this repository,
  advisories, bans, licences and sources pass, with two duplicate warnings; the build on
  Rust 1.89 passes (observed in a scratch crate).
- A shortcut: `probe-rs-debug` 0.32.0 (MSRV 1.89) has an unwinder and a variable cache.
  Its `unwind` takes `impl MemoryInterface`, a synchronous trait of probe-rs, thus an
  OpenOCD backend is possible. But it depends on `probe-rs` with its default features.
  `cargo deny` then fails with RUSTSEC-2025-0141 (`bincode` unmaintained) and
  RUSTSEC-2026-0344 (`ruzstd` 0.8.3 through `object` 0.39) [rustsec] (observed). Thus this
  shortcut is closed.
- Risk: high. A CFI unwinder with Cortex-M exception frames and a DWARF expression
  evaluator are large parsers of untrusted input. They must not panic under the lint
  profile of this workspace. Disassembly works on ARM with Capstone only, thus it is
  weakest on the targets where OpenOCD is the difference.
- CI: the DAP framing, the DWARF code against ELF fixtures and the Tcl side against the
  dummy adapter. Stepping and stack frames need a board.
- Maintenance: high. The DWARF code is a second probe-rs-debug.

### B: debug adapter that drives GDB through GDB/MI

The debug adapter starts `gdb-multiarch` or `arm-none-eabi-gdb`. GDB connects to the GDB port of
the session. The debug adapter translates DAP requests into GDB/MI commands.

- Crates: no maintained GDB/MI crate. `gdb_mi` 0.1.3 is from 2017, `gdbmi` 0.0.2 is from
  2021 and marked "WIP", `serde_gdbmi` 0.1.0 has 73 downloads in 90 days [crates-io].
  The parser is hand-written. GDB/MI has versions; a front end requests one version, and
  a new version is not compatible with the old one [gdb-mi-versions].
- Risk: medium. GDB does the source-level work. The debug adapter is a second Cortex-Debug in
  Rust, with less function.
- CI: the MI parser with recorded GDB output, and `gdb-multiarch` from apt. A full test
  needs a board, because the dummy adapter opens no GDB port (observed).
- Maintenance: medium. MI output changes across GDB versions.

### C: do not build; document the existing tools

The docs show how to use this project with Cortex-Debug, with KDAB DAP and with other DAP
clients through `gdb -i=dap`. The user starts OpenOCD with `openocd` or keeps the
`openocd::process` session in own code. For a target that probe-rs supports, the docs
point to `probe-rs dap-server` and its VS Code extension; that path needs no OpenOCD.

- Crates: none.
- Risk: low. The recipes can become old. KDAB DAP needs GDB 16.1 or later, but Ubuntu
  24.04 has GDB 15 [kdab-dap, ubuntu-gdb]. The KDAB recipe then needs a newer GDB.
- CI: none for the recipes. A board test checks them once.
- Maintenance: low.

### D: thin `ocdctl dap` over the DAP mode of GDB

`ocdctl dap` starts `gdb -i=dap` and forwards the DAP traffic in both directions. GDB does
all source-level work. The proxy changes only these points:

1. A DAP `launch` starts a session with a GDB port through `openocd::process`. If the
   configuration asks for it, `ocdctl` writes the image to flash with
   `openocd::client`. Then the proxy sends a DAP `attach` to GDB, with `program` and with
   `target` set to the GDB port. The `launch` arguments of GDB (`args`, `cwd`, `env`)
   are for a local program [gdb-dap]. Thus a DAP `launch` cannot go to GDB unchanged.
2. A DAP `attach` to a running OpenOCD instance gets its `target` from the address of
   that instance.
3. RTT and SWO data from a notification connection become DAP `output` events.
4. A DAP `disconnect` also stops the session.

- Crates: none new. The DAP framing is `Content-Length` plus `serde_json`, which
  `openocd-cli` has already. The proxy reads only `seq`, `type`, `command` and the
  `attach` arguments. The DAP type crates are not necessary, and none is a good fit:
  `dap` 0.4.1-alpha1 is a pre-release from 2023-09-19, with the last commit on
  2024-02-20; `emmy_dap_types` 0.2.0 is a fork of `dap` with `MIT`, no declared MSRV and 3
  stars; `dap-types` 0.0.1 is from 2024; `debugserver-types` 0.5.0 is from 2019
  [crates-io]. `dap` and `emmy_dap_types` pass `cargo deny` with the `deny.toml` of this
  repository and build on Rust 1.89 (observed in a scratch crate).
- Risk: low to medium. GDB 14.1 or later with Python must be on the computer. The
  `seq` numbers of the added DAP events must not collide with the numbers of GDB. Windows
  is not checked.
- CI: the proxy against a scripted DAP peer; `gdb-multiarch -i=dap` from apt for
  `initialize`. The connection to a target needs a board.
- Maintenance: low. GDB keeps the DAP behaviour.

### Effort for each child issue

| Issue | A | B | C | D |
|---|---|---|---|---|
| #75 DAP server skeleton | 5 to 7 | 6 to 8 | 0 | 4 to 5 |
| #77 Run control | 4 to 6 | 3 to 4 | 0 | 0 (GDB) |
| #78 Memory, registers, disassembly | 3 to 4 | 3 to 4 | 0 | 0 (GDB) |
| #79 Breakpoints and source mapping | 25 to 37 | 6 to 10 | 0 | 0 (GDB) |
| #80 RTT and SWO output | 2 to 3 | 2 to 3 | 0 | 3 to 4 |
| #81 VS Code configuration and smoke test | 2 to 3 | 2 to 3 | 1 to 2 | 2 to 3 |
| Total | 41 to 60 | 22 to 32 | 1 to 2 | 9 to 12 |

For A, #79 contains the line table (about 5), the unwinder (8 to 12) and the variables
(12 to 20). For B and D, #81 also needs a VS Code extension or KDAB DAP, because VS Code
needs an extension for each debug type [vscode-debugger].

## Decision

The maintainer chose option B on 2026-11-30. The record first recommended option C now
and option D later; the analysis of all four options stays above for reference.

1. **B: `ocdctl dap` drives GDB through GDB/MI.** GDB does the line tables, the stack
   unwinding, the variables and the breakpoints. The debug adapter owns the DAP side, the
   GDB/MI side, and the OpenOCD session.
2. **We reject A.** It costs about 40 to 60 days and repeats probe-rs-debug. The
   shortcut through probe-rs-debug fails `cargo deny`. A DWARF unwinder is the largest
   panic risk in the workspace.
3. **Not D.** D depends on the DAP mode of GDB, which needs GDB 14.1 or later with
   Python. GDB/MI works with older GDB builds and with GDB builds without Python, for
   example some vendor toolchains, and it gives the debug adapter full control of each
   request.
4. **The GDB/MI parser is hand-written.** No maintained crate exists. It is a parser of
   untrusted input: it gets property tests and a fuzz target, as the Tcl-RPC parsers do.
   The debug adapter requests one MI version (`-i=mi3`) and checks the GDB version at the
   start.

The answer to the acceptance criteria of #74:

- difference from probe-rs and Cortex-Debug: see
  [What makes this project different](#what-makes-this-project-different);
- GDB or Tcl-only: GDB, through GDB/MI;
- go or no-go: go for option B.

## Consequences

- `openocd-cli` gets the Cargo feature `dap` and the command `ocdctl dap`. GDB with
  GDB/MI 3 (GDB 9 or later) becomes a run-time requirement of that command.
- The DAP framing is `Content-Length` plus `serde_json`. DAP types are written in the
  crate for the requests that the debug adapter supports; no DAP crate fits (see option D).
- CI tests the DAP side against a scripted DAP client, the GDB/MI parser against recorded
  GDB output, and `gdb-multiarch` from apt for the start of GDB. Stepping, stack frames
  and breakpoints need a board, because the dummy adapter opens no GDB port (observed).
- The child issues keep their scope:

| Issue | Under B |
|---|---|
| #75 DAP server skeleton | `ocdctl dap`: DAP framing, `initialize`, `launch` (start a session through `openocd::process`, write the image to flash on request, start GDB on its GDB port), `attach` (to a running OpenOCD instance), `disconnect` (stop GDB and the session); the GDB/MI process and parser |
| #77 Run control | `continue`, `pause`, `next`, `stepIn`, `stepOut`, reset; `threads` from the GDB thread list; `stopped` events from GDB/MI async records |
| #78 Memory, registers, disassembly | `readMemory`, `writeMemory`, `disassemble`, registers as a scope, through GDB/MI |
| #79 Breakpoints and source mapping | `setBreakpoints`, `setFunctionBreakpoints`, `setInstructionBreakpoints`, `stackTrace`, `scopes`, `variables` through GDB/MI |
| #80 RTT and SWO output | RTT data from the OpenOCD session as DAP `output` events |
| #81 VS Code configuration and smoke test | a minimal VS Code extension or a `launch.json` for a generic DAP extension, an nvim-dap example, and a board test on the STM32F3Discovery |

## Sources

We read all sources on 2026-11-30.

- [dap-overview] Debug Adapter Protocol, overview:
  <https://microsoft.github.io/debug-adapter-protocol/overview>
- [dap-spec] Debug Adapter Protocol, specification:
  <https://microsoft.github.io/debug-adapter-protocol/specification>
- [ocd-texi] OpenOCD manual at the tag `v0.12.0`, sections "Breakpoint and Watchpoint
  commands", "ARM Architecture", "Target types" and "RTOS Support":
  <https://github.com/openocd-org/openocd/blob/v0.12.0/doc/openocd.texi>
- [ocd-armv4_5] OpenOCD source at `v0.12.0`, `handle_arm_disassemble_command`:
  <https://github.com/openocd-org/openocd/blob/v0.12.0/src/target/armv4_5.c>
- [ocd-gdb-server] OpenOCD source at `v0.12.0`, `gdb_target_add_one` in
  `src/server/gdb_server.c` and `target_supports_gdb_connection` in
  `src/target/target.c`:
  <https://github.com/openocd-org/openocd/blob/v0.12.0/src/server/gdb_server.c>
- [ocd-testee] OpenOCD source at `v0.12.0`, `testee_target`:
  <https://github.com/openocd-org/openocd/blob/v0.12.0/src/target/testee.c>
- [gdb-news] GDB news, release of GDB 14.1 on 2023-12-03:
  <https://www.sourceware.org/gdb/news/>
- [gdb-interp] GDB manual, "Command Interpreters":
  <https://sourceware.org/gdb/current/onlinedocs/gdb.html/Interpreters.html>
- [gdb-dap] GDB manual, "Debugger Adapter Protocol":
  <https://sourceware.org/gdb/current/onlinedocs/gdb.html/Debug-Adapter-Protocol.html>
- [gdb-mi-versions] GDB manual, "GDB/MI Development and Front Ends":
  <https://sourceware.org/gdb/current/onlinedocs/gdb.html/GDB_002fMI-Development-and-Front-Ends.html>
- [ubuntu-gdb] Ubuntu package `gdb-multiarch` in noble:
  <https://packages.ubuntu.com/noble/gdb-multiarch>
- [probe-rs-docs] probe-rs debugger docs: <https://probe.rs/docs/tools/debugger/>
- [probe-rs-readme] probe-rs README: <https://github.com/probe-rs/probe-rs>
- [probe-rs-dap-types] DAP types inside probe-rs-tools:
  <https://github.com/probe-rs/probe-rs/tree/master/probe-rs-tools/src/bin/probe-rs/cmd/dap_server/debug_adapter/dap>
- [cortex-debug] Cortex-Debug README: <https://github.com/Marus/cortex-debug>
- [vscode-debugger] VS Code, "Debugger Extension":
  <https://code.visualstudio.com/api/extension-guides/debugger-extension>
- [kdab-dap] KDAB DAP extension:
  <https://marketplace.visualstudio.com/items?itemName=KDAB.dap>
- [crates-io] crates.io API, `https://crates.io/api/v1/crates/<name>`, for `dap`,
  `dap-types`, `emmy_dap_types`, `debugserver-types`, `gimli`, `addr2line`, `object`,
  `probe-rs-debug`, `gdb_mi`, `gdbmi` and `serde_gdbmi`
- [rustsec] <https://rustsec.org/advisories/RUSTSEC-2025-0141> and
  <https://rustsec.org/advisories/RUSTSEC-2026-0344>
