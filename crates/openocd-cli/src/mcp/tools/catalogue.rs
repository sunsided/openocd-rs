//! The definitions of all tools, in the sequence of `tools/list`.
//!
//! The descriptions are for a language model. Each one states what the tool changes.

use super::{Action, Tool};
use crate::mcp::params::{Param, Shape};
use crate::mcp::scope::Scope;

/// The largest number of elements that `read_memory` reads and `write_memory` writes in
/// one call.
///
/// It is below [`MAX_MEMORY_ELEMENTS`](openocd::client::MAX_MEMORY_ELEMENTS) of the library, so that one reply stays small
/// for the context of a language model: 1024 elements of 64 bits are about 21 KiB of
/// JSON.
pub const MAX_ELEMENTS: usize = 1024;

/// [`MAX_ELEMENTS`] as the bound of an integer parameter.
const MAX_COUNT: u64 = 1024;

/// The largest number of registers that `read_registers` reads in one call.
pub const MAX_REGISTERS: usize = 64;

/// The largest number of characters of a target name.
const MAX_TARGET_CHARS: usize = 128;

/// The largest number of characters of an image path.
const MAX_PATH_CHARS: usize = 4096;

/// The largest number of characters of a Tcl command for `rpc`.
const MAX_TCL_CHARS: usize = 8192;

/// The largest number of characters of the name part for `configs`.
const MAX_QUERY_CHARS: usize = 128;

/// The longest time in seconds that `halt` waits for the halted state.
pub const MAX_WAIT_SECONDS: u64 = 60;

/// The wait of `halt` in seconds when the call does not give one.
pub const DEFAULT_WAIT_SECONDS: u64 = 5;

/// The optional target of a tool that acts on one target.
const TARGET: Param = Param {
    name: "target",
    shape: Shape::Text {
        max: MAX_TARGET_CHARS,
    },
    required: false,
    description: "The name of the target, as the tool `targets` lists it. \
                  The default is the current target of OpenOCD.",
};

/// The address of the first element of a memory range.
const ADDRESS: Param = Param {
    name: "address",
    shape: Shape::Number,
    required: true,
    description: "The address of the first element: an integer, or text with 0x and \
                  hexadecimal digits, for example \"0x20000000\".",
};

/// The width of one memory element.
const WIDTH: Param = Param {
    name: "width",
    shape: Shape::Width,
    required: false,
    description: "The size of one element in bits: 8, 16, 32 or 64. The default is 32.",
};

/// The parameters of `target_state`.
const TARGET_STATE_PARAMS: &[Param] = &[Param {
    required: true,
    ..TARGET
}];

/// The parameters of `read_memory`.
const READ_MEMORY_PARAMS: &[Param] = &[
    ADDRESS,
    Param {
        name: "count",
        shape: Shape::Integer {
            min: 1,
            max: MAX_COUNT,
        },
        required: true,
        description: "The number of elements to read, from 1 to 1024. \
                      Read a larger range in more than one call.",
    },
    WIDTH,
    TARGET,
];

/// The parameters of `read_registers`.
const READ_REGISTERS_PARAMS: &[Param] = &[
    Param {
        name: "names",
        shape: Shape::Names { max: MAX_REGISTERS },
        required: true,
        description: "The register names, for example [\"pc\", \"sp\", \"r0\"]. \
                      At most 64 names.",
    },
    TARGET,
];

/// The parameters of `configs`.
const CONFIGS_PARAMS: &[Param] = &[
    Param {
        name: "kind",
        shape: Shape::Choice(&["all", "interface", "board", "target", "other"]),
        required: false,
        description: "The kind of config script: interface (an adapter), board, \
                      target, other or all. The default is all.",
    },
    Param {
        name: "query",
        shape: Shape::Text {
            max: MAX_QUERY_CHARS,
        },
        required: false,
        description: "List only scripts whose name contains this text. The case is \
                      ignored, for example \"stm32f4\".",
    },
];

/// The parameters of `halt`. Public for the tests of the time limit.
pub const HALT_PARAMS: &[Param] = &[
    TARGET,
    Param {
        name: "wait_seconds",
        shape: Shape::Integer {
            min: 1,
            max: MAX_WAIT_SECONDS,
        },
        required: false,
        description: "The time in seconds that OpenOCD waits for the halted state, \
                      from 1 to 60. The default is 5.",
    },
];

