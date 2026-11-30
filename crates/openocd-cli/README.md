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
ocdctl rpc version
ocdctl --attach 192.0.2.7:6666 rpc "adapter name"
ocdctl -f interface/stlink.cfg -f target/stm32f3x.cfg rpc "target names"
```

A session is stopped in a clean way after the command, after an error, after a timeout and
after Ctrl-C. If the first attempt to stop OpenOCD is still in progress, a second Ctrl-C
kills OpenOCD. `-v` shows the log of the session on the standard error. If OpenOCD does not
start, its last log lines are always shown.

## Security

The Tcl-RPC port of OpenOCD has no authentication and no encryption. A client that can
connect can erase flash memory and write target memory. Keep the port on localhost.

## Licence

Licensed under one of these licences, at your option:

- European Union Public Licence 1.2 ([LICENSE-EUPL-1.2](https://github.com/sunsided/openocd-rs/blob/main/LICENSE-EUPL-1.2))
- MIT licence ([LICENSE-MIT](https://github.com/sunsided/openocd-rs/blob/main/LICENSE-MIT))
- Apache License 2.0 ([LICENSE-Apache-2.0](https://github.com/sunsided/openocd-rs/blob/main/LICENSE-Apache-2.0))
