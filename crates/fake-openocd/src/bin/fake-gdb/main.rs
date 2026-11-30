//! A stand-in for GDB in GDB/MI 3 mode, for the tests of `ocdctl dap`.
//!
//! The program answers the GDB/MI commands that `ocdctl dap` sends, with records in the
//! form of GDB 17.1 (observed with `gdbserver`). Before each answer it echoes the command
//! line as a log stream record (`&"..."`). `ocdctl dap` writes the log stream to its
//! standard error, so that a test sees each command.
//!
//! `-target-select` opens a TCP connection to the address. The connection fails when
//! no program listens there, as with a real GDB. The target is a fake Cortex-M with one
//! thread, halted in `main` at `/src/main.c:10`.
//!
//! The environment variable `FAKE_GDB` selects failure cases. It holds words with commas
//! between them:
//!
//! | Word | Effect |
//! |---|---|
//! | `old` | `-gdb-version` reports GDB 8.3 |
//! | `no-mi3` | refuses `-i=mi3` as a GDB before version 9 does, and ends with exit code 1 |
//!
//! Without `-gdb-set mi-async on`, `-exec-interrupt` fails while the target runs. A real
//! GDB does not read commands in that state. As GDB 17.1 does, `-thread-info` fails while
//! the target runs, and `-stack-list-frames` fails for a first frame after the stack.
//!
//! [`memory`] has the memory of the target. As GDB 17.1 does, the memory commands fail
//! while the target runs, and `-gdb-set may-write-memory off` makes a write fail.
//! [`breakpoints`] has the breakpoints, [`symbols`] the locals, variable objects,
//! registers and expressions.
//!
//! `-exec-continue` with a breakpoint stops at once at the first breakpoint. With more
//! locations than [`breakpoints::HARDWARE_BREAKPOINTS`], it fails as GDB 17.1 did on a
//! SAMD21 (observed): `^running` and `*running`, then `^error` with the same token, and
//! the target stays halted. When a breakpoint is at the program counter, GDB first steps
//! over it and then stops without a reason, without `^error`.

#![forbid(unsafe_code)]

mod breakpoints;
mod memory;
mod symbols;

use std::env;
use std::io::{self, BufRead, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::process::ExitCode;
use std::time::Duration;

use breakpoints::Breakpoints;
use memory::Memory;
use symbols::{Symbols, Writes};

/// The name of the environment variable that selects failure cases.
const BEHAVIOUR: &str = "FAKE_GDB";

/// The frame of each stop.
const FRAME: &str = r#"frame={addr="0x08000100",func="main",args=[],file="main.c",fullname="/src/main.c",line="10",arch="armv7e-m"}"#;

/// The time limit of the connection to the target.
const CONNECT_LIMIT: Duration = Duration::from_secs(5);

/// The refusal of a command that needs a halted target (observed with GDB 17.1).
const RUNNING: &str = "Cannot execute this command while the target is running.\nUse the \"interrupt\" command to stop the target\nand then try again.";

/// The state of the fake target and of the fake GDB.
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is one independent setting of GDB or state of the target"
)]
struct Fake {
    /// The connection to the target. `None` before `-target-select` and after the
    /// detach.
    connection: Option<TcpStream>,
    /// `-gdb-set mi-async on` was sent.
    async_mode: bool,
    /// The target runs.
    running: bool,
    /// `-gdb-version` reports GDB 8.3.
    old: bool,
    /// `-gdb-set may-write-memory off` was sent last.
    no_memory_writes: bool,
    /// `-gdb-set may-write-registers off` was sent last.
    no_register_writes: bool,
    /// The memory of the target.
    memory: Memory,
    /// The breakpoints.
    breakpoints: Breakpoints,
    /// The variable objects.
    symbols: Symbols,
}