/// The parameters of `resume` and `step`.
const TARGET_PARAMS: &[Param] = &[TARGET];

/// The parameters of `reset`.
const RESET_PARAMS: &[Param] = &[Param {
    name: "mode",
    shape: Shape::Choice(&["run", "halt", "init"]),
    required: false,
    description: "What the targets do after the reset: run (the default), halt \
                  directly after the reset, or init (halt, then run the reset-init \
                  scripts of the config).",
}];

/// The parameters of `write_memory`.
const WRITE_MEMORY_PARAMS: &[Param] = &[
    ADDRESS,
    Param {
        name: "values",
        shape: Shape::Numbers { max: MAX_ELEMENTS },
        required: true,
        description: "The values to write, 1 to 1024 elements. Each one is an integer \
                      or text with 0x, and it must fit in the width.",
    },
    WIDTH,
    TARGET,
];

/// The parameters of `write_register`.
const WRITE_REGISTER_PARAMS: &[Param] = &[
    Param {
        name: "name",
        shape: Shape::Text {
            max: crate::mcp::params::MAX_NAME_CHARS,
        },
        required: true,
        description: "The register name, for example \"pc\" or \"r0\".",
    },
    Param {
        name: "value",
        shape: Shape::Number,
        required: true,
        description: "The new value: an integer, or text with 0x. At most 64 bits.",
    },
    TARGET,
];

/// The parameters of `program`.
const PROGRAM_PARAMS: &[Param] = &[
    Param {
        name: "image",
        shape: Shape::Text {
            max: MAX_PATH_CHARS,
        },
        required: true,
        description: "The path of the image file: ELF, Intel HEX, S-record or raw \
                      binary. OpenOCD reads the file: the path is on the computer of \
                      OpenOCD. It must not contain braces or backslashes.",
    },
    Param {
        name: "address",
        shape: Shape::Number,
        required: false,
        description: "The start address. A raw binary image needs it. For the other \
                      image types it is an offset to the addresses in the file.",
    },
    Param {
        name: "verify",
        shape: Shape::Flag,
        required: false,
        description: "Compare the flash contents with the image after the write. \
                      The default is true.",
    },
    Param {
        name: "reset",
        shape: Shape::Flag,
        required: false,
        description: "Reset the targets after the write and let them run. \
                      The default is false.",
    },
];

/// The parameters of `rpc`.
const RPC_PARAMS: &[Param] = &[Param {
    name: "tcl",
    shape: Shape::Text { max: MAX_TCL_CHARS },
    required: true,
    description: "One Tcl command for OpenOCD, for example \"flash info 0\".",
}];

