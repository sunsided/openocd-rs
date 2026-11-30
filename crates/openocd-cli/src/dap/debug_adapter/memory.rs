//! The low-level views: `readMemory`, `writeMemory` and `disassemble`.
//!
//! A memory reference is an address as text: `0x` and hexadecimal digits, or decimal
//! digits. The stack frames give such a text in `instructionPointerReference`. GDB reads
//! and writes the memory: `-data-read-memory-bytes`, `-data-write-memory-bytes` and
//! `-data-disassemble`. GDB refuses these commands while the target runs (observed with
//! GDB 17.1), thus the requests need a halted target.
//!
//! `writeMemory` changes the target. The debug adapter sends it only when the DAP client
//! sends the request. GDB refuses a write into a flash region of the memory map of
//! OpenOCD; this text is from the GDB source, not observed.
//!
//! The sizes have limits. [`MAX_MEMORY`] bounds one read and one write: OpenOCD with a
//! CMSIS-DAP adapter read about 7 KiB/s (observed on a SAMD21), and one request must end
//! in the time limit of one GDB command. [`MAX_INSTRUCTIONS`] bounds one disassembly.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{DebugAdapter, LineBase};
use crate::dap::mi::{self, Tuple};
use crate::dap::{base64, config};
use crate::failure::{Failure, Kind};

/// The largest `count` of `readMemory` and the largest data of `writeMemory`, in bytes.
pub const MAX_MEMORY: usize = 32 * 1024;

/// The largest `instructionCount` of `disassemble`, and the largest distance of its
/// `instructionOffset` from the address.
pub const MAX_INSTRUCTIONS: u32 = 1024;

/// The number of bytes per instruction that a disassembly range assumes: the largest
/// instruction of ARM and Thumb. A longer instruction needs one more range.
const BYTES_PER_INSTRUCTION: u64 = 4;

/// The maximum number of GDB commands for the instructions after the address.
const FORWARD_ROUNDS: usize = 8;

/// The disassembly mode of GDB: source lines and instructions with their bytes.
const MIXED_WITH_BYTES: u32 = 5;

/// The arguments of `readMemory`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadArguments {
    /// The start address as text.
    memory_reference: String,
    /// A byte offset from the start address. It can be negative.
    #[serde(default)]
    offset: i64,
    /// The number of bytes to read.
    count: u64,
}

/// The arguments of `writeMemory`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteArguments {
    /// The start address as text.
    memory_reference: String,
    /// A byte offset from the start address. It can be negative.
    #[serde(default)]
    offset: i64,
    /// The bytes to write, in base64.
    data: String,
}

/// The arguments of `disassemble`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DisassembleArguments {
    /// The address as text.
    memory_reference: String,
    /// A byte offset from the address.
    #[serde(default)]
    offset: i64,
    /// The index of the first instruction, relative to the instruction at the address.
    #[serde(default)]
    instruction_offset: i64,
    /// The number of instructions. The response has exactly this number.
    instruction_count: u32,
}

/// One instruction of a disassembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instruction {
    /// The address.
    pub address: u64,
    /// The address as GDB writes it, for example `0x000021a4`.
    pub address_text: String,
    /// The bytes as GDB writes them, for example `00 f0 20 ff`. Empty for an invalid
    /// instruction.
    pub bytes: String,
    /// The instruction text. `??` for an invalid instruction.
    pub text: String,
    /// The function that contains the instruction.
    pub symbol: Option<String>,
    /// The source file as `(file, fullname)`.
    pub source: Option<(String, String)>,
    /// The source line, starting at 1.
    pub line: Option<i64>,
}

