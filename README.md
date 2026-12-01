# openocd-rs

[![CI](https://github.com/sunsided/openocd-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/sunsided/openocd-rs/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/sunsided/openocd-rs/graph/badge.svg)](https://codecov.io/gh/sunsided/openocd-rs)
[![License](https://img.shields.io/badge/license-EUPL--1.2%20OR%20MIT%20OR%20Apache--2.0-blue)](https://github.com/sunsided/openocd-rs#licence)
[![unsafe forbidden](https://img.shields.io/badge/unsafe-forbidden-success.svg)](https://github.com/rust-secure-code/safety-dance/)

A Rust control plane for [OpenOCD](https://openocd.org/). The crates talk to a separate
OpenOCD process. They contain no SWD, JTAG or flash algorithm code.

| Crate | Purpose | State |
|---|---|---|
| [`openocd`](https://github.com/sunsided/openocd-rs/tree/main/crates/openocd) | Library: Tcl-RPC client, typed commands, process lifecycle | Usable; released on crates.io |
| [`openocd-cli`](https://github.com/sunsided/openocd-rs/tree/main/crates/openocd-cli) | Command line tool `ocdctl`, an MCP server for AI agents with the feature `mcp`, and a debug adapter for editors with the feature `dap` | Usable; released on crates.io |

The terms that this project uses are defined in the [glossary](https://github.com/sunsided/openocd-rs/blob/main/GLOSSARY.md).

## Command line tool

`ocdctl` attaches to a running OpenOCD, or starts its own OpenOCD with `-f` and `-c` and
stops it at the end. `--json` gives output for scripts.

```sh
cargo install --path crates/openocd-cli

ocdctl status
ocdctl -f interface/stlink.cfg -f target/stm32f3x.cfg flash firmware.elf --verify --reset
ocdctl --json targets
ocdctl configs board stm32
```

The [README of the tool](https://github.com/sunsided/openocd-rs/tree/main/crates/openocd-cli)
has the commands, the JSON output and the exit codes.

## Getting started

Add the crate with the features that you need:

```toml
[dependencies]
openocd = { version = "0.2", features = ["process"] }
```

The Git repository has the changes since the last release.

Attach to an OpenOCD instance that runs already, with the feature `async-net`. The code runs
in an async function on any executor; the error type is `openocd::tcl::Error`:

```rust
use openocd::tcl::async_net::connect;

let mut client = connect("127.0.0.1:6666").await?;
let version = client.execute("version").await?;
```

Without features, `openocd::tcl::TclClient::new` takes each `futures-io` stream that is
connected to the Tcl port. The feature `tokio` gives the same functions as `async-net` in
`openocd::tcl::tokio`.

With the feature `process`, the crate starts OpenOCD, waits until it is ready and stops it.
`openocd::client::Client` adds typed commands to the connection:

```rust
use openocd::client::Client;
use openocd::process::OpenOcd;

let session = OpenOcd::builder()
    .config("interface/stlink.cfg")
    .config("target/stm32f3x.cfg")
    .spawn()
    .await?;

let mut client = Client::new(session.tcl().await?);
for name in client.target_names().await? {
    println!("{name}: {:?}", client.target_state(&name).await?);
}

let status = session.shutdown().await?;
```

A session that is dropped kills its OpenOCD process.

For hardware tests, `openocd::control` has the trait `TargetControl` (reset, halt, resume,
memory as bytes) with an OpenOCD backend, a probe-rs backend (feature `probe-rs`) and a mock
target in memory:

```rust
use std::time::Duration;

use openocd::control::harness::{wait_for_log_marker, with_target};
use openocd::process::OpenOcd;

let builder = OpenOcd::builder().config("board/stm32f3discovery.cfg");

let passed = with_target(&builder, async |target, session| {
    target.flash_and_run("firmware.elf").await?;

    wait_for_log_marker(session, "TEST OK", Duration::from_secs(10)).await?;
    Ok::<(), Box<dyn std::error::Error>>(())
})
.await?;
```

The example
[`hil_stm32f3discovery`](https://github.com/sunsided/openocd-rs/blob/main/crates/openocd/examples/hil_stm32f3discovery.rs)
shows a complete test run on a board.

The docs of the module `openocd::tcl` explain the two connections, dropped requests,
poisoning, timeouts and the limits. Run `cargo doc --open -p openocd --all-features` to read
them.

## Cargo features

| Crate | Feature | Effect |
|---|---|---|
| `openocd` | `async-net` | `tcl::async_net`: TCP connections and timeouts for each executor |
| `openocd` | `tokio` | `tcl::tokio`: TCP connections and timeouts for the tokio runtime |
| `openocd` | `process` | `process`: starts, supervises and stops OpenOCD; enables `async-net` |
| `openocd` | `svd` | `svd`: reads SVD files, decodes peripheral registers and reads them through OpenOCD |
| `openocd` | `probe-rs` | `control::ProbeRsTarget`: target control through probe-rs, without OpenOCD |
| `openocd` | `probe-rs-cmsisdap-v1` | `control::ProbeRsTarget` also finds CMSIS-DAP v1 (USB HID) adapters; enables `probe-rs` |
| `openocd-cli` | `mcp` | `ocdctl mcp`: an MCP server for AI agents |
| `openocd-cli` | `dap` | `ocdctl dap`: a debug adapter for editors, with a [VS Code extension](https://github.com/sunsided/openocd-rs/tree/main/editors/vscode) |
| `openocd-cli` | `svd` | `ocdctl peripheral`: reads registers by their names in an SVD file |

No feature is on by default.

The feature `probe-rs` uses probe-rs 0.32 without its default features. probe-rs then knows
only generic cores such as `Cortex-M4`. For the chip list (`STM32F303VCTx` and others), add
your own dependency `probe-rs = { version = "0.32", features = ["builtin-targets"] }`. Cargo
enables the feature for this crate too.

Without `probe-rs-cmsisdap-v1`, probe-rs does not find CMSIS-DAP v1 adapters, for example
many DAPLink clones. The feature enables the probe-rs feature `cmsisdap_v1` and with it
`hidapi`. On Linux, `hidapi` is pure Rust and needs no system library. On macOS and
Windows, it compiles C code, thus the build needs a C compiler (Xcode command line tools,
MSVC). A cross build from Linux to these targets needs a C cross compiler.

## Supported OpenOCD versions

CI runs the live tests, with the dummy adapter, against three OpenOCD builds: 0.12.0 from
the Ubuntu package, a pinned commit of upstream master and a pinned release of the Espressif
fork `openocd-esp32`. The
[compatibility matrix](https://github.com/sunsided/openocd-rs/blob/main/docs/compatibility.md)
lists the builds and the replies that differ. OpenOCD 0.12.0 was also used by hand with two
real targets: an Arduino MKR WiFi 1010 (SAMD21) through a CMSIS-DAP adapter, and an
STM32F3Discovery through its ST-LINK/V2. The Espressif fork was used by hand with an Arduino
Nano ESP32 (ESP32-S3) through its built-in USB-JTAG. The typed client asks the OpenOCD
instance which commands it has, and does not compare version numbers.

## Tested hardware

These setups were used by hand with `ocdctl` and the library. The board tests and the
hardware workflow use the STM32F3Discovery setups; see the
[hardware runner guide](https://github.com/sunsided/openocd-rs/blob/main/docs/hardware-runner.md).

| Target | Adapter | OpenOCD | Configuration |
|---|---|---|---|
| Arduino MKR WiFi 1010 (SAMD21G18A, Cortex-M0+) | DAPLink clone, CMSIS-DAP v1 (USB `c251:f001`) | 0.12.0 | `-f interface/cmsis-dap.cfg -c "transport select swd" -f target/at91samdXX.cfg` |
| STM32F3Discovery (STM32F303VC, Cortex-M4) | onboard ST-LINK/V2 (`0483:3748`) | 0.12.0 | `-f board/stm32f3discovery.cfg` |
| STM32F3Discovery | external STLINK-V3SET (`0483:374f`) | 0.12.0 | `-f interface/stlink.cfg -f target/stm32f3x.cfg` |
| NXP FRDM-KL26Z (Kinetis KL26, Cortex-M0+) | OpenSDA with SEGGER J-Link firmware (`1366:0101`) | 0.12.0 | `-f interface/jlink.cfg -c "transport select swd" -f target/klx.cfg` |
| NXP FRDM-KL25Z (Kinetis KL25, Cortex-M0+) | OpenSDA with SEGGER J-Link firmware (`1366:1015`) | 0.12.0 | `-f interface/jlink.cfg -c "transport select swd" -f target/kl25.cfg` |
| Arduino Nano ESP32 (ESP32-S3, Xtensa) | built-in USB-JTAG (`303a:1001`) | Espressif fork `v0.12.0-esp32-20260831` | `-f board/esp32s3-builtin.cfg` |

What worked on real targets: status, target state, halt and resume, registers, memory,
flash banks, `program` with verify, notifications, RTT, SWO (STLINK-V3SET only), and
`ocdctl dap` with source breakpoints, variables and RTT output.

An old FRDM board with PEmicro firmware on its OpenSDA interface can get J-Link firmware; the
[OpenSDA firmware guide](https://github.com/sunsided/openocd-rs/blob/main/docs/opensda-firmware-update.md)
describes the update on Linux.

Notes from these tests:

- **CMSIS-DAP v1 and `adapter serial`:** OpenOCD 0.12.0 stops with
  `*** buffer overflow detected ***` when it gets `adapter serial` for the DAPLink clone
  above. Without the command it works. `ocdctl tui` passes the serial number only when two
  equal adapters are connected.
- **SWO on the STM32F3Discovery:**
  - The SWO pin is PB3 (`JTDO-TRACESWO`, alternate function 0).
  - The firmware must turn on the clock of GPIO port B (`RCC_AHBENR` bit 18, `IOPBEN`).
    Without it, PB3 sends nothing, and the registers of port B do not read back.
  - The onboard ST-LINK/V2 gets no SWO: solder bridge SB10, which connects PB3 to it, is
    open on the board.
  - An external STLINK-V3SET works through its CN6 header: SWO to PB3, SWDIO to PA13,
    SWCLK to PA14, NRST, GND and T_VCC to 3V. Keep the CN4 jumpers of the Discovery
    closed, and do not run a second OpenOCD on the onboard ST-LINK at the same time,
    because both adapters share the SWD lines.
  - OpenOCD 0.12.0 sets it up with these commands:

    ```tcl
    stm32f3x.tpiu configure -protocol uart -output - -traceclk 8000000 -pin-freq 2000000
    stm32f3x.tpiu enable
    itm port 0 on
    ```

  - When no SWO byte arrives although the registers are right, check the cable: a broken
    SWO wire gave the same symptom.
- **Nano ESP32:** the Arduino firmware uses the USB port for its own serial device
  (`2341:056b`), so the USB-JTAG is not available while it runs. In ROM boot mode (connect
  GND and B1, press reset once, then remove the connection) the chip shows up as
  `303a:1001`, and OpenOCD can attach without a write to flash. The second core then fails
  its examination, because the ROM holds it in reset.
- **Notifications through `hla`:** a reset gives `target_reset` followed by the resume
  events; there are no `reset-start` and `reset-end` events.
- **Newer OpenOCD:** master and the Espressif fork return Tcl code 1 for failed commands
  and keep OpenOCD's own code in `errorCode`; the client reads both. See the
  [compatibility matrix](https://github.com/sunsided/openocd-rs/blob/main/docs/compatibility.md).

## Security

The Tcl-RPC port of OpenOCD has no authentication and no encryption. Each program that can
connect to the Tcl port controls the OpenOCD instance and, through it, the target: it can
halt the target, write memory and erase the flash. OpenOCD 0.12.0 listens on `127.0.0.1` only, unless a config script or the
command `bindto` changes the address. Do not make the Tcl port reachable from other
computers. This project does not change the address.

Report a vulnerability privately, as [SECURITY.md](https://github.com/sunsided/openocd-rs/blob/main/SECURITY.md) describes.

## Tests

```sh
cargo test --workspace --all-features
```

These tests need no OpenOCD: a stand-in program in the workspace takes its place.

The live tests need a real OpenOCD. The dummy adapter is sufficient:

```sh
openocd -c "adapter driver dummy" -c "tcl_port 6666" -c "gdb_port disabled" -c "telnet_port disabled"
cargo test --workspace --all-features -- --ignored
```

Set `OPENOCD_TCL_ADDR` to use an address other than `127.0.0.1:6666`. The live tests of
the process lifecycle start their own OpenOCD from `PATH`, or from the path in `OPENOCD`.

## Licence

Licensed under one of these licences, at your option:

- European Union Public Licence 1.2 ([LICENSE-EUPL-1.2](https://github.com/sunsided/openocd-rs/blob/main/LICENSE-EUPL-1.2))
- MIT licence ([LICENSE-MIT](https://github.com/sunsided/openocd-rs/blob/main/LICENSE-MIT))
- Apache License 2.0 ([LICENSE-Apache-2.0](https://github.com/sunsided/openocd-rs/blob/main/LICENSE-Apache-2.0))

The SPDX expression is `EUPL-1.2 OR MIT OR Apache-2.0`. The repository follows the
[REUSE](https://reuse.software) specification. `REUSE.toml` gives the copyright and the
licence of each file.

## Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in this work by you shall be licensed as above, without any additional terms or conditions.