/// Plays GDB until `-gdb-exit` or the end of the input.
fn main() -> ExitCode {
    let words = env::var(BEHAVIOUR).unwrap_or_default();
    let has = |word: &str| words.split(',').any(|candidate| candidate == word);
    let mi3 = env::args().any(|argument| argument == "-i=mi3");

    if !mi3 || has("no-mi3") {
        eprintln!("Interpreter `mi3' unrecognized");
        return ExitCode::FAILURE;
    }

    let mut fake = Fake {
        old: has("old"),
        ..Fake::default()
    };

    if run(&mut fake).is_err() {
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

/// Answers each command line of the standard input.
///
/// # Errors
///
/// The I/O error of the standard input or output.
fn run(fake: &mut Fake) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "=thread-group-added,id=\"i1\"\n(gdb) ")?;
    out.flush()?;

    for line in io::stdin().lock().lines() {
        let line = line?;
        let (token, command, rest) = split(&line);

        writeln!(out, "&\"{}\\n\"", escape(&line))?;

        for record in fake.answer(token, command, rest) {
            writeln!(out, "{record}")?;
        }

        writeln!(out, "(gdb) ")?;
        out.flush()?;

        if command == "-gdb-exit" {
            break;
        }
    }

    Ok(())
}

/// Splits the arguments of a command into words. A word in double quotes is a C string,
/// as GDB reads it: the quotes go, and `\\` and `\"` become `\` and `"`.
fn words(rest: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut characters = rest.chars().peekable();

    while let Some(&first) = characters.peek() {
        if first.is_whitespace() {
            characters.next();
            continue;
        }

        let mut word = String::new();

        if first == '"' {
            characters.next();

            while let Some(character) = characters.next() {
                match character {
                    '"' => break,
                    '\\' => word.extend(characters.next()),
                    other => word.push(other),
                }
            }
        } else {
            while let Some(character) = characters.next_if(|character| !character.is_whitespace()) {
                word.push(character);
            }
        }

        words.push(word);
    }

    words
}

/// Splits a command line into the token, the command and the rest.
fn split(line: &str) -> (&str, &str, &str) {
    let start = line
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(line.len());
    let (token, command) = line.split_at(start);
    let (command, rest) = command.split_once(' ').unwrap_or((command, ""));

    (token, command, rest)
}

/// Escapes `\`, `"` and line ends for a C string.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

impl Fake {
    /// Returns the records for one command.
    fn answer(&mut self, token: &str, command: &str, rest: &str) -> Vec<String> {
        match command {
            "-gdb-version" => vec![self.version(), format!("{token}^done")],
            "-gdb-set" => vec![self.set(token, rest)],
            "-file-exec-and-symbols" | "-interpreter-exec" => vec![format!("{token}^done")],
            "-gdb-exit" => vec![format!("{token}^exit")],
            "-target-select" => self.connect(token, rest),
            "-thread-info" => vec![self.threads(token)],
            "-stack-list-frames" if past_the_stack(rest) => {
                vec![error(
                    token,
                    "-stack-list-frames: Not enough frames in stack.",
                )]
            }
            "-stack-list-frames" => vec![format!(
                r#"{token}^done,stack=[frame={{level="0",addr="0x08000100",func="main",file="main.c",fullname="/src/main.c",line="10",arch="armv7e-m"}},frame={{level="1",addr="0x08000080",func="Reset_Handler",arch="armv7e-m"}}]"#
            )],
            "-exec-continue" => self.resume(token),
            "-exec-interrupt" => self.interrupt(token),
            "-exec-next" | "-exec-step" | "-exec-next-instruction" | "-exec-step-instruction" => {
                self.step(token, "end-stepping-range")
            }
            "-exec-finish" => self.step(token, "function-finished"),
            "-target-detach" => self.detach(token),
            "-data-read-memory-bytes" | "-data-write-memory-bytes" | "-data-disassemble" => {
                vec![self.memory_command(token, command, rest)]
            }
            "-break-insert" | "-break-delete" if self.running => vec![error(token, RUNNING)],
            "-break-insert" => vec![self.breakpoints.insert(token, &words(rest))],
            "-break-delete" => vec![self.breakpoints.delete(token, &words(rest))],
            _ => self.symbol_command(token, command, rest),
        }
    }

    /// Answers the commands of locals, variable objects, registers and expressions.
    fn symbol_command(&mut self, token: &str, command: &str, rest: &str) -> Vec<String> {
        let words = words(rest);
        let writes = Writes {
            memory: !self.no_memory_writes,
            registers: !self.no_register_writes,
        };

        let record = match command {
            "-stack-list-variables" => Symbols::locals(token, &words, self.running),
            "-var-create" => self.symbols.create(token, &words, writes),
            "-var-list-children" => self.symbols.children(token, &words),
            "-var-assign" => self.symbols.assign(token, &words, writes),
            "-var-delete" => self.symbols.delete(token, &words),
            "-data-evaluate-expression" if self.running => error(token, RUNNING),
            "-data-evaluate-expression" => Symbols::evaluate(token, &words, writes),
            "-data-list-register-names" => Symbols::register_names(token),
            "-data-list-register-values" => Symbols::register_values(token, self.running),
            _ => error(token, &format!("Undefined MI command: {command}")),
        };

        vec![record]
    }