impl DebugAdapter<'_> {
    /// Answers `readMemory` with `-data-read-memory-bytes`.
    ///
    /// The data is the readable part from the start. The rest is `unreadableBytes`. A
    /// start that GDB cannot read gives no data and `count` unreadable bytes.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the arguments are invalid, `count` is above [`MAX_MEMORY`], or
    /// the target is not halted.
    pub(super) async fn read_memory(&mut self, arguments: &Value) -> Result<Value, Failure> {
        let arguments: ReadArguments = config::read(arguments)?;
        let address = address(&arguments.memory_reference, arguments.offset)?;
        let count = usize::try_from(arguments.count)
            .ok()
            .filter(|count| *count <= MAX_MEMORY)
            .ok_or_else(|| too_large("readMemory count", arguments.count))?;
        self.require_halted()?;

        let bytes = if count == 0 {
            Vec::new()
        } else {
            let command = format!("-data-read-memory-bytes {address:#x} {count}");

            match self.execute(&command).await {
                Ok(results) => readable_prefix(&results, address, count),
                Err(failure) if failure.kind == Kind::Command => Vec::new(),
                Err(failure) => return Err(failure),
            }
        };

        Ok(json!({
            "address": format!("{address:#x}"),
            "data": base64::encode(&bytes),
            "unreadableBytes": count.saturating_sub(bytes.len()),
        }))
    }

    /// Answers `writeMemory` with `-data-write-memory-bytes`. GDB writes all bytes or
    /// none, thus `allowPartial` has no effect.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the arguments are invalid, the data is not base64 or larger than
    /// [`MAX_MEMORY`], the target is not halted, or GDB refuses the write.
    pub(super) async fn write_memory(&mut self, arguments: &Value) -> Result<Value, Failure> {
        let arguments: WriteArguments = config::read(arguments)?;
        let address = address(&arguments.memory_reference, arguments.offset)?;
        let bytes = base64::decode(&arguments.data, MAX_MEMORY)
            .map_err(|error| Failure::new(Kind::Usage, format!("writeMemory data: {error}")))?;
        self.require_halted()?;

        if !bytes.is_empty() {
            let command = format!("-data-write-memory-bytes {address:#x} {}", hex(&bytes));
            self.execute(&command).await?;
        }

        Ok(json!({ "bytesWritten": bytes.len() }))
    }

    /// Answers `disassemble`. Positions that GDB cannot disassemble become invalid
    /// instructions, so that the response has exactly `instructionCount` instructions.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the arguments are invalid, a count is above
    /// [`MAX_INSTRUCTIONS`], or the target is not halted.
    pub(super) async fn disassemble(&mut self, arguments: &Value) -> Result<Value, Failure> {
        let arguments: DisassembleArguments = config::read(arguments)?;
        let base = address(&arguments.memory_reference, arguments.offset)?;
        let count = arguments.instruction_count;
        let skip = arguments.instruction_offset;

        if count > MAX_INSTRUCTIONS || skip.unsigned_abs() > u64::from(MAX_INSTRUCTIONS) {
            return Err(too_large(
                "disassemble instructionCount or instructionOffset",
                u64::from(count).max(skip.unsigned_abs()),
            ));
        }

        self.require_halted()?;

        let instructions = self.instruction_window(base, skip, count).await;
        let lines = self.lines;
        let json: Vec<Value> = instructions
            .iter()
            .map(|instruction| instruction.to_json(lines))
            .collect();

        Ok(json!({ "instructions": json }))
    }

    /// Returns `count` instructions from the index `skip`, relative to the instruction at
    /// `base`. Both values are at most [`MAX_INSTRUCTIONS`] in size.
    async fn instruction_window(&mut self, base: u64, skip: i64, count: u32) -> Vec<Instruction> {
        let count = usize::try_from(count).unwrap_or(0);
        let distance = usize::try_from(skip.unsigned_abs()).unwrap_or(0);

        let mut window = if skip < 0 {
            let mut before = self.instructions_before(base, distance).await;
            let after = count.saturating_sub(distance);
            before.extend(self.instructions_from(base, after).await);
            before
        } else {
            let all = self
                .instructions_from(base, distance.saturating_add(count))
                .await;
            all.into_iter().skip(distance).collect()
        };

        window.truncate(count);
        window
    }

    /// Returns `count` instructions from `address`. Positions after the last
    /// instruction that GDB gives become invalid instructions.
    async fn instructions_from(&mut self, address: u64, count: usize) -> Vec<Instruction> {
        let mut instructions = Vec::new();
        let mut cursor = address;

        for _ in 0..FORWARD_ROUNDS {
            let missing = count.saturating_sub(instructions.len());

            if missing == 0 {
                break;
            }

            let start = cursor;
            let span = u64::try_from(missing)
                .unwrap_or(u64::MAX)
                .saturating_mul(BYTES_PER_INSTRUCTION);
            let batch = self
                .disassemble_range(start, start.saturating_add(span))
                .await;
            let fresh: Vec<Instruction> = batch
                .into_iter()
                .filter(|instruction| instruction.address >= start)
                .collect();

            match fresh.iter().map(Instruction::end).max() {
                Some(next) if next > start => cursor = next,
                _ => break,
            }

            instructions.extend(fresh);
        }

        pad_after(&mut instructions, cursor, count);
        instructions
    }

    /// Returns `count` instructions before `address`. GDB disassembles from an estimated
    /// start, and the last `count` instructions before `address` remain. Missing
    /// positions at the front become invalid instructions.
    async fn instructions_before(&mut self, address: u64, count: usize) -> Vec<Instruction> {
        if count == 0 {
            return Vec::new();
        }

        let span = u64::try_from(count)
            .unwrap_or(u64::MAX)
            .saturating_mul(BYTES_PER_INSTRUCTION);
        let batch = self
            .disassemble_range(address.saturating_sub(span), address)
            .await;
        let mut before: Vec<Instruction> = batch
            .into_iter()
            .filter(|instruction| instruction.address < address)
            .collect();
        let extra = before.len().saturating_sub(count);
        before.drain(..extra);

        pad_before(&mut before, address, count);
        before
    }

    /// Disassembles the addresses from `start` up to `end`. A failure of GDB, for
    /// example for memory that cannot be read, gives no instructions.
    async fn disassemble_range(&mut self, start: u64, end: u64) -> Vec<Instruction> {
        let command = format!("-data-disassemble -s {start:#x} -e {end:#x} -- {MIXED_WITH_BYTES}");

        self.execute(&command)
            .await
            .map(|results| instructions(&results))
            .unwrap_or_default()
    }
}

