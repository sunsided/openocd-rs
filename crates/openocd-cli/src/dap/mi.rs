//! A parser for the output of GDB/MI, the machine interface of GDB.
//!
//! GDB writes one record on each line. The grammar is in the GDB manual, section
//! "GDB/MI Output Syntax"
//! (<https://sourceware.org/gdb/current/onlinedocs/gdb.html/GDB_002fMI-Output-Syntax.html>):
//!
//! ```text
//! result-record  -> [ token ] "^" result-class ( "," result )*
//! async-record   -> [ token ] ( "*" | "+" | "=" ) async-class ( "," result )*
//! stream-record  -> ( "~" | "@" | "&" ) c-string
//! result         -> variable "=" value
//! value          -> const | tuple | list
//! tuple          -> "{}" | "{" result ( "," result )* "}"
//! list           -> "[]" | "[" value ( "," value )* "]" | "[" result ( "," result )* "]"
//! ```
//!
//! The line `(gdb)` ends each group of records. The parser reads one line without its line
//! end. It is for MI version 3, which the debug adapter requests with `-i=mi3`.
//!
//! The output of GDB is untrusted input. The parser returns an [`Error`] for each line that
//! does not agree with the grammar, and it never panics. Its recursion depth is at most
//! [`MAX_DEPTH`]. The size of the result is linear in the length of the line.
//!
//! The file uses only `std`. The fuzz target `gdbmi_parse` includes it with `#[path]`, so
//! that the parser needs no library target in `openocd-cli`.

use std::fmt::{self, Write};

/// The maximum nesting depth of tuples and lists. A deeper value is an [`Error`].
///
/// GDB nests a few levels only, for example a frame in a thread in a list. The limit
/// bounds the recursion of the parser.
pub const MAX_DEPTH: usize = 64;

/// One line of GDB/MI output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// The result of a command: `[token]^class,results`.
    Result {
        /// The token of the command. `None` when the command had no token.
        token: Option<u64>,
        /// The outcome of the command.
        class: ResultClass,
        /// The data of the result.
        results: Tuple,
    },

    /// A change of state: `[token]*class`, `+class` or `=class`, with results.
    Async {
        /// The token of the command that caused the record, when GDB gives one.
        token: Option<u64>,
        /// The type of the record.
        kind: AsyncKind,
        /// The name of the change, for example `stopped` or `thread-created`.
        class: String,
        /// The data of the change.
        results: Tuple,
    },

    /// Text for a person: `~"..."`, `@"..."` or `&"..."`.
    Stream {
        /// The source of the text.
        kind: StreamKind,
        /// The decoded text.
        text: String,
    },

    /// The line `(gdb)` at the end of each group of records.
    Prompt,
}

/// The outcome of a command in a result record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultClass {
    /// `done`: the command is complete.
    Done,
    /// `running`: the target runs. It is equal to `done` for the command itself.
    Running,
    /// `connected`: GDB is connected to the target.
    Connected,
    /// `error`: the command failed. The result `msg` has the reason.
    Error,
    /// `exit`: GDB ends.
    Exit,
}

impl ResultClass {
    /// Returns the word of the class in the output.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Running => "running",
            Self::Connected => "connected",
            Self::Error => "error",
            Self::Exit => "exit",
        }
    }

    /// Finds the class for `word`. Returns `None` for a word that is not in the grammar.
    fn from_word(word: &[u8]) -> Option<Self> {
        [
            Self::Done,
            Self::Running,
            Self::Connected,
            Self::Error,
            Self::Exit,
        ]
        .into_iter()
        .find(|class| class.word().as_bytes() == word)
    }
}

/// The type of an async record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsyncKind {
    /// `*`: the target changed its execution state, for example `stopped`.
    Exec,
    /// `+`: the progress of a slow operation.
    Status,
    /// `=`: other information, for example a new thread.
    Notify,
}

impl AsyncKind {
    /// Returns the first character of the record.
    #[must_use]
    pub const fn marker(self) -> char {
        match self {
            Self::Exec => '*',
            Self::Status => '+',
            Self::Notify => '=',
        }
    }
}