    /// Answers `-gdb-set` for the settings that `ocdctl dap` changes.
    fn set(&mut self, token: &str, rest: &str) -> String {
        match rest {
            "mi-async on" => self.async_mode = true,
            "may-write-memory off" => self.no_memory_writes = true,
            "may-write-memory on" => self.no_memory_writes = false,
            "may-write-registers off" => self.no_register_writes = true,
            "may-write-registers on" => self.no_register_writes = false,
            _ => {}
        }

        format!("{token}^done")
    }

    /// Answers a memory command. GDB refuses each of them while the target runs, and the
    /// disassembly then reports the start address as not readable (observed with GDB 17.1).
    fn memory_command(&mut self, token: &str, command: &str, rest: &str) -> String {
        let words: Vec<&str> = rest.split_whitespace().collect();

        match (command, words.as_slice()) {
            ("-data-disassemble", ["-s", start, "-e", end, "--", "5"]) => {
                match (memory::number(start), memory::number(end)) {
                    (Some(start), _) if self.running => error(
                        token,
                        &format!("Cannot access memory at address {start:#x}"),
                    ),
                    (Some(start), Some(end)) => Memory::disassemble(token, start, end),
                    _ => error(token, "fake-gdb: bad -data-disassemble arguments"),
                }
            }
            _ if self.running => error(token, RUNNING),
            ("-data-read-memory-bytes", [address, count]) => {
                match (memory::number(address), count.parse()) {
                    (Some(address), Ok(count)) => self.memory.read(token, address, count),
                    _ => error(token, "fake-gdb: bad -data-read-memory-bytes arguments"),
                }
            }
            ("-data-write-memory-bytes", [address, contents]) => {
                self.write_memory(token, address, contents)
            }
            _ => error(token, &format!("fake-gdb: bad arguments for {command}")),
        }
    }

    /// Answers `-data-write-memory-bytes`. The text of the refusal is the one of GDB 17.1
    /// for a write in an expression (observed).
    fn write_memory(&mut self, token: &str, address: &str, contents: &str) -> String {
        let (Some(address), Some(bytes)) = (memory::number(address), memory::unhex(contents))
        else {
            return error(token, "fake-gdb: bad -data-write-memory-bytes arguments");
        };

        if self.no_memory_writes {
            return error(
                token,
                &format!(
                    "Writing to memory is not allowed (addr {address:#x}, len {})",
                    bytes.len()
                ),
            );
        }

        self.memory.write(token, address, &bytes)
    }