impl Instruction {
    /// Makes an invalid instruction at `address`: a position that GDB did not
    /// disassemble.
    #[must_use]
    pub fn invalid(address: u64) -> Self {
        Self {
            address,
            address_text: format!("{address:#010x}"),
            bytes: String::new(),
            text: "??".to_owned(),
            symbol: None,
            source: None,
            line: None,
        }
    }

    /// Returns the number of bytes: the hexadecimal digits of [`Instruction::bytes`]
    /// divided by two, at least 1.
    #[must_use]
    pub fn size(&self) -> u64 {
        let digits = self.bytes.chars().filter(char::is_ascii_hexdigit).count();

        u64::try_from(digits / 2).unwrap_or(1).max(1)
    }

    /// Returns the address after the instruction.
    #[must_use]
    pub fn end(&self) -> u64 {
        self.address.saturating_add(self.size())
    }

    /// Returns the DAP form of the instruction, with the lines in the base `lines`.
    #[must_use]
    pub fn to_json(&self, lines: LineBase) -> Value {
        let mut json = Map::new();
        json.insert("address".to_owned(), json!(self.address_text));
        json.insert("instruction".to_owned(), json!(self.text));

        if self.bytes.is_empty() {
            json.insert("presentationHint".to_owned(), json!("invalid"));
        } else {
            json.insert("instructionBytes".to_owned(), json!(self.bytes));
        }

        if let Some(symbol) = &self.symbol {
            json.insert("symbol".to_owned(), json!(symbol));
        }

        if let Some((name, path)) = &self.source {
            json.insert("location".to_owned(), json!({ "name": name, "path": path }));
        }

        if let Some(line) = self.line {
            json.insert("line".to_owned(), json!(lines.line_out(line)));
        }

        Value::Object(json)
    }
}

/// Reads a memory reference and adds `offset`.
///
/// # Errors
///
/// A usage [`Failure`] when `reference` is not a number, or the sum is outside 64 bits.
pub fn address(reference: &str, offset: i64) -> Result<u64, Failure> {
    let base = parse_number(reference).ok_or_else(|| {
        Failure::new(
            Kind::Usage,
            format!("not a memory reference: {reference:?}"),
        )
    })?;

    base.checked_add_signed(offset).ok_or_else(|| {
        Failure::new(
            Kind::Usage,
            format!("the address {reference} {offset:+} is outside 64 bits"),
        )
    })
}

/// Reads `0x` and hexadecimal digits, or decimal digits.
#[must_use]
pub fn parse_number(text: &str) -> Option<u64> {
    let text = text.trim();

    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(digits) => u64::from_str_radix(digits, 16).ok(),
        None => text.parse().ok(),
    }
}

/// Makes the usage failure for a size above its limit.
fn too_large(what: &str, size: u64) -> Failure {
    Failure::new(
        Kind::Usage,
        format!("{what} {size} is above the limit of ocdctl dap"),
    )
}