/// The source of the text in a stream record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    /// `~`: the output of the GDB console, for example the answer to a CLI command.
    Console,
    /// `@`: the output of the target program.
    Target,
    /// `&`: the log of GDB, for example warnings and the echo of CLI commands.
    Log,
}

impl StreamKind {
    /// Returns the first character of the record.
    #[must_use]
    pub const fn marker(self) -> char {
        match self {
            Self::Console => '~',
            Self::Target => '@',
            Self::Log => '&',
        }
    }
}

/// A value: a text, a tuple or a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A C string, decoded.
    Const(String),
    /// A sequence of named values.
    Tuple(Tuple),
    /// A sequence of values.
    ///
    /// The grammar also permits a list of named values, for example
    /// `stack=[frame={...},frame={...}]`. The names in such a list repeat the type of the
    /// element. The parser drops them.
    List(Vec<Value>),
}

impl Value {
    /// Returns the text of a [`Value::Const`].
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Const(text) => Some(text),
            _ => None,
        }
    }

    /// Returns the tuple of a [`Value::Tuple`].
    #[must_use]
    pub const fn as_tuple(&self) -> Option<&Tuple> {
        match self {
            Self::Tuple(tuple) => Some(tuple),
            _ => None,
        }
    }

    /// Returns the elements of a [`Value::List`].
    #[must_use]
    pub fn as_list(&self) -> Option<&[Self]> {
        match self {
            Self::List(values) => Some(values),
            _ => None,
        }
    }
}

/// A sequence of named values, in the sequence of the output. A name can occur more than
/// once.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tuple(pub Vec<(String, Value)>);

impl Tuple {
    /// Returns the first value with the name `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value)
    }

    /// Returns the text of the first value with the name `name`, when it is a text.
    #[must_use]
    pub fn text(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(Value::as_str)
    }
}

/// A line that does not agree with the grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// The byte offset in the line at which the parser stopped. It is not larger than the
    /// length of the line.
    pub offset: usize,
    /// What the parser expected at that offset.
    reason: &'static str,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "malformed GDB/MI output at byte {}: {}",
            self.offset, self.reason
        )
    }
}

impl std::error::Error for Error {}

/// Parses one line of GDB/MI output. A line end at the end of `line` is ignored.
///
/// # Errors
///
/// An [`Error`] when the line does not agree with the grammar, when a token does not fit
/// in 64 bits or when the nesting is deeper than [`MAX_DEPTH`].
pub fn parse(line: &str) -> Result<Record, Error> {
    let line = line.trim_end_matches(['\r', '\n']);

    if line.trim_end() == "(gdb)" {
        return Ok(Record::Prompt);
    }

    let mut cursor = Cursor::new(line.as_bytes());
    let token = cursor.token()?;
    let record = match (cursor.next(), token) {
        (Some(b'^'), _) => result_record(&mut cursor, token)?,
        (Some(b'*'), _) => async_record(&mut cursor, token, AsyncKind::Exec)?,
        (Some(b'+'), _) => async_record(&mut cursor, token, AsyncKind::Status)?,
        (Some(b'='), _) => async_record(&mut cursor, token, AsyncKind::Notify)?,
        (Some(b'~'), None) => stream_record(&mut cursor, StreamKind::Console)?,
        (Some(b'@'), None) => stream_record(&mut cursor, StreamKind::Target)?,
        (Some(b'&'), None) => stream_record(&mut cursor, StreamKind::Log)?,
        _ => return Err(cursor.error("a record type")),
    };

    cursor.end()?;

    Ok(record)
}

/// Parses the rest of a result record after `^`.
///
/// # Errors
///
/// An [`Error`] for an unknown class or malformed results.
fn result_record(cursor: &mut Cursor<'_>, token: Option<u64>) -> Result<Record, Error> {
    let word = cursor.word();
    let class = ResultClass::from_word(word).ok_or_else(|| cursor.error("a result class"))?;

    Ok(Record::Result {
        token,
        class,
        results: cursor.trailing_results()?,
    })
}