/// All tools, in the sequence of `tools/list`.
pub const TOOLS: &[Tool] = &[
    Tool {
        name: "version",
        scope: Scope::Inspect,
        description: "Return the version line of OpenOCD. Changes nothing.",
        params: &[],
        action: Action::Version,
    },
    Tool {
        name: "status",
        scope: Scope::Inspect,
        description: "Return the OpenOCD version, the adapter driver, the transport and \
                      each target with its state, type and byte order. Changes nothing.",
        params: &[],
        action: Action::Status,
    },
    Tool {
        name: "targets",
        scope: Scope::Inspect,
        description: "List the targets with their state (running, halted, reset, \
                      unknown), type, byte order and which one is current. \
                      Changes nothing.",
        params: &[],
        action: Action::Targets,
    },
    Tool {
        name: "target_state",
        scope: Scope::Inspect,
        description: "Return the state of one target: running, halted, reset, \
                      debug-running or unknown. Changes nothing.",
        params: TARGET_STATE_PARAMS,
        action: Action::TargetState,
    },
    Tool {
        name: "read_memory",
        scope: Scope::Inspect,
        description: "Read 1 to 1024 elements of target memory. The values come back \
                      as hexadecimal text. Some targets must be halted for a read. \
                      Changes nothing, but a read of a peripheral register can have \
                      side effects in the hardware.",
        params: READ_MEMORY_PARAMS,
        action: Action::ReadMemory,
    },
    Tool {
        name: "read_registers",
        scope: Scope::Inspect,
        description: "Read registers of a target by name. The values come back as \
                      hexadecimal text. The target must be halted. Changes nothing.",
        params: READ_REGISTERS_PARAMS,
        action: Action::ReadRegisters,
    },
    Tool {
        name: "flash_banks",
        scope: Scope::Inspect,
        description: "List the flash banks with their driver, base address, size and \
                      target. The size is 0 until OpenOCD probes the bank. Changes \
                      nothing.",
        params: &[],
        action: Action::FlashBanks,
    },
    Tool {
        name: "adapters",
        scope: Scope::Inspect,
        description: "List the adapter drivers that this build of OpenOCD has. \
                      Changes nothing.",
        params: &[],
        action: Action::Adapters,
    },
    Tool {
        name: "transports",
        scope: Scope::Inspect,
        description: "List the transports that this build of OpenOCD has, for example \
                      swd and jtag. Changes nothing.",
        params: &[],
        action: Action::Transports,
    },
    Tool {
        name: "configs",
        scope: Scope::Inspect,
        description: "Search the config scripts that OpenOCD can load with -f, on the \
                      computer of this server. Needs no OpenOCD and changes nothing. \
                      Returns at most 200 scripts.",
        params: CONFIGS_PARAMS,
        action: Action::Configs,
    },
    Tool {
        name: "capabilities",
        scope: Scope::Inspect,
        description: "Report which optional commands this OpenOCD has, for example \
                      read_memory, get_reg and flash write_image. Changes nothing.",
        params: &[],
        action: Action::Capabilities,
    },
    Tool {
        name: "halt",
        scope: Scope::Control,
        description: "Halt a target and wait until it is halted. The program on the \
                      target stops. Use resume to continue it.",
        params: HALT_PARAMS,
        action: Action::Halt,
    },
    Tool {
        name: "resume",
        scope: Scope::Control,
        description: "Resume a halted target at its current program counter. The \
                      program on the target runs again.",
        params: TARGET_PARAMS,
        action: Action::Resume,
    },
    Tool {
        name: "step",
        scope: Scope::Control,
        description: "Run one instruction on a halted target. The target stays halted \
                      after it.",
        params: TARGET_PARAMS,
        action: Action::Step,
    },
    Tool {
        name: "reset",
        scope: Scope::Control,
        description: "Reset all targets. The program on each target starts again, and \
                      the contents of RAM and the state of peripherals can be lost.",
        params: RESET_PARAMS,
        action: Action::Reset,
    },
    Tool {
        name: "write_memory",
        scope: Scope::MemoryWrite,
        description: "Write 1 to 1024 elements to target memory. Destructive: the old \
                      contents are lost, and a write to a peripheral register changes \
                      the hardware. Does not write flash.",
        params: WRITE_MEMORY_PARAMS,
        action: Action::WriteMemory,
    },
    Tool {
        name: "write_register",
        scope: Scope::MemoryWrite,
        description: "Write a value to a register of a halted target. Destructive: the \
                      old value is lost, and the program continues with the new one.",
        params: WRITE_REGISTER_PARAMS,
        action: Action::WriteRegister,
    },
    Tool {
        name: "program",
        scope: Scope::Flash,
        description: "Write an image file to flash. Destructive: OpenOCD resets and \
                      halts all targets, erases each flash sector that the image \
                      touches and writes the image. All other data in these sectors \
                      is lost. The write can take minutes.",
        params: PROGRAM_PARAMS,
        action: Action::Program,
    },
    Tool {
        name: "rpc",
        scope: Scope::RawCommand,
        description: "Run one Tcl command in OpenOCD and return its result text. The \
                      command can do everything that OpenOCD can do, which includes \
                      erasing flash, changing option bytes and stopping OpenOCD. Use a \
                      specific tool when one exists.",
        params: RPC_PARAMS,
        action: Action::Rpc,
    },
];

#[cfg(test)]
mod tests {
    use openocd::client::MAX_MEMORY_ELEMENTS;

    use super::*;

    /// The two forms of the element limit agree and are in the limit of the library.
    #[test]
    fn element_limit_is_consistent() {
        assert_eq!(usize::try_from(MAX_COUNT), Ok(MAX_ELEMENTS));
        const {
            assert!(
                MAX_ELEMENTS <= MAX_MEMORY_ELEMENTS,
                "the limit is too large"
            );
            assert!(
                DEFAULT_WAIT_SECONDS <= MAX_WAIT_SECONDS,
                "the default is too large"
            );
        }
    }
}
