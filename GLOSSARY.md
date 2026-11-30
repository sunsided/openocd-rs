# OpenOCD control plane

The vocabulary of a host-side toolkit that controls OpenOCD from Rust. OpenOCD does the
debug work; this project starts it, talks to it and reports what it says.

## Language

### OpenOCD and its surroundings

**OpenOCD instance**:
One OpenOCD process that is in operation.
_Avoid_: server, daemon, backend

**Variant**:
One line of OpenOCD builds with its own command set: an upstream release, upstream master, or a vendor fork.
_Avoid_: flavour, distribution, version (a version is one release inside a variant)

**Capability**:
A feature that one OpenOCD instance has, found by a question to that instance and not derived from its version.
_Avoid_: feature flag, version check

**Target**:
One debuggable CPU core, known by the name that OpenOCD gives it.
_Avoid_: device, chip, MCU, board

**Adapter**:
The hardware between the host and the target, together with the OpenOCD driver for it.
_Avoid_: probe, dongle, interface, debugger

**Dummy adapter**:
The adapter of OpenOCD that has no hardware and no target.
_Avoid_: mock, simulator, fake adapter

**Transport**:
The wire protocol between the adapter and the target, for example JTAG or SWD.
_Avoid_: protocol, link

**Config script**:
A Tcl file that OpenOCD reads at start. An interface script describes an adapter, a target script a target, and a board script a complete board.
_Avoid_: config file, cfg, configuration

### Lifecycle

**Session**:
An OpenOCD instance that this project started and must stop.
_Avoid_: child, process handle, managed instance

**Attach**:
The use of an OpenOCD instance that something else started. An attached instance is not a session.
_Avoid_: connect (a connection is a single TCP stream)

**Ready**:
The condition of a session from the moment it accepts commands.
_Avoid_: up, started, alive

### Tcl-RPC

**Tcl-RPC**:
The interface of OpenOCD for programs, as opposed to the Telnet interface for persons and the GDB interface for debuggers.
_Avoid_: Tcl API, Tcl server, RPC

**Tcl port**:
The TCP port on which an OpenOCD instance offers Tcl-RPC.
_Avoid_: RPC port, command port

**Frame**:
A sequence of bytes that ends with the terminator. All Tcl-RPC traffic is frames.
_Avoid_: packet, message, line

**Terminator**:
The byte `0x1a` at the end of each frame.
_Avoid_: delimiter, separator, EOF, Ctrl-Z

**Command**:
Tcl text that OpenOCD runs.
_Avoid_: query, call, instruction

**Request**:
A frame that carries one command to OpenOCD.
_Avoid_: message, call

**Reply**:
The frame that OpenOCD sends for one request. It holds the result text of the command.
_Avoid_: response, answer, result (the result is the text inside the reply)

**Return code**:
The number with which Tcl reports the outcome of a command. Zero is success.
_Avoid_: status, exit code, error code

**Command error**:
A command that OpenOCD ran and that ended with a failure return code.
_Avoid_: failure, exception, Tcl error

**Raw command**:
A command that is sent without changes. Its reply does not show the return code.
_Avoid_: unchecked command, plain command

**Notification**:
A frame that OpenOCD sends without a request.
_Avoid_: event (a target event is one kind of notification), message, push

**Target event**:
A notification that a named event occurred on a target.
_Avoid_: event (without "target")

**Target state**:
The condition of a target as OpenOCD reports it, for example halted or running.
_Avoid_: status, mode

**Reset mode**:
What a target does after a reset: run, halt, or halt after initialisation.
_Avoid_: reset type, reset kind

**Trace data**:
Bytes that a target emits for trace and that OpenOCD forwards as notifications.
_Avoid_: trace output, SWO data (SWO is one source)

**Command connection**:
A connection to the Tcl port that carries requests and replies only.
_Avoid_: client connection, main connection, channel

**Notification connection**:
A connection to the Tcl port on which notifications are enabled and no commands are sent after that.
_Avoid_: event connection, subscription, channel

**Poisoned**:
The condition of a command connection whose next frame cannot be matched to a request. A poisoned connection is not used again.
_Avoid_: broken, desynchronised, dead, closed

**Orphan reply**:
A reply whose request was given up before the reply arrived.
_Avoid_: stale reply, late reply

### Control and safety

**Destructive operation**:
An operation that changes what the target holds: flash contents, option bytes or memory.
_Avoid_: write operation, dangerous operation

**Scope**:
A named set of operations that an agent may use. Scopes that contain destructive operations are off unless a person turns them on.
_Avoid_: permission, role, capability (a capability belongs to an OpenOCD instance)

**Backend**:
One implementation of target control, for example OpenOCD or probe-rs.
_Avoid_: driver, provider, adapter

**RTT channel**:
One numbered data stream of SEGGER RTT between a target and the host.
_Avoid_: channel (without "RTT"), stream

### Chip description

**SVD file**:
The description of the peripherals of a chip in the CMSIS-SVD format, from the chip vendor.
_Avoid_: register map, device file, header

**Peripheral**:
One hardware block of a chip outside the CPU core, for example a UART or a port, with its registers at one base address.
_Avoid_: module, device, block

**Register**:
One memory-mapped word of a peripheral, known by a path such as `SERCOM0.USART.BAUD`.
_Avoid_: CPU register (a core register of the target is a different thing), address

**Field**:
A group of adjacent bits in a register that has one meaning.
_Avoid_: bit field, flag (a flag is a field of one bit)

**Read side effect**:
A change in the target that a read of a register causes, for example a flag that the read clears.
_Avoid_: destructive read

### Editors and debuggers

**GDB port**:
The TCP port on which an OpenOCD instance offers the GDB remote protocol for one target.
_Avoid_: gdbserver, debug port

**DAP client**:
An editor or an IDE that controls a debug run through the Debug Adapter Protocol.
_Avoid_: host, development tool, front end, IDE (an IDE is one kind)

**Debug adapter**:
A program that translates between a DAP client and a debugger, for example GDB.
_Avoid_: adapter (an adapter is hardware), DAP server, debug server