/// Parses the rest of an async record after its marker.
///
/// # Errors
///
/// An [`Error`] for an empty class or malformed results.
fn async_record(
    cursor: &mut Cursor<'_>,
    token: Option<u64>,
    kind: AsyncKind,
) -> Result<Record, Error> {
    let class = cursor.name("an async class")?;

    Ok(Record::Async {
        token,
        kind,
        class,
        results: cursor.trailing_results()?,
    })
}

/// Parses the rest of a stream record after its marker.
///
/// # Errors
///
/// An [`Error`] when the rest is not one C string.
fn stream_record(cursor: &mut Cursor<'_>, kind: StreamKind) -> Result<Record, Error> {
    Ok(Record::Stream {
        kind,
        text: cursor.c_string()?,
    })
}

/// Reports if `byte` can be part of a variable name or a class.
const fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

/// The read position in one line.
struct Cursor<'a> {
    /// The bytes of the line.
    bytes: &'a [u8],
    /// The offset of the next byte. Never larger than the length of `bytes`.
    offset: usize,
}

impl<'a> Cursor<'a> {
    /// Makes a cursor at the start of `bytes`.
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    /// Makes an error at the current offset.
    const fn error(&self, reason: &'static str) -> Error {
        Error {
            offset: self.offset,
            reason,
        }
    }