/// Returns the bytes of the memory blocks of `-data-read-memory-bytes` that follow
/// `address` without a gap, at most `count` bytes. GDB leaves out the blocks that it
/// cannot read.
#[must_use]
pub fn readable_prefix(results: &Tuple, address: u64, count: usize) -> Vec<u8> {
    let blocks = results
        .get("memory")
        .and_then(mi::Value::as_list)
        .unwrap_or_default();
    let mut bytes = Vec::new();
    let mut expected = address;

    for block in blocks.iter().filter_map(mi::Value::as_tuple) {
        let begin = block.text("begin").and_then(parse_number);
        let contents = block.text("contents").and_then(unhex);

        let (Some(begin), Some(contents)) = (begin, contents) else {
            break;
        };

        if begin != expected {
            break;
        }

        expected = begin.saturating_add(u64::try_from(contents.len()).unwrap_or(u64::MAX));
        bytes.extend(contents);
    }

    bytes.truncate(count);
    bytes
}

/// Returns `bytes` as hexadecimal text with two digits for each byte.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().saturating_mul(2));

    for byte in bytes {
        for nibble in [byte >> 4, byte & 0x0f] {
            text.push(char::from_digit(u32::from(nibble), 16).unwrap_or('0'));
        }
    }

    text
}

/// Reads hexadecimal text with two digits for each byte. Returns `None` for other text.
#[must_use]
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }

    text.as_bytes()
        .chunks(2)
        .map(|pair| {
            let pair = std::str::from_utf8(pair).ok()?;
            u8::from_str_radix(pair, 16).ok()
        })
        .collect()
}

/// Converts the result of `-data-disassemble` in mode 5 into instructions.
///
/// GDB gives each source line as a tuple with `line`, `file`, `fullname` and the list
/// `line_asm_insn`, which can be empty. Without line information, GDB gives the
/// instruction tuples directly in the list (observed with GDB 17.1).
#[must_use]
pub fn instructions(results: &Tuple) -> Vec<Instruction> {
    let entries = results
        .get("asm_insns")
        .and_then(mi::Value::as_list)
        .unwrap_or_default();
    let mut instructions = Vec::new();

    for entry in entries.iter().filter_map(mi::Value::as_tuple) {
        match entry.get("line_asm_insn").and_then(mi::Value::as_list) {
            Some(inner) => {
                let source = entry.text("fullname").map(|path| {
                    (
                        entry.text("file").unwrap_or(path).to_owned(),
                        path.to_owned(),
                    )
                });
                let line = entry.text("line").and_then(|line| line.parse().ok());

                instructions.extend(inner.iter().filter_map(mi::Value::as_tuple).filter_map(
                    |tuple| {
                        let mut instruction = instruction(tuple)?;
                        instruction.source.clone_from(&source);
                        instruction.line = line;
                        Some(instruction)
                    },
                ));
            }
            None => instructions.extend(instruction(entry)),
        }
    }

    instructions.sort_by_key(|instruction| instruction.address);
    instructions
}

/// Converts one instruction tuple. Returns `None` without a valid address.
fn instruction(tuple: &Tuple) -> Option<Instruction> {
    let address_text = tuple.text("address")?;

    Some(Instruction {
        address: parse_number(address_text)?,
        address_text: address_text.to_owned(),
        bytes: tuple.text("opcodes").unwrap_or_default().to_owned(),
        text: tuple.text("inst").unwrap_or("??").to_owned(),
        symbol: tuple.text("func-name").map(ToOwned::to_owned),
        source: None,
        line: None,
    })
}

/// Appends invalid instructions from `cursor` until `instructions` has `count` of them.
fn pad_after(instructions: &mut Vec<Instruction>, cursor: u64, count: usize) {
    let mut address = cursor;

    while instructions.len() < count {
        instructions.push(Instruction::invalid(address));
        address = address.saturating_add(1);
    }
}

