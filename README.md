# openocd-rs

A Rust control plane for [OpenOCD](https://openocd.org/). The crates talk to a separate
OpenOCD process. They contain no SWD, JTAG or flash algorithm code.

| Crate | Purpose | State |
|---|---|---|
| [`openocd`](https://github.com/sunsided/openocd-rs/tree/main/crates/openocd) | Library: Tcl-RPC client, typed commands, process lifecycle | Tcl-RPC client in progress |
| `openocd-cli` | Command line tool | Planned |

The terms that this project uses are defined in the [glossary](https://github.com/sunsided/openocd-rs/blob/main/GLOSSARY.md).

## Example

```rust
use openocd::tcl::TclClient;

// `stream` is any `futures-io` stream that is connected to the Tcl port (default 6666).
let mut client = TclClient::new(stream);
let version = client.execute("version").await?;
```

Tokio users can adapt a `tokio::net::TcpStream` with `tokio_util::compat`.

## Security

The Tcl-RPC port of OpenOCD has no authentication and no encryption. A client that can
connect can erase flash memory and write target memory. Keep the port on localhost.

## Tests

```sh
cargo test --workspace
```

The live tests need a real OpenOCD. The dummy adapter is sufficient:

```sh
openocd -c "adapter driver dummy" -c "tcl_port 6666" -c "gdb_port disabled" -c "telnet_port disabled"
cargo test --workspace -- --ignored
```

Set `OPENOCD_TCL_ADDR` to use an address other than `127.0.0.1:6666`.

## Licence

`EUPL-1.2 OR MIT OR Apache-2.0`