    /// Returns the next byte without a move.
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.offset).copied()
    }

    /// Returns the next byte and moves past it.
    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.offset = self.offset.saturating_add(1);

        Some(byte)
    }

    /// Moves past the next byte when it is `byte`. Reports if it moved.
    fn eat(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);

        if found {
            self.offset = self.offset.saturating_add(1);
        }

        found
    }

    /// Moves past `byte`.
    ///
    /// # Errors
    ///
    /// An [`Error`] with `reason` when the next byte is not `byte`.
    fn expect(&mut self, byte: u8, reason: &'static str) -> Result<(), Error> {
        if self.eat(byte) {
            Ok(())
        } else {
            Err(self.error(reason))
        }
    }

    /// Checks that no byte is left.
    ///
    /// # Errors
    ///
    /// An [`Error`] when bytes are left.
    fn end(&self) -> Result<(), Error> {
        if self.peek().is_none() {
            Ok(())
        } else {
            Err(self.error("the end of the line"))
        }
    }

    /// Returns the longest run of name bytes from the current offset, and moves past it.
    fn word(&mut self) -> &'a [u8] {
        let start = self.offset;

        while self.peek().is_some_and(is_name_byte) {
            self.offset = self.offset.saturating_add(1);
        }

        self.bytes.get(start..self.offset).unwrap_or_default()
    }

    /// Reads a name: one or more name bytes.
    ///
    /// # Errors
    ///
    /// An [`Error`] with `reason` when no name byte is next.
    fn name(&mut self, reason: &'static str) -> Result<String, Error> {
        let word = self.word();

        if word.is_empty() {
            return Err(self.error(reason));
        }

        Ok(String::from_utf8_lossy(word).into_owned())
    }

    /// Reads the optional token: a sequence of decimal digits.
    ///
    /// # Errors
    ///
    /// An [`Error`] when the number does not fit in 64 bits.
    fn token(&mut self) -> Result<Option<u64>, Error> {
        let mut token: Option<u64> = None;

        while let Some(digit @ b'0'..=b'9') = self.peek() {
            let value = token
                .unwrap_or(0)
                .checked_mul(10)
                .and_then(|value| value.checked_add(u64::from(digit.saturating_sub(b'0'))))
                .ok_or_else(|| self.error("a token that fits in 64 bits"))?;

            token = Some(value);
            self.offset = self.offset.saturating_add(1);
        }

        Ok(token)
    }

    /// Reads `( "," result )*` up to the end of the line.
    ///
    /// # Errors
    ///
    /// An [`Error`] for a malformed result.
    fn trailing_results(&mut self) -> Result<Tuple, Error> {
        let mut results = Vec::new();

        while self.eat(b',') {
            results.push(self.result(0)?);
        }

        Ok(Tuple(results))
    }

    /// Reads one `variable=value`.
    ///
    /// # Errors
    ///
    /// An [`Error`] for a missing name, a missing `=` or a malformed value.
    fn result(&mut self, depth: usize) -> Result<(String, Value), Error> {
        let name = self.name("a variable name")?;
        self.expect(b'=', "`=` after a variable name")?;

        Ok((name, self.value(depth)?))
    }

    /// Reads one value at the nesting depth `depth`.
    ///
    /// # Errors
    ///
    /// An [`Error`] for a malformed value, or when `depth` is [`MAX_DEPTH`].
    fn value(&mut self, depth: usize) -> Result<Value, Error> {
        if depth >= MAX_DEPTH {
            return Err(self.error("less nesting"));
        }

        let inner = depth.saturating_add(1);

        match self.peek() {
            Some(b'"') => Ok(Value::Const(self.c_string()?)),
            Some(b'{') => Ok(Value::Tuple(self.tuple(inner)?)),
            Some(b'[') => Ok(Value::List(self.list(inner)?)),
            _ => Err(self.error("a value")),
        }
    }

    /// Reads a tuple: `{}` or `{result,...}`.
    ///
    /// # Errors
    ///
    /// An [`Error`] for a malformed element or a missing `}`.
    fn tuple(&mut self, depth: usize) -> Result<Tuple, Error> {
        let mut results = Vec::new();
        self.expect(b'{', "`{`")?;

        if self.eat(b'}') {
            return Ok(Tuple(results));
        }

        loop {
            results.push(self.result(depth)?);

            if !self.eat(b',') {
                break;
            }
        }

        self.expect(b'}', "`,` or `}` in a tuple")?;

        Ok(Tuple(results))
    }

    /// Reads a list: `[]`, `[value,...]` or `[result,...]`. The names are dropped.
    ///
    /// # Errors
    ///
    /// An [`Error`] for a malformed element or a missing `]`.
    fn list(&mut self, depth: usize) -> Result<Vec<Value>, Error> {
        let mut values = Vec::new();
        self.expect(b'[', "`[`")?;

        if self.eat(b']') {
            return Ok(values);
        }

        loop {
            values.push(self.element(depth)?);

            if !self.eat(b',') {
                break;
            }
        }

        self.expect(b']', "`,` or `]` in a list")?;

        Ok(values)
    }

    /// Reads one element of a list: a value, or a result whose name is dropped.
    ///
    /// # Errors
    ///
    /// An [`Error`] for a malformed element.
    fn element(&mut self, depth: usize) -> Result<Value, Error> {
        if self.peek().is_some_and(is_name_byte) {
            return self.result(depth).map(|(_, value)| value);
        }

        self.value(depth)
    }

    /// Reads a C string in double quotes and decodes its escapes.
    ///
    /// GDB writes the escapes `\n`, `\t`, `\"`, `\\` and the others of C, and an octal
    /// escape for other bytes. The decoded bytes that are not UTF-8 become U+FFFD.
    ///
    /// # Errors
    ///
    /// An [`Error`] for a missing quote or an unknown escape.
    fn c_string(&mut self) -> Result<String, Error> {
        let mut bytes = Vec::new();
        self.expect(b'"', "`\"`")?;

        loop {
            match self.next() {
                Some(b'"') => break,
                Some(b'\\') => bytes.push(self.escape()?),
                Some(byte) => bytes.push(byte),
                None => return Err(self.error("the closing `\"` of a string")),
            }
        }

        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Reads the rest of an escape after the backslash and returns its byte.
    ///
    /// # Errors
    ///
    /// An [`Error`] for an unknown escape or an octal value above `\377`.
    fn escape(&mut self) -> Result<u8, Error> {
        let byte = match self.next() {
            Some(b'n') => b'\n',
            Some(b't') => b'\t',
            Some(b'r') => b'\r',
            Some(b'a') => 0x07,
            Some(b'b') => 0x08,
            Some(b'f') => 0x0c,
            Some(b'v') => 0x0b,
            Some(b'e') => 0x1b,
            Some(byte @ (b'"' | b'\\' | b'\'')) => byte,
            Some(digit @ b'0'..=b'7') => return self.octal(digit),
            _ => return Err(self.error("a known escape")),
        };

        Ok(byte)
    }

    /// Reads up to two more octal digits after `first` and returns the byte.
    ///
    /// # Errors
    ///
    /// An [`Error`] when the value is above 255.
    fn octal(&mut self, first: u8) -> Result<u8, Error> {
        let mut value = u32::from(first.saturating_sub(b'0'));

        for _ in 0..2 {
            let Some(digit @ b'0'..=b'7') = self.peek() else {
                break;
            };

            value = value
                .saturating_mul(8)
                .saturating_add(u32::from(digit.saturating_sub(b'0')));
            self.offset = self.offset.saturating_add(1);
        }

        u8::try_from(value).map_err(|_| self.error("an octal escape up to \\377"))
    }
}

