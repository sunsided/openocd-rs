# openocd-cli

`ocdctl` is a command line tool that controls [OpenOCD](https://openocd.org/) through its
Tcl-RPC interface. It is a thin shell over the crate
[`openocd`](https://github.com/sunsided/openocd-rs/tree/main/crates/openocd).

The terms that this project uses are defined in the
[glossary](https://github.com/sunsided/openocd-rs/blob/main/GLOSSARY.md).

## The OpenOCD instance

Each command needs an OpenOCD instance. There are two ways to get one:

- **Attach.** Without `-f` and `-c`, `ocdctl` uses an OpenOCD that runs already. The address
  of its Tcl port is the value of `--attach <HOST:PORT>`, or the environment variable
  `OPENOCD_TCL_ADDR`, or `127.0.0.1:6666`.
- **Session.** With `-f <SCRIPT>` or `-c <COMMAND>`, `ocdctl` starts its own OpenOCD on a
  free Tcl port and stops it at the end. OpenOCD gets the `-f` and `-c` options in the
  sequence of the command line. `-s <DIR>` adds a search directory. `--openocd <PATH>`
  selects the binary. The default binary is the value of the environment variable
  `OPENOCD`, or `openocd` on `PATH`.

Put `-f`, `-c` and `-s` before the name of the command. The other options can be before or
after it.

```sh
ocdctl status
ocdctl --attach 192.0.2.7:6666 --json targets
ocdctl -f interface/stlink.cfg -f target/stm32f3x.cfg flash firmware.elf --verify --reset
ocdctl configs board stm32
ocdctl rpc "adapter name"
```

A session is stopped in a clean way after the command, after an error, after a timeout and
after Ctrl-C. If the first attempt to stop OpenOCD is still in progress, a second Ctrl-C
kills OpenOCD. `-v` shows the log of the session on the standard error. If OpenOCD does not
start, its last log lines are always shown.

## Commands

| Command | What it does |
|---|---|
| `status` | Shows the version, the adapter, the transport and the targets |
| `targets` | Lists the targets with their states |
| `halt [--target <NAME>] [--wait <SECONDS>]` | Halts a target and waits until it is halted |
| `resume [--target <NAME>]` | Resumes a target |
| `step [--target <NAME>]` | Runs one instruction |
| `reset [run\|halt\|init]` | Resets all targets |
| `flash <IMAGE> [--address <ADDRESS>] [--verify] [--reset]` | Writes an image file to flash |
| `flash banks` | Lists the flash banks |
| `adapters`, `transports` | List what this build of OpenOCD has |
| `configs [all\|interface\|board\|target\|other] [QUERY]` | Lists the config scripts in the search path. Needs no OpenOCD |
| `configs --refs <SCRIPT>` | Shows the scripts that a config script pulls in |
| `events [--count <N>] [--trace]` | Prints the notifications of OpenOCD until interrupted |
| `rtt setup <ADDRESS> <SIZE> [--id <ID>]`, `rtt start`, `rtt stop`, `rtt channels` | Control RTT |
| `rtt server start <PORT> [CHANNEL]`, `rtt server stop <PORT>` | Control the TCP server of OpenOCD for one RTT channel |
| `rtt stream <PORT> [--channel <N>]` | Prints the data of one RTT channel until interrupted |
| `rpc <TCL> [--raw]` | Runs one Tcl command and prints its reply |
| `peripheral --svd <FILE> <PERIPH>[.<REG>] [--allow-side-effects]` | Reads registers by their names in an SVD file and decodes their fields. Needs the feature `svd` |
| `completions <SHELL>` | Prints a completion script for bash, zsh, fish, PowerShell or elvish |
| `mcp [--allow <SCOPE>]...` | Serves the tools to an AI agent on stdin and stdout. Needs the feature `mcp`, see [MCP server](#mcp-server) |
| `dap [--gdb <PATH>]` | A debug adapter for an editor on stdin and stdout. Needs the feature `dap`, see [Debug adapter](#debug-adapter) |
| `tui` | An interactive terminal UI. Needs the feature `tui`, see [Terminal UI](#terminal-ui) |

`ocdctl <COMMAND> --help` shows the details of a command.

`flash <IMAGE>` is a destructive operation, and `ocdctl` asks no question before it. OpenOCD
resets and halts all targets, erases each flash sector that the image touches and writes
the image. OpenOCD reads the image file, so the path is a path on the computer of OpenOCD.
OpenOCD reports no progress on the Tcl port. In a session, `ocdctl` shows the log of
OpenOCD while the write is in progress.

`--timeout <SECONDS>` sets the time limit for the start of OpenOCD, each connection and the
command. The default is 10 seconds. `flash <IMAGE>` and `rpc` have a limit only when the
option is given, because a write to flash or a command such as `dump_image` can take
minutes. `halt` gets the time of `--wait` in addition. `events` and `rtt stream` have no
limit after the connection is open. After a timeout, `ocdctl` stops to wait, but OpenOCD
does not stop the command: it can continue to run it.

## Output

The default output is plain text for a person. It is not a stable interface.

With `--json`, a command writes one JSON document on one line of the standard output.
`events` and `rtt stream` write one document for each line (JSON Lines). The fields below
are stable. A later version can add fields.

| Command | Document |
|---|---|
| `status` | `{"version", "adapter", "transport", "targets": [...]}`. `adapter` and `transport` are `null` when OpenOCD has none |
| `targets` | `{"targets": [{"name", "state", "type", "endian", "current"}]}` |
| `halt`, `resume`, `step`, `reset`, `rtt setup`, `rtt start`, `rtt stop`, `rtt server start`, `rtt server stop` | `{"action": "<command>"}` |
| `flash <IMAGE>` | `{"image", "address", "verified", "reset"}`. `address` is `null` without `--address` |
| `flash banks` | `{"banks": [{"name", "driver", "base", "size", "bus_width", "chip_width", "target"}]}` |
| `adapters` | `{"adapters": ["<name>"]}` |
| `transports` | `{"transports": ["<name>"]}` |
| `configs` | `{"configs": [{"kind", "name", "path"}]}` |
| `configs --refs` | `{"script", "path", "references": ["<name>"]}` |
| `events` | `{"type": "target_event", "event"}`, `{"type": "target_state", "state"}`, `{"type": "target_reset", "mode"}`, `{"type": "target_trace", "data"}` or `{"type": "unknown", "text"}` |
| `rtt channels` | `{"up": [{"name", "size", "flags"}], "down": [...]}` |
| `rtt stream` | `{"data": "<hexadecimal text>"}` |
| `rpc` | `{"reply": "<text>"}` |
| `peripheral` | `{"registers": [{"path", "address", "size", "access", "value", "skipped", "fields": [{"name", "offset", "width", "value", "enum"}]}]}`. `value` is `null` and `skipped` has the reason for a register that was not read |

Addresses and sizes are JSON numbers. Trace data and RTT data are hexadecimal text with two
digits for each byte.

With `--json`, an error is one JSON object on one line of the standard error. The standard
output then has no error text:

```json
{"error":{"kind":"connect","exit_code":3,"message":"cannot connect to OpenOCD at 127.0.0.1:6666: ...","log":[]}}
```

`kind` is the name in the table below. `log` has the last log lines of an OpenOCD that did
not start. A usage error is always plain text, because the command line parser writes it.

## Exit codes

| Code | `kind` | Meaning |
|---|---|---|
| 0 | | Success. Also when the reader of the standard output closed the pipe |
| 1 | `failure` | A failure that has no other code |
| 2 | `usage` | Usage error |
| 3 | `connect` | No connection to OpenOCD, or OpenOCD did not start |
| 4 | `command` | OpenOCD ran a command and the command failed |
| 5 | `timeout` | The command did not complete in the permitted time |
| 6 | `unsupported` | This OpenOCD does not have a command that the operation needs |
| 130 | `interrupted` | Ctrl-C, or `SIGTERM` on Unix |

## Ctrl-C

At Ctrl-C, `ocdctl` stops the command, stops the RTT server that `rtt stream` started,
stops its session and ends with the exit code 130. On Unix, `SIGTERM` does the same. On
Windows, only Ctrl-C is handled: Ctrl-Break and a closed console window end the process
at once, and the operating system then stops the OpenOCD of a session.

## MCP server

`ocdctl mcp` is a [Model Context Protocol](https://modelcontextprotocol.io/) server. An AI
agent, for example Claude Desktop or Claude Code, starts it and uses its tools. The server
uses the stdio transport: it reads JSON-RPC messages on the standard input and writes them
on the standard output. The log of a session goes to the standard error with `-v`. The
server has no network listener.

The server is part of the feature `mcp`. The default build does not have it:

```sh
cargo install --path crates/openocd-cli --features mcp
```

The server gets its OpenOCD instance as each other command does: `--attach <HOST:PORT>`,
or a session with `-f`, `-c` and `-s` before `mcp`. The instance stays for the life of the
server. The server ends when its standard input closes, and stops its session then. A
signal also stops the session.

### Scopes

Each tool belongs to a scope. Only `inspect` is on by default. Each other scope needs
`--allow <SCOPE>`, for example `--allow control --allow flash`. The server does not list a
tool of a scope that is off, and it refuses a call to such a tool as a call to an unknown
tool.

| Scope | Tools | What the tools change |
|---|---|---|
| `inspect` | `version`, `status`, `targets`, `target_state`, `read_memory`, `read_registers`, `flash_banks`, `adapters`, `transports`, `configs`, `capabilities` | Nothing. A read of a peripheral register can have side effects in the hardware |
| `control` | `halt`, `resume`, `step`, `reset` | The run state of the targets. `reset` can lose the contents of RAM |
| `memory-write` | `write_memory`, `write_register` | Target memory and registers |
| `flash` | `program` | Flash memory: OpenOCD erases each sector that the image touches |
| `raw-command` | `rpc` | Everything: the tool runs each Tcl command. This scope includes all other scopes |

The arguments:

- An address or a value of 64 bits is a JSON integer, or text with `0x` and 1 to 16
  hexadecimal digits, for example `"0x20000000"`.
- `read_memory` and `write_memory` take 1 to 1024 elements of 8, 16, 32 or 64 bits.
  `read_registers` takes 1 to 64 names. `halt` waits 1 to 60 seconds (default 5).
- `program` compares the flash with the image after the write (`verify`, default `true`).
  It resets the targets only with `reset: true`.
- `configs` returns at most 200 scripts. It reads the script directories on the computer of
  the server and needs no OpenOCD.

The server checks each argument. A refused argument and a failed OpenOCD command are tool
errors with the text of the error. In a session, a tool error also has the last 20 lines
of the OpenOCD log. Memory and register values in the results are hexadecimal text. Each
call has the time limit of `--timeout` (default 10 seconds). `program` and `rpc` have a
limit only when `--timeout` is given, as on the command line. The server runs one call at
a time, so a slow `rpc` call delays the calls after it. Give `--timeout` to the server to
limit each call.

### Client configuration

Claude Desktop (`claude_desktop_config.json`), with an OpenOCD that runs already:

```json
{
  "mcpServers": {
    "openocd": {
      "command": "ocdctl",
      "args": ["mcp", "--attach", "127.0.0.1:6666"]
    }
  }
}
```

Claude Code, with the `control` scope and a session that `ocdctl` starts itself:

```sh
claude mcp add openocd -- ocdctl -f interface/stlink.cfg -f target/stm32f3x.cfg mcp --allow control
```

The same server in the file `.mcp.json` of a project:

```json
{
  "mcpServers": {
    "openocd": {
      "command": "ocdctl",
      "args": ["mcp", "--attach", "127.0.0.1:6666"]
    }
  }
}
```

## Debug adapter

`ocdctl dap` is a debug adapter for the
[Debug Adapter Protocol](https://microsoft.github.io/debug-adapter-protocol/) (DAP). A DAP
client, for example an editor, starts it and sends DAP messages on its standard input.
The debug adapter starts GDB, connects GDB to the GDB port of OpenOCD and translates the
DAP requests into GDB/MI commands. GDB reads the ELF file and does the source-level work.
The standard output has only DAP messages. The GDB log stream, the messages that the debug
adapter cannot read and, with `-v`, the log of a session go to the standard error.

The debug adapter is part of the feature `dap`. The default build does not have it:

```sh
cargo install --path crates/openocd-cli --features dap
```

GDB must be version 9 or later, because the debug adapter uses GDB/MI 3. `--gdb <PATH>`
selects the program. Without it, the debug adapter uses the first of `gdb-multiarch`,
`arm-none-eabi-gdb` and `gdb` on `PATH`. GDB starts at the DAP request `initialize`. If
GDB is missing or too old, `initialize` fails with the reason.

The debug adapter gets its OpenOCD instance from the DAP request `launch` or `attach`, not
from `-f`, `-c` and `--attach`. `-s`, `--openocd`, `--timeout` and `-v` apply as for the
other commands.

### Debug configuration

The arguments of `launch` start a session:

| Field | Type | Meaning |
|---|---|---|
| `openocdArgs` | array of strings | The arguments for OpenOCD: `-f <SCRIPT>`, `-c <COMMAND>` and `-s <DIR>` (also `--file`, `--command`, `--search`), in the sequence of the OpenOCD command line. At least one `-f` or `-c` is necessary |
| `program` | string | Optional. The ELF file. GDB reads its symbols. A relative path starts at the working directory of `ocdctl` |
| `flash` | boolean | Optional, default `false`. Writes `program` to flash with the `program` procedure of OpenOCD before GDB connects. This is a destructive operation, as `ocdctl flash` is |

```json
{
  "type": "ocdctl",
  "request": "launch",
  "name": "STM32F3Discovery",
  "openocdArgs": ["-f", "board/stm32f3discovery.cfg"],
  "program": "${workspaceFolder}/target/thumbv7em-none-eabihf/debug/firmware",
  "flash": true
}
```

The session opens its GDB port on a free port. With more than one target, GDB connects to
the GDB port that OpenOCD reported last. Use `attach` to select another one.

The arguments of `attach` connect to an OpenOCD that runs already:

| Field | Type | Meaning |
|---|---|---|
| `gdbAddress` | string | Optional, default `127.0.0.1:3333`. The address of the GDB port, as `host:port` |
| `program` | string | Optional. The ELF file. GDB reads its symbols |
| `tclAddress` | string | Optional. The address of the Tcl port of the OpenOCD instance, as `host:port`. `rtt` and `swo` need it |
| `rtt` | object | Optional. RTT output, see [RTT output](#rtt-output). Needs `tclAddress` |
| `swo` | object | Optional. SWO output, see [SWO output](#swo-output). Needs `tclAddress` |

`launch` also takes `rtt` and `swo`. The debug adapter ignores the other fields, for example `type`,
`request` and `name`.

### RTT output

With `rtt`, the debug adapter sends the data of RTT up-channels to the DAP client as
`output` events. It sets up RTT in OpenOCD (`rtt setup`), starts one RTT server of
OpenOCD for each channel (`rtt server start`) and reads the TCP stream of each server.

| Field of `rtt` | Type | Meaning |
|---|---|---|
| `address` | number or string | The start of the search range for the control block. A string can be hexadecimal with `0x`, because JSON has no hexadecimal numbers |
| `size` | number | The size of the search range in bytes |
| `id` | string | Optional, default `SEGGER RTT`. The ID of the control block |
| `channels` | array | Optional, default channel 0 as `stdout`. Each element has `channel` (the number), `category` (optional, default `stdout`: the category of the `output` events) and `port` (optional: the TCP port of the RTT server; the default is a free port of this computer) |

```json
{
  "type": "ocdctl",
  "request": "attach",
  "name": "Attach with RTT",
  "tclAddress": "127.0.0.1:6666",
  "rtt": {
    "address": "0x200000bc",
    "size": 16,
    "channels": [{ "channel": 0 }, { "channel": 1, "category": "rtt1" }]
  }
}
```

OpenOCD searches the control block once at each `rtt start`. After a reset the firmware
has not yet written it. Thus the debug adapter sends `rtt start` up to 10 times, one
second after the end of each search, until OpenOCD has the control block. After a failed
search, the next one waits while the target is halted, for example at the entry stop. A search is
slow: 32 KiB took 4.6 seconds with a CMSIS-DAP adapter on a SAMD21. Give a small range,
for example the address of `_SEGGER_RTT` from the map file and a size of 16. The debug
console shows when OpenOCD found the control block, and the reason of a failure. A
failure of RTT does not fail `launch` or `attach`. The end of the debug run sends `rtt
stop` and `rtt server stop` for each server, also to an OpenOCD that `attach` found.

Without `port`, the debug adapter selects a free port of this computer. That works when
OpenOCD runs on this computer. For an OpenOCD on another computer, give `port`.

### SWO output

With `swo`, the debug adapter sends the writes of the firmware to ITM stimulus ports to
the DAP client as `output` events. It opens a notification connection with trace data
(`tcl_notifications on; tcl_trace on`), sets up the TPIU of OpenOCD for SWO in UART mode
(`<tpiu> disable`, `<tpiu> configure -protocol uart -output - -traceclk <HZ> [-pin-freq
<HZ>]`, `<tpiu> enable`), turns on the ports (`itm port <N> on`) and decodes the ITM
packets of the trace notifications. The target needs a TPIU object in its config script,
for example `stm32f3x.tpiu` of `target/stm32f3x.cfg`, and a Cortex-M3, M4 or M7.

| Field of `swo` | Type | Meaning |
|---|---|---|
| `traceClock` | number | The trace clock (`TRACECLKIN`) in Hz: usually the core clock of the running firmware. A wrong value gives no data or wrong data |
| `pinFrequency` | number | Optional. The data rate of the SWO pin in Hz. The default is the highest rate of the adapter. An ST-LINK/V2 takes at most 2 MHz, and `traceClock` divided by it must be close to a whole number |
| `tpiu` | string | Optional. The TPIU object of OpenOCD. The default is the only one that `tpiu names` lists |
| `ports` | array | Optional, default port 0 as `stdout`. Each element has `port` (0 to 31) and `category` (optional, default `stdout`: the category of the `output` events) |

```json
{
  "type": "ocdctl",
  "request": "launch",
  "name": "STM32F3Discovery with SWO",
  "openocdArgs": ["-f", "board/stm32f3discovery.cfg"],
  "program": "${workspaceFolder}/target/thumbv7em-none-eabihf/debug/firmware",
  "swo": { "traceClock": 8000000, "pinFrequency": 2000000 }
}
```

A failure of SWO does not fail `launch` or `attach`; the debug console shows the reason.
The end of the debug run sends `<tpiu> disable`, also to an OpenOCD that `attach` found.
SWO needs a wire from the SWO pin to the adapter, and the firmware must turn on the clock
of the GPIO port of that pin (port B for PB3 on an STM32F3). On the STM32F3 Discovery, the
solder bridge SB10 connects PB3 to the onboard ST-LINK; it was open on the tested board.
Observed with an STLINK-V3SET on the SWD header of that board, OpenOCD 0.12.0 and `attach`:
the lines of the firmware arrive as `stdout` events, one line each 500 ms, as the firmware
writes them.

### Requests

| DAP request | What the debug adapter does |
|---|---|
| `initialize` | Starts GDB, checks its version, and returns the DAP capabilities |
| `launch`, `attach` | Connects GDB with `-target-select extended-remote`. GDB stops the target. The DAP event `initialized` follows the response |
| `configurationDone` | Marks the end of the configuration. If the target is halted, the DAP event `stopped` with the reason `entry` follows |
| `threads` | The threads of GDB (`-thread-info`). Before the connection, the list is empty. GDB refuses `-thread-info` while the target runs, and the list is then the one of the last stop |
| `continue` | `-exec-continue`. All threads run |
| `pause` | `-exec-interrupt`. The DAP event `stopped` with the reason `pause` follows |
| `next`, `stepIn`, `stepOut` | `-exec-next`, `-exec-step`, `-exec-finish` for the thread. With the granularity `instruction`, `next` and `stepIn` use `-exec-next-instruction` and `-exec-step-instruction` |
| `restart` | Resets the target: `monitor reset halt` through GDB, then a flush of the register cache of GDB. The DAP event `stopped` with the reason `entry` follows. A running target is halted first |
| `stackTrace` | The frames of `-stack-list-frames`, with the source file and line when GDB knows them. A page after the last frame is empty |
| `readMemory` | `-data-read-memory-bytes`. The data is the readable part from the start, in base64. The rest is `unreadableBytes`. At most 32 KiB for each request |
| `writeMemory` | `-data-write-memory-bytes`. At most 32 KiB for each request. GDB writes all bytes or none, thus `allowPartial` has no effect |
| `disassemble` | `-data-disassemble` with source lines. The response has exactly `instructionCount` instructions, at most 1024. A position that GDB cannot disassemble is an instruction with the `presentationHint` `invalid` |
| `setBreakpoints` | Replaces the breakpoints of one file: `-break-delete` for the old ones, `-break-insert --source <path> --line <line>` for each new one. The response has the line of GDB, which can be after the requested line |
| `setFunctionBreakpoints` | Replaces the function breakpoints: `-break-insert <name>` |
| `setInstructionBreakpoints` | Replaces the instruction breakpoints: `-break-insert *<address>` |
| `scopes` | Two scopes for each frame: `Locals` and `Registers` |
| `variables` | The locals (`-stack-list-variables`, then `-var-create` for each), the children of a value (`-var-list-children`), or the registers (`-data-list-register-values`, in hexadecimal) |
| `setVariable` | `-var-assign` for a local or a child, an assignment to the register for a register. This writes to the target |
| `evaluate` | The expression as a GDB variable object, read-only: see below |
| `disconnect` | Detaches GDB, stops GDB, and stops a session that `launch` started. A running target is halted first, because GDB refuses to detach from it |

The DAP capabilities are `supportsConfigurationDoneRequest`, `supportsRestartRequest`
(the reset), `supportsSteppingGranularity`, `supportsReadMemoryRequest`,
`supportsWriteMemoryRequest`, `supportsDisassembleRequest`, `supportsFunctionBreakpoints`,
`supportsInstructionBreakpoints`, `supportsSetVariable` and `supportsEvaluateForHovers`.
The debug adapter refuses each other DAP request. Breakpoints have no conditions, hit
counts or log messages.

The DAP breakpoint id is the GDB breakpoint number. A location that GDB refuses gives a
breakpoint with `verified: false` and the message of GDB. A stop at a breakpoint gives
`hitBreakpointIds`. GDB selects hardware or software breakpoints: OpenOCD gives GDB a
memory map, and GDB uses hardware breakpoints in the flash regions. A target has few
hardware breakpoints (4 on a SAMD21), and one function can have more than one location.
GDB inserts the breakpoints when the target resumes. With too many, GDB does not resume
the target, or stops it after one step over the breakpoint at the program counter: the
DAP client gets an `output` event with the reason and a `stopped` event with the reason
`exception`, and the GDB log on the standard error names the breakpoint. GDB refuses to
change breakpoints while the target runs. The debug adapter then halts the target,
changes the breakpoints and lets the target run again, without a `stopped` event.

A variables reference is valid until the target runs again. The limits are 4096
references for each stop, 16 levels of children, 1000 children and 256 locals for each
request, and 1024 registers. A value beyond a limit has no children. The members of the
C++ access groups `public`, `private` and `protected` show directly as children.

`evaluate` does not change the target, in each context (`watch`, `hover`, `repl` and the
others). The debug adapter sets `may-call-functions off` in GDB at the start, and
`may-write-memory off` and `may-write-registers off` for the time of each evaluation.
GDB then refuses an assignment or a function call in the expression. The `repl` context
takes expressions, not GDB commands. Use `setVariable` to change a value.

A memory reference is an address: `0x` and hexadecimal digits, or decimal digits. The
memory requests and `disassemble` need a halted target, because GDB refuses them while the
target runs. `writeMemory` changes the target memory. The debug adapter writes only when
the DAP client sends the request. Do not write to flash with it: GDB is expected to refuse
writes to a flash region of the memory map that OpenOCD gives, but this is not checked. A memory read with a CMSIS-DAP adapter can be slow (about 7 KiB/s on a
SAMD21), thus a large read can need a larger `--timeout`. `disassemble` estimates the start
of the instructions before the address with 4 bytes for each instruction. On a target with
instructions of different lengths, the first instructions of such a window can be wrong.

Lines and columns follow `linesStartAt1` and `columnsStartAt1` of `initialize`.

GDB thread numbers are the DAP thread ids. Without an RTOS, OpenOCD gives GDB one thread
for the target behind the GDB port. With `-rtos hwthread`, each core of the target is a
thread.

The DAP events come from the execution records of GDB: `*stopped` gives `stopped`, with
the reason `breakpoint`, `data breakpoint`, `step`, `pause` (`SIGINT`), `exception` (other
signals) or `entry` (a stop without reason, for example at the connection). GDB reasons
outside this list go to the DAP client unchanged. A `*running` that no DAP request caused
gives `continued`. An exit of the program gives `exited` and `terminated`, and the end of
GDB gives `terminated`. `disconnect` ignores
`terminateDebuggee`, because a debug adapter cannot end the firmware: the debug adapter
does not declare `supportTerminateDebuggee`. What the target does after the detach depends
on OpenOCD and its config scripts, for example on a handler for the target event
`gdb-detach`. An OpenOCD that `attach` found is never stopped.

The debug adapter also ends at the end of its standard input and after a signal. In each
case it stops GDB and its session.

### VS Code

VS Code finds a debug adapter only through an extension that declares the debug type. The
directory [`editors/vscode`](https://github.com/sunsided/openocd-rs/tree/main/editors/vscode)
has a small extension for the type `ocdctl`. It starts `ocdctl dap` for each debug run,
and it gives VS Code the fields of `launch` and `attach` for completion and checks in
`launch.json`. The extension is not on the Visual Studio Marketplace. Install it from a
package file:

```sh
cd editors/vscode
npx @vscode/vsce package --no-dependencies --skip-license
code --install-extension ocdctl-0.1.0.vsix
```

The extension has two settings:

| Setting | Default | Meaning |
|---|---|---|
| `ocdctl.path` | `ocdctl` | The program. A name without a directory is found on `PATH` |
| `ocdctl.args` | `["dap"]` | The arguments. They must contain `dap`, for example `["-v", "dap", "--gdb", "arm-none-eabi-gdb"]` |

The debug adapter starts in the workspace folder, thus a relative `program` starts there.
An example `.vscode/launch.json`, with one configuration that starts OpenOCD and one that
attaches to an OpenOCD that runs already:

```json
{
  "version": "0.2.0",
  "configurations": [
    {
      "type": "ocdctl",
      "request": "launch",
      "name": "Launch with OpenOCD",
      "openocdArgs": ["-f", "board/stm32f3discovery.cfg"],
      "program": "${workspaceFolder}/target/thumbv7em-none-eabihf/debug/firmware"
    },
    {
      "type": "ocdctl",
      "request": "attach",
      "name": "Attach with RTT",
      "gdbAddress": "127.0.0.1:3333",
      "tclAddress": "127.0.0.1:6666",
      "program": "${workspaceFolder}/build/firmware.elf",
      "rtt": { "address": "0x200000bc", "size": 16 }
    }
  ]
}
```

Add `"flash": true` to the `launch` configuration to write the program before the debug
run. The output of RTT channel 0 shows in the debug console.

A test of the extension checks that the fields in its `package.json` are the fields of the
debug adapter. VS Code itself is not part of the tests.

### Neovim

[nvim-dap](https://github.com/mfussenegger/nvim-dap) starts a debug adapter from its own
configuration and needs no extension. A configuration for `init.lua`:

```lua
local dap = require('dap')

dap.adapters.ocdctl = {
  type = 'executable',
  command = 'ocdctl',
  args = { 'dap' },
}

dap.configurations.rust = {
  {
    type = 'ocdctl',
    request = 'attach',
    name = 'Attach to OpenOCD',
    gdbAddress = '127.0.0.1:3333',
    program = '${workspaceFolder}/build/firmware.elf',
  },
  {
    type = 'ocdctl',
    request = 'launch',
    name = 'Launch with OpenOCD',
    openocdArgs = { '-f', 'board/stm32f3discovery.cfg' },
    program = '${workspaceFolder}/build/firmware.elf',
  },
}
```

nvim-dap sends the fields of the configuration as the arguments of `launch` and `attach`,
and it replaces `${workspaceFolder}`. This configuration was not tested with Neovim.

## Terminal UI

`ocdctl tui` is an interactive terminal UI. It shows the USB adapters of this computer, the
OpenOCD instance, the targets with their states, the log of a session and the output of
RTT channel 0. The UI is part of the feature `tui`. The default build does not have it:

```sh
cargo install --path crates/openocd-cli --features tui
```

The UI gets its OpenOCD instance as each other command does: `--attach <HOST:PORT>`, or a
session with `-f`, `-c` and `-s` before `tui`. In the UI, `a` attaches to another address,
and `s` starts a session for the selected USB adapter: select a board or target script, and
the UI starts OpenOCD with the interface script of the adapter and that script. The serial
number of the adapter goes to OpenOCD only when two equal adapters are connected (OpenOCD
0.12.0 stops on `adapter serial` with a CMSIS-DAP v1 adapter).

- **Adapters:** the list changes when a device is plugged in or removed (hot-plug events of
  the operating system, no polling). Each row has the USB IDs, the vendor, the product, the
  serial number and the interface script of OpenOCD, when the device is a known adapter.
  The table of known adapters is `openocd::config::adapters`, from
  `contrib/60-openocd.rules` of OpenOCD 0.12.0.
- **Targets:** the states come from the notifications of OpenOCD.
- **Actions:** `h` halts and `c` resumes the selected target, `r` resets all targets, `f`
  writes an image to flash, `t` runs a Tcl command and `R` sets up and starts RTT. Flash
  and reset ask for a confirmation first.
- **Peripherals:** with the features `tui` and `svd`, `ocdctl tui --svd <FILE>` reads the
  registers of a peripheral or of one register path (`p`, then for example `PORT` or
  `DSU.DID`) and decodes their fields. It skips registers whose read changes the target, as
  `ocdctl peripheral` does without `--allow-side-effects`.

`?` shows all keys. `q` or Ctrl-C ends the UI with the exit code 0; a signal from outside
ends it with 130. In each case, the UI restores the terminal and stops the session that it
started.

## Security

The Tcl-RPC port of OpenOCD has no authentication and no encryption. A client that can
connect can erase flash memory and write target memory. Keep the port on localhost.

The MCP server inherits this. The scopes limit what the agent can do through the server.
They do not limit other processes that can connect to the Tcl port. A process that can
reach the Tcl port controls the debugger, flash erase included. Use `--attach` only with an
address on localhost, and give the agent the smallest set of scopes. `raw-command` gives
the agent each command of OpenOCD.

The GDB port has no authentication either. A process that can connect to it controls the
target. The debug adapter has no network listener. Use `gdbAddress` only with an address
on localhost.

## Licence

Licensed under one of these licences, at your option:

- European Union Public Licence 1.2 ([LICENSE-EUPL-1.2](https://github.com/sunsided/openocd-rs/blob/main/LICENSE-EUPL-1.2))
- MIT licence ([LICENSE-MIT](https://github.com/sunsided/openocd-rs/blob/main/LICENSE-MIT))
- Apache License 2.0 ([LICENSE-Apache-2.0](https://github.com/sunsided/openocd-rs/blob/main/LICENSE-Apache-2.0))