    /// Returns the console record of `-gdb-version`.
    fn version(&self) -> String {
        let version = if self.old { "8.3" } else { "17.1" };

        format!(r#"~"GNU gdb (fake) {version}\n""#)
    }

    /// Connects to the address in `rest`, for example `extended-remote "127.0.0.1:3333"`.
    fn connect(&mut self, token: &str, rest: &str) -> Vec<String> {
        let address = rest.strip_prefix("extended-remote ").unwrap_or(rest);
        let connection = address.to_socket_addrs().and_then(|mut addresses| {
            let address = addresses
                .next()
                .ok_or_else(|| io::Error::other("no address"))?;

            TcpStream::connect_timeout(&address, CONNECT_LIMIT)
        });

        match connection {
            Ok(connection) => {
                self.connection = Some(connection);
                vec![
                    r#"=thread-group-started,id="i1",pid="42000""#.to_owned(),
                    r#"=thread-created,id="1",group-id="i1""#.to_owned(),
                    format!(r#"*stopped,{FRAME},thread-id="1",stopped-threads="all""#),
                    format!("{token}^connected"),
                ]
            }
            Err(source) => vec![error(token, &format!("{address}: {source}."))],
        }
    }

    /// Returns the result of `-thread-info`.
    fn threads(&self, token: &str) -> String {
        if self.connection.is_none() {
            return format!("{token}^done,threads=[]");
        }

        if self.running {
            return error(
                token,
                "Cannot execute this command while the target is running.",
            );
        }

        format!(
            r#"{token}^done,threads=[{{id="1",target-id="Remote target",{FRAME},state="stopped"}}],current-thread-id="1""#
        )
    }

    /// Lets the target run.
    fn resume(&mut self, token: &str) -> Vec<String> {
        if let Some(refused) = self.refuse(token) {
            return vec![refused];
        }

        let mut records = vec![
            format!("{token}^running"),
            r#"*running,thread-id="all""#.to_owned(),
        ];

        if self.breakpoints.locations() > breakpoints::HARDWARE_BREAKPOINTS
            && self.breakpoints.at_pc()
        {
            records.extend(stepped_over_and_refused());
            return records;
        }

        if self.breakpoints.locations() > breakpoints::HARDWARE_BREAKPOINTS {
            records.push(
                r#"&"Cannot insert hardware breakpoint 5:Remote failure reply: 0E.\n""#.to_owned(),
            );
            records.push(error(token, "Command aborted."));
            return records;
        }

        match self.breakpoints.first() {
            Some(number) => records.push(format!(
                r#"*stopped,reason="breakpoint-hit",disp="keep",bkptno="{number}",{FRAME},thread-id="1",stopped-threads="all""#
            )),
            None => self.running = true,
        }

        records
    }

    /// Halts the target.
    fn interrupt(&mut self, token: &str) -> Vec<String> {
        if !self.running {
            return vec![format!("{token}^done")];
        }

        if !self.async_mode {
            return vec![error(
                token,
                "fake-gdb reads no command while the target runs",
            )];
        }

        self.running = false;

        vec![
            format!("{token}^done"),
            format!(
                r#"*stopped,reason="signal-received",signal-name="SIGINT",signal-meaning="Interrupt",{FRAME},thread-id="1",stopped-threads="all""#
            ),
        ]
    }

    /// Runs one step and stops with `reason`.
    fn step(&mut self, token: &str, reason: &str) -> Vec<String> {
        if let Some(refused) = self.refuse(token) {
            return vec![refused];
        }

        vec![
            format!("{token}^running"),
            r#"*running,thread-id="all""#.to_owned(),
            format!(r#"*stopped,reason="{reason}",{FRAME},thread-id="1",stopped-threads="all""#),
        ]
    }

    /// Detaches from the target.
    fn detach(&mut self, token: &str) -> Vec<String> {
        if let Some(refused) = self.refuse(token) {
            return vec![refused];
        }

        self.connection = None;

        vec![
            r#"=thread-exited,id="1",group-id="i1""#.to_owned(),
            format!("{token}^done"),
        ]
    }

    /// Returns the error record for a command that needs a halted, connected target,
    /// when the target is not in that state.
    fn refuse(&self, token: &str) -> Option<String> {
        if self.connection.is_none() {
            return Some(error(token, "The program is not being run."));
        }

        self.running.then(|| {
            error(
                token,
                "Cannot execute this command while the selected thread is running.",
            )
        })
    }
}

/// Returns the records after `^running` when GDB steps over a breakpoint at the program
/// counter and then cannot insert the breakpoints: no `^error`, but a stop without reason
/// at the next instruction (observed with GDB 17.1 and OpenOCD 0.12.0 on a SAMD21).
fn stepped_over_and_refused() -> Vec<String> {
    vec![
        r#"@"[fake.cpu] Can not find free FPB Comparator!\n""#.to_owned(),
        r#"&"Cannot insert hardware breakpoint 3:Remote failure reply: 0E.\n""#.to_owned(),
        r#"*stopped,frame={addr="0x08000102",func="main",args=[],file="main.c",fullname="/src/main.c",line="11",arch="armv7e-m"},thread-id="1",stopped-threads="all""#.to_owned(),
    ]
}

/// Reports if the arguments of `-stack-list-frames` start after the two frames of the
/// fake stack, as `--thread 1 20 39` does.
fn past_the_stack(rest: &str) -> bool {
    rest.split_whitespace()
        .nth(2)
        .and_then(|low| low.parse::<u32>().ok())
        .is_some_and(|low| low >= 2)
}

/// Returns an error record with `message`.
fn error(token: &str, message: &str) -> String {
    format!(r#"{token}^error,msg="{}""#, escape(message))
}
