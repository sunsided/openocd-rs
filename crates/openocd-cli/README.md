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
| `completions <SHELL>` | Prints a completion script for bash, zsh, fish, PowerShell or elvish |

`ocdctl <COMMAND> --help` shows the details of a command.

`flash <IMAGE>` is a destructive operation, and `ocdctl` asks no question before it. OpenOCD
resets and halts all targets, erases each flash sector that the image touches and writes
the image. OpenOCD reads the image file, so the path is a path on the computer of OpenOCD.
OpenOCD reports no progress on the Tcl port. In a session, `ocdctl` shows the log of
OpenOCD while the write is in progress.

`--timeout <SECONDS>` sets the time limit for the start of OpenOCD, each connection and the
command. The default is 10 seconds. `flash <IMAGE>` has a limit only when the option is
given. `halt` gets the time of `--wait` in addition. `events` and `rtt stream` have no limit after the connection is open.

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

## Security

The Tcl-RPC port of OpenOCD has no authentication and no encryption. A client that can
connect can erase flash memory and write target memory. Keep the port on localhost.

## Licence

Licensed under one of these licences, at your option:

- European Union Public Licence 1.2 ([LICENSE-EUPL-1.2](https://github.com/sunsided/openocd-rs/blob/main/LICENSE-EUPL-1.2))
- MIT licence ([LICENSE-MIT](https://github.com/sunsided/openocd-rs/blob/main/LICENSE-MIT))
- Apache License 2.0 ([LICENSE-Apache-2.0](https://github.com/sunsided/openocd-rs/blob/main/LICENSE-Apache-2.0))
