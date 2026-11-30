# OpenOCD compatibility matrix

CI runs the live tests (`cargo test --workspace --all-features -- --ignored --skip hardware_`)
against three OpenOCD builds with the dummy adapter. This page lists the builds, how CI
gets them, and the replies that differ between them.

## Builds

| Variant | Version text | Source | CI job |
|---|---|---|---|
| 0.12.0 | `Open On-Chip Debugger 0.12.0` | Ubuntu package `openocd` | `live tests (OpenOCD)` |
| Upstream master | `Open On-Chip Debugger 0.12.0+dev-02836-gdc0165277 (<build date>)` | commit `dc01652778db960b079c131c091ce9d4c98ce9ef` of [openocd-org/openocd](https://github.com/openocd-org/openocd) (2026-11-26), built from source | `live tests (OpenOCD master)` |
| Espressif fork | `Open On-Chip Debugger v0.12.0-esp32-20260831 (2026-08-31-22:04)` | release `v0.12.0-esp32-20260831` of [espressif/openocd-esp32](https://github.com/espressif/openocd-esp32) (2026-09-03), `openocd-esp32-linux-amd64-0.12.0-esp32-20260831.tar.gz`, SHA-256 `89dcf8efc32296fa5c1f1cfb0268b82a2f14ce9b9cdcf76e817c51365aee6e5a` | `live tests (OpenOCD esp32)` |

[`scripts/openocd-variant.sh`](../scripts/openocd-variant.sh) has the pins and installs
upstream master and the Espressif fork. CI keeps the result in the Actions cache, with the
runner image and the hash of the script in the key. A change of a pin thus builds again.

- **Upstream master** is built with `--enable-dummy --enable-internal-jimtcl`, thus with the
  jimtcl 0.84 that the commit bundles. The clone and build took 80 s on 20 cores (5 minutes of CPU time), thus expect a few
  minutes on a hosted runner when the cache misses. The
  abbreviated hash in the version text depends on the clone (`gdc016527` from the
  blob-less clone of the script).
- **xPack OpenOCD** is not used as the upstream snapshot. Its latest release, `v0.12.0-7`
  (2025-10-05), is more than one year older than master.
- **The Espressif fork** ends OpenOCD when `init` finds no valid JTAG scan chain. The source
  of the release (`src/jtag/core.c`, `jtag_init_inner`) has `/* ESPRESSIF: Fail on ID
  mismatch */ return ERROR_FAIL;` where upstream continues with "Trying to use configured
  scan chain anyway...". The dummy adapter has no scan chain. Thus the script installs a
  wrapper that starts the fork with `-c "proc jtag_init {} {}"`, which replaces the scan
  with nothing. With `noinit` instead, OpenOCD stays in the config stage, and many commands
  are absent.

To run the live tests against a variant on a workstation:

```sh
sh scripts/openocd-variant.sh esp32 /tmp/openocd-esp32   # or: master
/tmp/openocd-esp32/bin/openocd -c "adapter driver dummy" -c "tcl_port 6666" \
  -c "gdb_port disabled" -c "telnet_port disabled" &
PATH=/tmp/openocd-esp32/bin:$PATH task test:live
```

## Differences

Observed on 2026-11-30 with the three builds above. Each reply came through the `catch`
wrapper of `TclClient::execute` and is written as `<code> <text>` for a success and as
`<code> <errorCode> <text>` for a failure (see the wire format in the module docs of
`openocd::tcl`). Setup: `adapter driver
dummy`, and for the target rows also `jtag newtap t cpu -irlen 4 -expected-id 0` and
`target create t.cpu testee -chain-position t.cpu`. The replies of upstream master and the
Espressif fork are fixtures in `crates/openocd/src/client/fixtures/master/` and
`crates/openocd/src/client/fixtures/esp32/`.

| Command | 0.12.0 | Upstream master | Espressif fork | Client |
|---|---|---|---|---|
| `version` | `0 Open On-Chip Debugger 0.12.0` | `0 Open On-Chip Debugger 0.12.0+dev-02836-gdc0165277 (…)` | `0 Open On-Chip Debugger v0.12.0-esp32-20260831 (…)` | `process::Version::parse` reads each. Tests with the fixtures. |
| `adapter list` | headline, then `<n>: <name>` lines | no headline, `<name> { <transport> ... }` lines (commit `da50873d5`, 2025-05-01) | as master | **Fixed:** `adapter_drivers` reads both formats. |
| `transport list` | headline, then 7 tab-indented names | same format: `jtag`, `swd`, `swim` | as master | No change. |
| `adapter name`, `transport select`, `target names`, `target current`, `flash list` | same on all three | | | No change. |
| `ocd_find <file>` | path below the binary, `1 NONE ` (code 1, no text) for a miss | path, `1 {OpenOCD -603} ` for a miss | as master | `NoDetail` with the code `1` or `-603`. |
| `info commands {rtt server start}` | `0 {rtt server start}` | `0 ` (empty) | `0 {rtt server start}` | **Fixed:** the probe uses `exists -command`, see below. |
| `exists -command {<name>}` | `0 1` or `0 0` | same | same | The capability probe. |
| capability probe, `testee` target (the reply as `execute` returns it: return code `0`, then the 8 results) | `0 1 1 1 1 0 1 0 0` | `0 1 1 1 1 0 1 0 1` | `0 1 1 1 1 0 1 0 1` | `Capabilities::services` is true on master and the fork. The fixtures `*/probe.txt` hold the 8 results without the code. |
| `services` | `1 NONE invalid command name "services"` | list of dicts `{name tcl port 6666} ...` | same | **New:** `Client::services`, needs `Capabilities::services`. |
| `tcl_notifications on`, `tcl_trace on` | `0 ` | `0 ` (deprecated, the log says to use `tcl notifications`) | `0 ` | No change. The old names still work. |
| `tcl notifications on` | `1 NONE invalid command name "tcl"` | `0 ` | `0 ` | Not used: 0.12.0 does not have it. |
| `adapter speed` | `0 adapter speed: 100 kHz\n` | `0 adapter speed: 100 kHz` | as master | Text for persons. Not used. |
| `target types`, `jtag names` | words separated by spaces | one word on each line | as master | Both are Tcl lists. Not used. |
| `rtt channels` without `rtt setup` | `1 NONE ` | `1 NONE ` and the usage of `rtt` | as master | `NoDetail` or `Command`. |
| `read_memory 0 32 1`, `testee` | `1 NONE read_memory: failed to read memory` | `1 {OpenOCD -4} failed to read memory` | as master | `Error::Command` with the text, and the code `1` or `-4`. |
| `get_reg pc`, `testee` | `1 NONE unknown register 'pc'` | `1 {OpenOCD -304} Error: [t.cpu] not halted` | as master | **Fixed:** `Error::Command` on 0.12.0, `Error::TargetNotHalted` on master and the fork. |
| `mdw 0 2`, `wait_halt 10`, `testee` | `-4 NONE ` | `1 {OpenOCD -4} ` | as master | **Fixed:** `Error::NoDetail` with the code `-4` on all three. Upstream gives `1` for each failed command since `d2aeb5fcc` (2025-11-22) and puts the OpenOCD code into `$errorCode` as the list `OpenOCD <code>`. The client reads it, see below. |
| `reg pc`, `testee` | `0 register pc not found in current target\n` | `1 {OpenOCD -4} register pc not found in current target` | as master | Not used: `registers` sends `reg`. |
| `help services` | `0 ` | `services` and `ipdbg services` | `services` | Not used. |

### Why the probe changed

From jimtcl 0.84 (commit `08de803`, "info: procs, commands, don't returns commands with
spaces"), `info commands` leaves out each command whose name has a space. The OpenOCD
subcommands, for example `rtt server start` and `flash write_image`, are such commands.
The upstream master build uses the bundled jimtcl 0.84, so the old probe found no RTT
server there. The Ubuntu package links the system jimtcl 0.83, and the Espressif fork
bundles jimtcl 0.83. Thus this is a jimtcl difference, not an OpenOCD difference. An
OpenOCD 0.12.0 linked against jimtcl 0.84 probably behaves the same (not checked). The Jim Tcl command `exists
-command <name>` finds the subcommands with 0.83 and 0.84.

### Why the wrapper reads `errorCode`

OpenOCD 0.12.0 gives the OpenOCD error code (for example `-4` or `-304`) as the Tcl return
code of a failed command. Upstream master since commit `d2aeb5fcc` (2025-11-22) and the
Espressif fork give the return code `1` and set the global variable `errorCode` to the
list `OpenOCD <code>` (`src/helper/command.c`). Thus the wrapper of `TclClient::execute`
adds `errorCode` to each failure reply, and `client::Error` uses the code from it when it
has this form, else the return code. On 0.12.0 `errorCode` stays `NONE`. The wrapper sets
`errorCode` to `NONE` before the command: the Espressif fork does not have the variable
before its first failure.

A script that catches a failure and then fails differently keeps the old code in
`errorCode`. Observed on master: `catch {get_reg {pc}}; nosuch` gives `1 {OpenOCD -304}
invalid command name "nosuch"`. Thus the text of an unknown command decides before the
code. No observed reply has the text `not halted` without the code `-304`; the client
reads such a text as `TargetNotHalted` only when `errorCode` has no code.

### Not compared

- Replies that need a halted target with memory, registers or flash: the dummy adapter has
  no target. See the hardware tests.
- Run control (`halt`, `resume`, `reset`, `step`): `resume` on a `testee` target ends
  OpenOCD 0.12.0.
- With the wrapper, the Espressif fork does not scan the JTAG chain. Thus `jtag names`
  gives only the configured TAPs there. That is an effect of the wrapper, not of the fork.
