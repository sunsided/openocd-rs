//! The memory of the fake target: memory reads and writes and the disassembly.
//!
//! The target has two regions: flash at [`FLASH`] and RAM at [`RAM`], each
//! [`REGION_SIZE`] bytes. Each other address cannot be read. The flash holds zeros, which
//! GDB disassembles as `movs r0, r0`. The function `main` has the addresses from
//! [`MAIN_START`] to [`MAIN_END`], on line 10 of `/src/main.c`.

use std::fmt::Write;

/// The start of the flash region.
pub const FLASH: u64 = 0x0800_0000;

/// The start of the RAM region.
pub const RAM: u64 = 0x2000_0000;

/// The size of each region in bytes.
pub const REGION_SIZE: u64 = 0x1000;

/// The first address of `main`.
const MAIN_START: u64 = 0x0800_0100;

/// The address after `main`.
const MAIN_END: u64 = 0x0800_0110;

/// The size of each instruction of the fake target in bytes.
const INSTRUCTION_SIZE: u64 = 2;

/// The contents of the fake target.
pub struct Memory {
    /// The bytes of the RAM region.
    ram: Vec<u8>,
}

impl Default for Memory {
    /// Fills the RAM with the low byte of each offset.
    fn default() -> Self {
        Self {
            ram: (0..REGION_SIZE)
                .map(|offset| u8::try_from(offset & 0xff).unwrap_or(0))
                .collect(),
        }
    }
}

impl Memory {
    /// Returns the result of `-data-read-memory-bytes` for `count` bytes at `address`.
    ///
    /// Each region in the range gives one block, as GDB 17.1 gives them (observed). The
    /// error text for no readable byte is not checked: neither observed nor read in the GDB source.
    pub fn read(&self, token: &str, address: u64, count: u64) -> String {
        let end = address.saturating_add(count);
        let mut blocks = Vec::new();

        for region in [FLASH, RAM] {
            let start = address.max(region);
            let stop = end.min(region.saturating_add(REGION_SIZE));

            if start < stop {
                let contents = hex(&self.bytes(start, stop));
                let offset = start.saturating_sub(address);
                blocks.push(format!(
                    r#"{{begin="{start:#010x}",offset="{offset:#010x}",end="{stop:#010x}",contents="{contents}"}}"#
                ));
            }
        }

        if blocks.is_empty() {
            return super::error(token, "Unable to read memory.");
        }

        format!("{token}^done,memory=[{}]", blocks.join(","))
    }

    /// Writes `bytes` at `address` for `-data-write-memory-bytes`.
    ///
    /// A write to a flash region of the memory map fails. The text of that refusal is not
    /// checked: neither observed nor read in the GDB source.
    pub fn write(&mut self, token: &str, address: u64, bytes: &[u8]) -> String {
        let end = address.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));

        if in_region(FLASH, address, end) {
            return super::error(token, "Writing to flash memory forbidden in this context");
        }

        if !in_region(RAM, address, end) {
            return super::error(
                token,
                &format!("Cannot access memory at address {address:#x}"),
            );
        }

        let offset = usize::try_from(address.saturating_sub(RAM)).unwrap_or(0);

        if let Some(target) = self.ram.get_mut(offset..offset.saturating_add(bytes.len())) {
            target.copy_from_slice(bytes);
        }

        format!("{token}^done")
    }

    /// Returns the result of `-data-disassemble -s start -e end -- 5`.
    ///
    /// The forms are those of GDB 17.1 (observed): source lines with their instructions
    /// for `main`, a plain list elsewhere, an empty list for an empty range, and an
    /// error at the first address that cannot be read.
    pub fn disassemble(token: &str, start: u64, end: u64) -> String {
        let addresses: Vec<u64> = (start..end).step_by(2).collect();

        if let Some(bad) = addresses.iter().find(|address| !readable(**address)) {
            return super::error(token, &format!("Cannot access memory at address {bad:#x}"));
        }

        let instructions: Vec<String> = addresses
            .iter()
            .map(|address| instruction(*address))
            .collect();
        let in_main = !addresses.is_empty()
            && addresses
                .iter()
                .all(|address| (MAIN_START..MAIN_END).contains(address));

        if !in_main {
            return format!("{token}^done,asm_insns=[{}]", instructions.join(","));
        }

        format!(
            r#"{token}^done,asm_insns=[src_and_asm_line={{line="9",file="main.c",fullname="/src/main.c",line_asm_insn=[]}},src_and_asm_line={{line="10",file="main.c",fullname="/src/main.c",line_asm_insn=[{}]}}]"#,
            instructions.join(",")
        )
    }

    /// Returns the bytes from `start` up to `stop`, both in one region.
    fn bytes(&self, start: u64, stop: u64) -> Vec<u8> {
        if start < RAM {
            return vec![0; usize::try_from(stop.saturating_sub(start)).unwrap_or(0)];
        }

        let from = usize::try_from(start.saturating_sub(RAM)).unwrap_or(0);
        let to = usize::try_from(stop.saturating_sub(RAM)).unwrap_or(0);

        self.ram.get(from..to).unwrap_or_default().to_vec()
    }
}

/// Returns the tuple of the instruction at `address` in mode 5.
fn instruction(address: u64) -> String {
    let function = if (MAIN_START..MAIN_END).contains(&address) {
        format!(
            r#"func-name="main",offset="{}","#,
            address.saturating_sub(MAIN_START)
        )
    } else {
        String::new()
    };

    format!(r#"{{address="{address:#010x}",{function}opcodes="00 00",inst="movs\tr0, r0"}}"#)
}

/// Reports if `address` is in a region and an instruction fits there.
fn readable(address: u64) -> bool {
    [FLASH, RAM]
        .iter()
        .any(|region| in_region(*region, address, address.saturating_add(INSTRUCTION_SIZE)))
}

/// Reports if the range from `start` up to `end` is in the region at `region`.
fn in_region(region: u64, start: u64, end: u64) -> bool {
    start >= region && end <= region.saturating_add(REGION_SIZE) && start < end
}

/// Returns `bytes` as hexadecimal text.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        // A write to a `String` does not fail.
        write!(text, "{byte:02x}").unwrap_or_default();
        text
    })
}

/// Reads hexadecimal text with two digits for each byte.
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    text.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

/// Reads `0x` and hexadecimal digits, or decimal digits.
pub fn number(text: &str) -> Option<u64> {
    match text.strip_prefix("0x") {
        Some(digits) => u64::from_str_radix(digits, 16).ok(),
        None => text.parse().ok(),
    }
}