/// Puts invalid instructions before the first one until `instructions` has `count` of
/// them. `address` is the end of the range.
fn pad_before(instructions: &mut Vec<Instruction>, address: u64, count: usize) {
    let missing = count.saturating_sub(instructions.len());
    let first = instructions
        .first()
        .map_or(address, |instruction| instruction.address);
    let start = first.saturating_sub(u64::try_from(missing).unwrap_or(u64::MAX));

    let padding = (0..missing).map(|index| {
        Instruction::invalid(start.saturating_add(u64::try_from(index).unwrap_or(u64::MAX)))
    });
    instructions.splice(0..0, padding);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the results of the record `line`.
    fn results(line: &str) -> Tuple {
        match mi::parse(line).unwrap() {
            mi::Record::Result { results, .. } => results,
            other => panic!("no results in {other:?}"),
        }
    }

    /// References are hexadecimal or decimal, and the offset can be negative.
    #[test]
    fn addresses_are_read() {
        assert_eq!(address("0x20000000", 16).unwrap(), 0x2000_0010);
        assert_eq!(address("0X10", -16).unwrap(), 0);
        assert_eq!(address("4096", 0).unwrap(), 4096);
        assert!(address("0x10", -17).is_err(), "below 0");
        assert!(address("main", 0).is_err(), "a symbol");
        assert!(address(&u64::MAX.to_string(), 1).is_err(), "above 64 bits");
    }

    /// The data ends at the first gap and at `count` (blocks observed with GDB 17.1).
    #[test]
    fn readable_prefix_stops_at_a_gap() {
        let two = results(
            r#"9^done,memory=[{begin="0x0003fff8",offset="0x00000000",end="0x00040000",contents="ffffffffffffffff"},{begin="0x00040000",offset="0x00000008",end="0x00040008",contents="0000000000000000"}]"#,
        );
        let gap = results(
            r#"9^done,memory=[{begin="0x10",offset="0x0",end="0x12",contents="0102"},{begin="0x14",offset="0x4",end="0x16",contents="0304"}]"#,
        );

        assert_eq!(readable_prefix(&two, 0x3fff8, 16).len(), 16);
        assert_eq!(readable_prefix(&two, 0x3fff8, 4), [0xff; 4]);
        assert_eq!(readable_prefix(&gap, 0x10, 6), [1, 2]);
        assert_eq!(readable_prefix(&gap, 0x0f, 6), Vec::<u8>::new());
    }

    /// Hexadecimal text goes both ways, and odd or wrong text is refused.
    #[test]
    fn hexadecimal_text() {
        assert_eq!(hex(&[0, 0xab, 0x10]), "00ab10");
        assert_eq!(unhex("00ab10"), Some(vec![0, 0xab, 0x10]));
        assert_eq!(unhex("0"), None);
        assert_eq!(unhex("zz"), None);
    }

    /// Mode 5 gives source lines with instructions, and empty lines are skipped
    /// (observed with GDB 17.1).
    #[test]
    fn instructions_from_mode_5() {
        let mixed = results(
            r#"11^done,asm_insns=[src_and_asm_line={line="14",file="a.ino",fullname="/s/a.ino",line_asm_insn=[]},src_and_asm_line={line="16",file="a.ino",fullname="/s/a.ino",line_asm_insn=[{address="0x00002100",func-name="setup()",offset="0",opcodes="96 21",inst="movs\tr1, #150"}]},src_and_asm_line={line="14",file="a.ino",fullname="/s/a.ino",line_asm_insn=[{address="0x00002102",func-name="setup()",offset="2",opcodes="00 f0 20 ff",inst="bl\t0x2f50"}]}]"#,
        );
        let plain = results(
            r#"12^done,asm_insns=[{address="0x00000000",opcodes="fc 7f",inst="ldrb\tr4, [r7, #31]"}]"#,
        );

        let mixed = instructions(&mixed);
        let plain = instructions(&plain);

        assert_eq!(mixed.len(), 2);
        assert_eq!(mixed[0].line, Some(16));
        assert_eq!(mixed[1].line, Some(14));
        assert_eq!(mixed[1].size(), 4);
        assert_eq!(mixed[1].end(), 0x2106);
        assert_eq!(
            mixed[0].to_json(LineBase::default()),
            json!({ "address": "0x00002100", "instruction": "movs\tr1, #150",
                    "instructionBytes": "96 21", "symbol": "setup()",
                    "location": { "name": "a.ino", "path": "/s/a.ino" }, "line": 16 })
        );
        assert_eq!(plain[0].source, None);
        assert_eq!(plain[0].size(), 2);
    }

    /// Padding keeps the count, the addresses rise, and invalid instructions say so.
    #[test]
    fn padding_keeps_the_count() {
        let mut after = vec![Instruction::invalid(0x100)];
        let mut before = vec![Instruction::invalid(0x100)];

        pad_after(&mut after, 0x101, 3);
        pad_before(&mut before, 0x102, 3);

        let addresses = |list: &[Instruction]| list.iter().map(|i| i.address).collect::<Vec<_>>();
        assert_eq!(addresses(&after), [0x100, 0x101, 0x102]);
        assert_eq!(addresses(&before), [0xfe, 0xff, 0x100]);
        assert_eq!(
            Instruction::invalid(0x10).to_json(LineBase::default()),
            json!({ "address": "0x00000010", "instruction": "??", "presentationHint": "invalid" })
        );
    }
}