impl fmt::Display for Record {
    /// Writes the record as GDB writes it, without the line end. [`parse`] reads the
    /// text back to an equal record.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Result {
                token,
                class,
                results,
            } => {
                write_token(f, *token)?;
                write!(f, "^{}", class.word())?;
                write_trailing(f, results)
            }
            Self::Async {
                token,
                kind,
                class,
                results,
            } => {
                write_token(f, *token)?;
                write!(f, "{}{class}", kind.marker())?;
                write_trailing(f, results)
            }
            Self::Stream { kind, text } => {
                f.write_char(kind.marker())?;
                write_c_string(f, text)
            }
            Self::Prompt => f.write_str("(gdb)"),
        }
    }
}

impl fmt::Display for Value {
    /// Writes the value in the syntax of the output.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Const(text) => write_c_string(f, text),
            Self::Tuple(tuple) => write!(f, "{tuple}"),
            Self::List(values) => {
                f.write_char('[')?;

                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        f.write_char(',')?;
                    }

                    write!(f, "{value}")?;
                }

                f.write_char(']')
            }
        }
    }
}

impl fmt::Display for Tuple {
    /// Writes the tuple in braces.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_char('{')?;

        for (index, (name, value)) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_char(',')?;
            }

            write!(f, "{name}={value}")?;
        }

        f.write_char('}')
    }
}

/// Writes the token, when there is one.
fn write_token(f: &mut fmt::Formatter<'_>, token: Option<u64>) -> fmt::Result {
    match token {
        Some(token) => write!(f, "{token}"),
        None => Ok(()),
    }
}

/// Writes `,name=value` for each result.
fn write_trailing(f: &mut fmt::Formatter<'_>, results: &Tuple) -> fmt::Result {
    for (name, value) in &results.0 {
        write!(f, ",{name}={value}")?;
    }

    Ok(())
}

/// Writes `text` as a C string in double quotes. Control characters become escapes.
fn write_c_string(f: &mut fmt::Formatter<'_>, text: &str) -> fmt::Result {
    f.write_char('"')?;

    for character in text.chars() {
        match character {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            '\n' => f.write_str("\\n")?,
            '\r' => f.write_str("\\r")?,
            '\t' => f.write_str("\\t")?,
            control if control.is_ascii_control() => write!(f, "\\{:03o}", u32::from(control))?,
            other => f.write_char(other)?,
        }
    }

    f.write_char('"')
}

/// Returns `text` as a C string in double quotes, for an argument of a GDB/MI command.
///
/// GDB reads the escapes of [`Record`] output also in its input, thus the same encoding
/// serves both directions.
#[must_use]
pub fn quote(text: &str) -> String {
    Quoted(text).to_string()
}

/// A text that displays as a C string in double quotes.
struct Quoted<'a>(&'a str);

impl fmt::Display for Quoted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_c_string(f, self.0)
    }
}

// The paths are explicit, because the fuzz target includes this file with `#[path]` and
// rustfmt then resolves child modules from the directory of this file.
#[cfg(test)]
#[path = "mi/proptests.rs"]
mod proptests;

#[cfg(test)]
#[path = "mi/tests.rs"]
mod tests;
