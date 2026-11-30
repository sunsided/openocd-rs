# Security policy

## Supported versions

Only the newest release of each crate and the `main` branch get security fixes.

## Report a vulnerability

Do not open a public issue for a vulnerability. Use the private report form of GitHub:
<https://github.com/sunsided/openocd-rs/security/advisories/new>

Give the affected crate and version, the steps that show the problem, and its effect.
You get a first answer within 14 days.

## What is in scope

- Text from a caller that runs as a different Tcl command than the documented one, for
  example through the quoting of target names, register names or file paths in
  `openocd::client`.
- A tool of the MCP server of `ocdctl` that is available although its scope is not
  enabled.
- An OpenOCD process that `openocd::process` starts and that stays alive after the
  session is dropped or shut down.
- A crash or an unbounded allocation in a parser that reads data from OpenOCD.

## What is not in scope

The Tcl-RPC protocol of OpenOCD has no authentication and no encryption. Each program
that can connect to the Tcl port controls OpenOCD and the target, flash erase included.
This is a property of OpenOCD, not of this project. OpenOCD binds 127.0.0.1 by default,
and this project does not change that address. Do not make the port available to other
computers.
