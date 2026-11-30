//! Parser for the string form of a Tcl list.
//!
//! Some OpenOCD commands reply with a Tcl list or a Tcl dict. [`parse_list`] splits such a
//! reply into its elements. [`parse_dict`] splits it into pairs of key and value. The
//! parser is not an interpreter: it does no variable substitution, no command substitution
//! and no evaluation.
//!
//! # Nested lists
//!
//! An element is text. If the element is a list, parse the element again. The parser does
//! not build a tree, thus the caller controls the depth.
//!
//! ```
//! use openocd::tcl::parse_list;
//!
//! let outer = parse_list("{a b} {c {d e}}")?;
//! assert_eq!(outer, ["a b", "c {d e}"]);
//!
//! let inner = parse_list(&outer[1])?;
//! assert_eq!(inner, ["c", "d e"]);
//! # Ok::<(), openocd::tcl::ListError>(())
//! ```
//!
//! # Syntax
//!
//! The rules follow Jim Tcl, the interpreter of OpenOCD. They were verified with OpenOCD
//! 0.12.0 (Jim Tcl 0.83).
//!
//! - Whitespace separates the elements: space, tab, line feed, carriage return, vertical
//!   tab and form feed.
//! - `{...}` is a braced element. The content is taken as it is. Braces nest. A backslash
//!   stays in the content, and the byte after it does not count as a brace or a backslash.
//! - `"..."` is a quoted element. Backslash escapes are replaced.
//! - Other text is a bare element. It ends at the next whitespace. Backslash escapes are
//!   replaced. A quote or a brace after the first byte is usual text.
//!
//! # Backslash escapes
//!
//! | Escape | Result |
//! |---|---|
//! | `\a` `\b` `\f` `\n` `\r` `\t` `\v` | The control character, as in C |
//! | `\ooo` | One byte from 1 to 3 octal digits. Only the low 8 bits are used |
//! | `\xhh` | One byte from 1 or 2 hexadecimal digits |
//! | `\uhhhh` | A code point from 1 to 4 hexadecimal digits |
//! | `\u{h}` | A code point from 1 to 6 hexadecimal digits, not above `1fffff` |
//! | `\Uhhhhhhhh` | A code point from 1 to 8 hexadecimal digits |
//! | backslash, line feed | One space. See below |
//! | backslash at the end of the text | The backslash |
//! | backslash, other character | The character. `\x`, `\u` and `\U` without a digit give the letter |
//!
//! In a quoted element, the spaces and tabs after a backslash and a line feed are removed.
//! In a bare element they are not removed, thus they end the element.
//!
//! `\ooo` and `\xhh` give bytes. Adjacent escapes can make one UTF-8 character:
//! `\xC3\xA9` is `é`.
//!
//! # Differences from Jim Tcl
//!
//! Jim Tcl accepts each text as a list. This parser is stricter, because such text shows a
//! reply that is not a list:
//!
//! - An open brace without its close brace is an error. Jim Tcl takes the text to the end.
//! - An open quote without its close quote is an error. Jim Tcl takes the text to the end.
//! - Text directly after a close brace or a close quote is an error. Jim Tcl starts a new
//!   element there.
//! - An element that is not valid UTF-8 after the escapes are replaced is an error. Jim
//!   Tcl keeps the bytes. This includes `\x80`, a surrogate code point and a code point
//!   above `10ffff`.
//!
//! Jim Tcl never writes text of the first three types when it makes a list.
//!
//! # Limits
//!
//! The work is linear in the length of the text. No function calls itself. An element is
//! never longer in bytes than its source text, thus the length of the text bounds the
//! memory.

use std::fmt;

/// The largest value that Jim Tcl accepts in a `\u{...}` escape.
const MAX_BRACED_CODE_POINT: u32 = 0x001f_ffff;

/// A byte that no UTF-8 text contains.
///
/// It stands for a code point that is not a Unicode scalar value. Jim Tcl writes bytes
/// that are not UTF-8 for such a code point, thus the element is invalid in both cases.
const INVALID_UTF8: u8 = 0xff;

/// A failure to parse the string form of a Tcl list or dict.
///
/// Each variant holds a byte offset into the parsed text.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ListError {
    /// A braced element has no close brace.
    UnbalancedBrace {
        /// The offset of the open brace of the element.
        offset: usize,
    },

    /// A quoted element has no close quote.
    UnterminatedQuote {
        /// The offset of the open quote of the element.
        offset: usize,
    },

    /// Text follows directly after a close brace or a close quote.
    TrailingText {
        /// The offset of the first byte after the close brace or the close quote.
        offset: usize,
    },

    /// An element is not valid UTF-8 after the backslash escapes are replaced.
    InvalidUtf8 {
        /// The offset of the first byte of the element.
        offset: usize,
    },

    /// A dict has an odd number of elements, thus the last key has no value.
    MissingValue {
        /// The offset of the first byte of the key that has no value.
        offset: usize,
    },
}

impl ListError {
    /// Returns the byte offset of the problem in the parsed text.
    ///
    /// Each variant documents the position that its offset gives.
    #[must_use]
    pub const fn offset(&self) -> usize {
        match self {
            Self::UnbalancedBrace { offset }
            | Self::UnterminatedQuote { offset }
            | Self::TrailingText { offset }
            | Self::InvalidUtf8 { offset }
            | Self::MissingValue { offset } => *offset,
        }
    }
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnbalancedBrace { offset } => {
                write!(f, "the open brace at byte {offset} has no close brace")
            }
            Self::UnterminatedQuote { offset } => {
                write!(f, "the open quote at byte {offset} has no close quote")
            }
            Self::TrailingText { offset } => {
                write!(
                    f,
                    "text follows a close brace or a close quote at byte {offset}"
                )
            }
            Self::InvalidUtf8 { offset } => {
                write!(f, "the element at byte {offset} is not valid UTF-8")
            }
            Self::MissingValue { offset } => {
                write!(f, "the dict key at byte {offset} has no value")
            }
        }
    }
}

impl std::error::Error for ListError {}

/// Splits the string form of a Tcl list into its elements.
///
/// Text that is empty or that has only whitespace is the empty list. The module
/// documentation gives the syntax.
///
/// # Errors
///
/// - [`ListError::UnbalancedBrace`] when a braced element has no close brace.
/// - [`ListError::UnterminatedQuote`] when a quoted element has no close quote.
/// - [`ListError::TrailingText`] when text follows directly after a close brace or a close
///   quote.
/// - [`ListError::InvalidUtf8`] when the escapes of an element give bytes that are not
///   UTF-8.
///
/// # Examples
///
/// ```
/// use openocd::tcl::parse_list;
///
/// let elements = parse_list(r#"a {b c} "d\te" {}"#)?;
/// assert_eq!(elements, ["a", "b c", "d\te", ""]);
/// # Ok::<(), openocd::tcl::ListError>(())
/// ```
pub fn parse_list(text: &str) -> Result<Vec<String>, ListError> {
    let elements = split(text)?;

    Ok(elements.into_iter().map(|element| element.text).collect())
}

/// Splits the string form of a Tcl dict into pairs of key and value.
///
/// A dict is a list with an even number of elements: key, value, key, value. The pairs
/// keep the order of the text. A key that occurs again stays as one more pair. Tcl uses
/// the last value of such a key, thus the caller must select the last pair.
///
/// # Errors
///
/// - [`ListError::MissingValue`] when the number of elements is odd.
/// - Each error of [`parse_list`].
///
/// # Examples
///
/// ```
/// use openocd::tcl::parse_dict;
///
/// let pairs = parse_dict("name stm32f1x.flash size {1 kB}")?;
/// assert_eq!(pairs.len(), 2);
/// assert_eq!(pairs[1], ("size".to_owned(), "1 kB".to_owned()));
/// # Ok::<(), openocd::tcl::ListError>(())
/// ```
pub fn parse_dict(text: &str) -> Result<Vec<(String, String)>, ListError> {
    let mut elements = split(text)?.into_iter();
    let mut pairs = Vec::with_capacity(elements.len() / 2);

    while let Some(key) = elements.next() {
        let Some(value) = elements.next() else {
            return Err(ListError::MissingValue { offset: key.offset });
        };

        pairs.push((key.text, value.text));
    }

    Ok(pairs)
}

/// Reads the first element of `text` and returns it with the text after it.
///
/// The element must start at the first byte. The rest starts with the whitespace after
/// the element, or is empty. This reads one Tcl word at the start of a text whose rest is
/// not a list.
///
/// Returns `None` when `text` is empty, starts with whitespace, or has an element that
/// [`parse_list`] refuses.
pub(crate) fn split_first(text: &str) -> Option<(String, &str)> {
    let mut cursor = Cursor::new(text.as_bytes());

    let content = match cursor.peek()? {
        byte if is_space(byte) => return None,
        b'{' => braced(&mut cursor).ok()?,
        b'"' => quoted(&mut cursor).ok()?,
        _ => bare(&mut cursor),
    };
    let element = String::from_utf8(content).ok()?;

    // The element ends at whitespace, which is ASCII, or at the end. Both are a char boundary.
    let rest = text.get(cursor.offset..)?;

    Some((element, rest))
}

/// One element of a list, with its position in the source text.
#[derive(Debug)]
struct Element {
    /// The byte offset of the first byte of the element. For a braced or quoted element
    /// this is the open brace or the open quote.
    offset: usize,
    /// The content of the element, with braces and quotes removed and escapes replaced.
    text: String,
}

/// Splits `text` into elements and records where each element starts.
///
/// # Errors
///
/// See [`parse_list`].
fn split(text: &str) -> Result<Vec<Element>, ListError> {
    let mut cursor = Cursor::new(text.as_bytes());
    let mut elements = Vec::new();

    loop {
        cursor.skip_while(is_space);

        let offset = cursor.offset;
        let content = match cursor.peek() {
            None => break,
            Some(b'{') => braced(&mut cursor)?,
            Some(b'"') => quoted(&mut cursor)?,
            Some(_) => bare(&mut cursor),
        };
        let text = String::from_utf8(content).map_err(|_| ListError::InvalidUtf8 { offset })?;

        elements.push(Element { offset, text });
    }

    Ok(elements)
}

/// Reads a braced element. The cursor is on the open brace.
///
/// Returns the bytes between the open brace and its close brace without changes.
///
/// # Errors
///
/// - [`ListError::UnbalancedBrace`] when the text ends before the close brace.
/// - [`ListError::TrailingText`] when the close brace is not the end of the element.
fn braced(cursor: &mut Cursor<'_>) -> Result<Vec<u8>, ListError> {
    let open = cursor.offset;
    let mut content = Vec::new();
    let mut nested: usize = 0;

    cursor.advance();

    loop {
        let Some(byte) = cursor.take() else {
            return Err(ListError::UnbalancedBrace { offset: open });
        };

        match byte {
            b'}' if nested == 0 => break,
            b'}' => nested = nested.saturating_sub(1),
            b'{' => nested = nested.saturating_add(1),
            _ => {}
        }

        content.push(byte);

        // The byte after a backslash is content and never a brace or a second backslash.
        if byte == b'\\' {
            content.extend(cursor.take());
        }
    }

    end_of_element(cursor)?;

    Ok(content)
}

/// Reads a quoted element. The cursor is on the open quote.
///
/// Returns the bytes between the quotes with the escapes replaced.
///
/// # Errors
///
/// - [`ListError::UnterminatedQuote`] when the text ends before the close quote.
/// - [`ListError::TrailingText`] when the close quote is not the end of the element.
fn quoted(cursor: &mut Cursor<'_>) -> Result<Vec<u8>, ListError> {
    let open = cursor.offset;
    let mut content = Vec::new();

    cursor.advance();

    loop {
        match cursor.peek() {
            None => return Err(ListError::UnterminatedQuote { offset: open }),
            Some(b'"') => break,
            Some(b'\\') => quoted_escape(cursor, &mut content),
            Some(byte) => {
                content.push(byte);
                cursor.advance();
            }
        }
    }

    cursor.advance();
    end_of_element(cursor)?;

    Ok(content)
}

/// Replaces one escape in a quoted element. The cursor is on the backslash.
///
/// After a backslash and a line feed, a quoted element also drops the spaces and tabs
/// that follow.
fn quoted_escape(cursor: &mut Cursor<'_>, content: &mut Vec<u8>) {
    let line_feed = cursor.peek_second() == Some(b'\n');

    escape(cursor, content);

    if line_feed {
        cursor.skip_while(is_blank);
    }
}

/// Reads a bare element. The cursor is on its first byte, which is not whitespace.
///
/// Returns the bytes up to the next whitespace with the escapes replaced. Whitespace
/// after a backslash is part of the element.
fn bare(cursor: &mut Cursor<'_>) -> Vec<u8> {
    let mut content = Vec::new();

    while let Some(byte) = cursor.peek() {
        if is_space(byte) {
            break;
        }

        if byte == b'\\' {
            escape(cursor, &mut content);
        } else {
            content.push(byte);
            cursor.advance();
        }
    }

    content
}

/// Makes sure that an element ends after its close brace or close quote.
///
/// # Errors
///
/// [`ListError::TrailingText`] when the next byte is not whitespace.
fn end_of_element(cursor: &Cursor<'_>) -> Result<(), ListError> {
    match cursor.peek() {
        Some(byte) if !is_space(byte) => Err(ListError::TrailingText {
            offset: cursor.offset,
        }),
        _ => Ok(()),
    }
}

/// Replaces one backslash escape. The cursor is on the backslash.
///
/// Appends the result to `out` and moves the cursor past the escape. A backslash at the
/// end of the text stays a backslash.
fn escape(cursor: &mut Cursor<'_>, out: &mut Vec<u8>) {
    cursor.advance();

    let Some(byte) = cursor.peek() else {
        out.push(b'\\');
        return;
    };

    // An octal escape has no letter. The digits start directly after the backslash.
    if let Some(value) = cursor.digits(8, 3) {
        out.push(low_byte(value));
        return;
    }

    cursor.advance();

    match byte {
        b'x' => out.push(cursor.digits(16, 2).map_or(b'x', low_byte)),
        b'u' => {
            let value = braced_code_point(cursor).or_else(|| cursor.digits(16, 4));
            push_code_point(value, b'u', out);
        }
        b'U' => push_code_point(cursor.digits(16, 8), b'U', out),
        _ => out.push(simple_escape(byte)),
    }
}

/// Returns the byte that a one-character escape stands for.
///
/// A character without a special meaning stands for itself.
const fn simple_escape(byte: u8) -> u8 {
    match byte {
        b'a' => 0x07,
        b'b' => 0x08,
        b'f' => 0x0c,
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        b'v' => 0x0b,
        b'\n' => b' ',
        other => other,
    }
}

/// Reads the `{h}` part of a `\u{h}` escape. The cursor is after the `u`.
///
/// Returns `None` and does not move the cursor when the text is not an open brace, 1 to 6
/// hexadecimal digits and a close brace, or when the value is above
/// [`MAX_BRACED_CODE_POINT`].
fn braced_code_point(cursor: &mut Cursor<'_>) -> Option<u32> {
    let mut ahead = *cursor;

    if ahead.take() != Some(b'{') {
        return None;
    }

    let value = ahead.digits(16, 6)?;

    if ahead.take() != Some(b'}') || value > MAX_BRACED_CODE_POINT {
        return None;
    }

    *cursor = ahead;

    Some(value)
}

/// Appends the UTF-8 form of the code point `value` to `out`.
///
/// `None` means that the escape had no digits. Then the result is `letter`, the letter of
/// the escape. A value that is not a Unicode scalar value gives [`INVALID_UTF8`].
fn push_code_point(value: Option<u32>, letter: u8, out: &mut Vec<u8>) {
    let Some(value) = value else {
        out.push(letter);
        return;
    };

    match char::from_u32(value) {
        Some(character) => out.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes()),
        None => out.push(INVALID_UTF8),
    }
}

/// Returns the low 8 bits of `value`. Jim Tcl drops the high bits of an octal escape.
const fn low_byte(value: u32) -> u8 {
    let [low, ..] = value.to_le_bytes();

    low
}

/// Returns `true` for a byte that separates list elements.
const fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// Returns `true` for a space or a tab.
const fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t')
}

/// A read position in the bytes of the source text.
#[derive(Debug, Clone, Copy)]
struct Cursor<'a> {
    /// The source text.
    bytes: &'a [u8],
    /// The index of the next byte. Never larger than the length of `bytes`.
    offset: usize,
}

impl<'a> Cursor<'a> {
    /// Makes a cursor at the start of `bytes`.
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    /// Returns the next byte and does not move. Returns `None` at the end of the text.
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.offset).copied()
    }

    /// Returns the byte after the next byte and does not move.
    fn peek_second(&self) -> Option<u8> {
        let index = self.offset.checked_add(1)?;

        self.bytes.get(index).copied()
    }

    /// Moves past the next byte. Does nothing at the end of the text.
    fn advance(&mut self) {
        if self.offset < self.bytes.len() {
            self.offset = self.offset.saturating_add(1);
        }
    }

    /// Returns the next byte and moves past it. Returns `None` at the end of the text.
    fn take(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.advance();

        Some(byte)
    }

    /// Moves past all next bytes for which `matches` returns `true`.
    fn skip_while(&mut self, matches: impl Fn(u8) -> bool) {
        while self.peek().is_some_and(&matches) {
            self.advance();
        }
    }

    /// Reads up to `limit` digits of the base `radix` and returns their value.
    ///
    /// Returns `None` and does not move when the next byte is not a digit. The value fits:
    /// the callers read at most 8 hexadecimal digits.
    fn digits(&mut self, radix: u32, limit: usize) -> Option<u32> {
        let mut value: Option<u32> = None;

        for _ in 0..limit {
            let Some(digit) = self
                .peek()
                .and_then(|byte| char::from(byte).to_digit(radix))
            else {
                break;
            };

            let shifted = value.unwrap_or(0).saturating_mul(radix);
            value = Some(shifted.saturating_add(digit));
            self.advance();
        }

        value
    }
}

#[cfg(test)]
mod proptests;

#[cfg(test)]
mod tests {
    use super::*;

    /// List text that Jim Tcl made, with the elements that `lindex` reports for it.
    ///
    /// Captured from OpenOCD 0.12.0 with the dummy adapter. The comment above each entry
    /// is the command that made the text.
    const JIM_LISTS: &[(&str, &[&str])] = &[
        // list
        ("", &[]),
        // list a b c
        ("a b c", &["a", "b", "c"]),
        // list a {b c} {d "e}
        ("a {b c} {d \"e}", &["a", "b c", "d \"e"]),
        // list {} a {}
        ("{} a {}", &["", "a", ""]),
        // list {}
        ("{}", &[""]),
        // list " " "\t" "\n"
        ("{ } {\t} {\n}", &[" ", "\t", "\n"]),
        // list "a b" "c\td" "e\nf"
        ("{a b} {c\td} {e\nf}", &["a b", "c\td", "e\nf"]),
        // list "a\\b" "a\\" "\\"
        ("{a\\b} a\\\\ \\\\", &["a\\b", "a\\", "\\"]),
        // list "{" "}" "a{b" "a}b" "{a" "a}"
        (
            "\\{ \\} a\\{b a\\}b \\{a a\\}",
            &["{", "}", "a{b", "a}b", "{a", "a}"],
        ),
        // list "{a}" "{a b}" "}{" "{a} b"
        (
            "{{a}} {{a b}} \\}\\{ {{a} b}",
            &["{a}", "{a b}", "}{", "{a} b"],
        ),
        // list "a b{" "a b}" "a {b" "} {"
        (
            "a\\ b\\{ a\\ b\\} a\\ \\{b \\}\\ \\{",
            &["a b{", "a b}", "a {b", "} {"],
        ),
        // list "\"" "\"a" "a\"b" "a\"" "\"a b\""
        (
            "{\"} {\"a} {a\"b} {a\"} {\"a b\"}",
            &["\"", "\"a", "a\"b", "a\"", "\"a b\""],
        ),
        // list "\$x" "\[y\]" ";" "#a" "a#" "~"
        (
            "{$x} {[y]} {;} #a a# ~",
            &["$x", "[y]", ";", "#a", "a#", "~"],
        ),
        // list "#" "# a" a "#b"
        ("{#} {# a} a #b", &["#", "# a", "a", "#b"]),
        // list "a\\ b" "a\\{b c" "\\{" "\\}"
        (
            "{a\\ b} {a\\{b c} {\\{} {\\}}",
            &["a\\ b", "a\\{b c", "\\{", "\\}"],
        ),
        // list "a\\nb" "a\\x41" "\\u0041"
        (
            "{a\\nb} {a\\x41} {\\u0041}",
            &["a\\nb", "a\\x41", "\\u0041"],
        ),
        // list "\x01" "\x7f" "a\x0bb" "a\x0cb" "a\rb"
        (
            "\u{1} \u{7f} {a\u{b}b} {a\u{c}b} {a\rb}",
            &["\u{1}", "\u{7f}", "a\u{b}b", "a\u{c}b", "a\rb"],
        ),
        // list é "ü ö" € "日本 語" 😀
        (
            "é {ü ö} € {日本 語} 😀",
            &["é", "ü ö", "€", "日本 語", "😀"],
        ),
        // list "{\n" "a\t{" "}\r" "a b\\" "{é"
        (
            "\\{\\n a\\t\\{ \\}\\r a\\ b\\\\ \\{é",
            &["{\n", "a\t{", "}\r", "a b\\", "{é"],
        ),
        // list "a\n\\" "\x0b{" "\x0c}" "\x01 {" "a\\\nb"
        (
            "a\\n\\\\ \\v\\{ \\f\\} \u{1}\\ \\{ a\\\\\\nb",
            &["a\n\\", "\u{b}{", "\u{c}}", "\u{1} {", "a\\\nb"],
        ),
        // list "\\\n" "{ \\" "a}\n{b"
        (
            "\\\\\\n \\{\\ \\\\ a\\}\\n\\{b",
            &["\\\n", "{ \\", "a}\n{b"],
        ),
        // list "\"a b" "\"{" "a \"}"
        ("{\"a b} \\\"\\{ a\\ \\\"\\}", &["\"a b", "\"{", "a \"}"]),
        // list [list a b] [list c [list d e]] [list]
        ("{a b} {c {d e}} {}", &["a b", "c {d e}", ""]),
        // list [list a [list b [list c [list d "e f"]]]]
        ("{a {b {c {d {e f}}}}}", &["a {b {c {d {e f}}}}"]),
        // list [list {} {}] [list {a b} {}] [list [list]]
        ("{{} {}} {{a b} {}} {{}}", &["{} {}", "{a b} {}", "{}"]),
        // list [list "{" "a b"] [list "\\" "a b"] [list "\""]
        (
            "{\\{ {a b}} {\\\\ {a b}} {{\"}}",
            &["\\{ {a b}", "\\\\ {a b}", "{\"}"],
        ),
        // list [list "{\n" a] "x y"
        ("{\\{\\n a} {x y}", &["\\{\\n a", "x y"]),
        // list -1 0x10 3.14 1e-3 0xdeadbeef
        (
            "-1 0x10 3.14 1e-3 0xdeadbeef",
            &["-1", "0x10", "3.14", "1e-3", "0xdeadbeef"],
        ),
        // dict create k v k2 {v 2}
        ("k v k2 {v 2}", &["k", "v", "k2", "v 2"]),
        // dict create a [dict create b [dict create c d]] {e f} [list 1 2 3]
        (
            "a {b {c d}} {e f} {1 2 3}",
            &["a", "b {c d}", "e f", "1 2 3"],
        ),
        // dict create {} empty key {}
        ("{} empty key {}", &["", "empty", "key", ""]),
        // dict create "a b" "{" "\\" "\""
        ("{a b} \\{ \\\\ {\"}", &["a b", "{", "\\", "\""]),
        // list [dict create k v] [dict create k {v 2}]
        ("{k v} {k {v 2}}", &["k v", "k {v 2}"]),
        // linsert {a b} 1 {x y} "{"
        ("a {x y} \\{ b", &["a", "x y", "{", "b"]),
        // split "a,b c,,d" ,
        ("a {b c} {} d", &["a", "b c", "", "d"]),
        // split "a{b}c" ""
        ("a \\{ b \\} c", &["a", "{", "b", "}", "c"]),
        // lmap x {1 2 3} {list $x "$x $x"}
        (
            "{1 {1 1}} {2 {2 2}} {3 {3 3}}",
            &["1 {1 1}", "2 {2 2}", "3 {3 3}"],
        ),
        // string repeat "a " 3
        ("a a a ", &["a", "a", "a"]),
        // jtag names (the first 3 of 21 elements)
        (
            "auto0.tap auto1.tap auto2.tap",
            &["auto0.tap", "auto1.tap", "auto2.tap"],
        ),
        // lrange [lsort [info commands ta*]] 0 9
        (
            "tailcall target {target create} {target current} {target init} {target names} \
             {target smp} {target types} targets",
            &[
                "tailcall",
                "target",
                "target create",
                "target current",
                "target init",
                "target names",
                "target smp",
                "target types",
                "targets",
            ],
        ),
        // info args ocd_process_reset
        (" MODE ", &["MODE"]),
        // info body init_reset
        (
            "\n\tif {[using_jtag]} {\n\t\tjtag arp_init-reset\n\t}\n",
            &["if", "[using_jtag]", "\n\t\tjtag arp_init-reset\n\t"],
        ),
    ];

    /// Text that Jim Tcl accepts as a list, with the elements that `lindex` reports.
    ///
    /// Jim Tcl does not write text in these forms, but it reads them. Verified with
    /// OpenOCD 0.12.0. Some entries join elements from more than one probe. Each entry is
    /// valid UTF-8 after the escapes are replaced.
    const JIM_READS: &[(&str, &[&str])] = &[
        ("  \t\n\r\u{b}\u{c} ", &[]),
        ("a\u{b}b\u{c}c\rd\te\nf", &["a", "b", "c", "d", "e", "f"]),
        ("a\u{a0}b a\u{2003}b", &["a\u{a0}b", "a\u{2003}b"]),
        (" a {b c} \"d e\" ", &["a", "b c", "d e"]),
        ("{a \\{ b} {a \\} b}", &["a \\{ b", "a \\} b"]),
        ("{a \\\\} b", &["a \\\\", "b"]),
        ("{a\\\\\\} b}", &["a\\\\\\} b"]),
        ("{a\\\nb} {\n a\n}", &["a\\\nb", "\n a\n"]),
        ("a} a{b a\"b", &["a}", "a{b", "a\"b"]),
        ("a{b c}d a\"b c\"d", &["a{b", "c}d", "a\"b", "c\"d"]),
        ("{} \"\" { } \" \"", &["", "", " ", " "]),
        (
            "\"a {b\" \"a } b\" {a \"b} c",
            &["a {b", "a } b", "a \"b", "c"],
        ),
        ("\"{a} {b}\" {\"a\" \"b\"}", &["{a} {b}", "\"a\" \"b\""]),
        ("\"a\nb\" \"a\\\\\" b", &["a\nb", "a\\", "b"]),
        (
            "$a [b] a;b #c \"$a [b]\"",
            &["$a", "[b]", "a;b", "#c", "$a [b]"],
        ),
        ("\\a\\b\\f\\n\\r\\t\\v", &["\u{7}\u{8}\u{c}\n\r\t\u{b}"]),
        (
            "\\\\ \\\" \\{ \\} \\[ \\] \\$ a\\ b",
            &["\\", "\"", "{", "}", "[", "]", "$", "a b"],
        ),
        (
            "\\{a b\\} a\\\\b a\\\\ b",
            &["{a", "b}", "a\\b", "a\\", "b"],
        ),
        (
            "\\q \\z \\- \\; \\# \\e \\c",
            &["q", "z", "-", ";", "#", "e", "c"],
        ),
        (
            "\\N \\A \\B \\F \\T \\X41",
            &["N", "A", "B", "F", "T", "X41"],
        ),
        ("\\é é", &["é", "é"]),
        (
            "\\101 \\1011 \\7 \\78 \\0 \\8 \\18 \\08",
            &["A", "A1", "\u{7}", "\u{7}8", "\0", "8", "\u{1}8", "\08"],
        ),
        (
            "\\1 \\12 \\123 \\1234 \\19 \\129",
            &["\u{1}", "\n", "S", "S4", "\u{1}9", "\n9"],
        ),
        ("\\400 \\0101", &["\0", "\u{8}1"]),
        (
            "\\x41 \\x4 \\x414 \\x \\xg \\x4g a\\x a\\x0",
            &["A", "\u{4}", "A4", "x", "xg", "\u{4}g", "ax", "a\0"],
        ),
        ("\\xC3\\xA9 \\x{41}", &["é", "x{41}"]),
        (
            "\\u0041 \\u41 \\u00e9 \\u20ac \\u \\ug \\u00411 a\\u",
            &["A", "A", "é", "€", "u", "ug", "A1", "au"],
        ),
        (
            "\\u004g \\u4 \\uabcd \\uABCD \\uD7FF \\ue000 \\u0000",
            &[
                "\u{4}g", "\u{4}", "\u{abcd}", "\u{abcd}", "\u{d7ff}", "\u{e000}", "\0",
            ],
        ),
        (
            "\\u{41} \\u{1f600} \\u{41}1 \\u{000041} \\u{10ffff} \\u{41}{b}",
            &["A", "😀", "A1", "A", "\u{10ffff}", "A{b}"],
        ),
        (
            "\\u{41 \\u{} \\u{g} \\u{1234567} \\u{ 41} \\u{00000041} \\u{200000}",
            &[
                "u{41",
                "u{}",
                "u{g}",
                "u{1234567}",
                "u{",
                "41}",
                "u{00000041}",
                "u{200000}",
            ],
        ),
        (
            "\\U0001f600 \\U41 \\U \\Ug \\U0010ffff \\U10FFFF \\U0010FFFFf \\U{41}",
            &[
                "😀",
                "A",
                "U",
                "Ug",
                "\u{10ffff}",
                "\u{10ffff}",
                "\u{10ffff}f",
                "U{41}",
            ],
        ),
        ("\\x41\\x42 \\101\\102 \\u0041\\u0042", &["AB", "AB", "AB"]),
        ("\"a\\x41\\n\\u00e9\\101b\"", &["aA\n\u{e9}Ab"]),
        ("a\\\n   b", &["a ", "b"]),
        ("a\\\n\t b c", &["a ", "b", "c"]),
        ("\\\n", &[" "]),
        ("a \\\n b", &["a", " ", "b"]),
        ("a\\\n", &["a "]),
        ("a\\\n\\\nb", &["a  b"]),
        ("a\\\r\nb", &["a\r", "b"]),
        ("\"a\\\n   b\"", &["a b"]),
        ("\"a\\\n \t \tb\" \"a\\\n\tb\"", &["a b", "a b"]),
        ("\"a\\\n\n b\"", &["a \n b"]),
        ("\"a\\\n\u{b}b\"", &["a \u{b}b"]),
        ("\"a\\\r\nb\"", &["a\r\nb"]),
        ("\"a\\\n\" \"a\\\n  \" b", &["a ", "a ", "b"]),
        ("\"a\\\n \\\n b\"", &["a  b"]),
        ("\"\\\n\" \"\\ a\"", &[" ", " a"]),
        ("a\\", &["a\\"]),
        ("a\tb\n\nc", &["a", "b", "c"]),
    ];

    /// Makes sure that `parse_list` gives the expected elements for each entry.
    fn assert_lists(lists: &[(&str, &[&str])]) {
        for (text, expected) in lists {
            let elements = parse_list(text).unwrap_or_else(|error| panic!("{text:?}: {error}"));

            assert_eq!(&elements, expected, "{text:?}");
        }
    }

    /// The parser gives the same elements as Jim Tcl for lists that Jim Tcl made.
    #[test]
    fn agrees_with_jim_on_lists_that_jim_writes() {
        assert_lists(JIM_LISTS);
    }

    /// `split_first` reads the first element of a list that Jim Tcl made, and the rest is
    /// the list of the other elements.
    #[test]
    fn split_first_reads_one_element() {
        for (text, expected) in JIM_LISTS {
            // `split_first` refuses leading whitespace, which some command output has.
            if text.starts_with(|character: char| character.is_ascii_whitespace()) {
                continue;
            }

            let Some((first, others)) = expected.split_first() else {
                continue;
            };

            let (element, rest) = split_first(text).unwrap_or_else(|| panic!("{text:?}"));

            assert_eq!(&element, first, "{text:?}");
            assert!(
                rest.is_empty()
                    || rest.starts_with(|character: char| character.is_ascii_whitespace()),
                "{text:?}"
            );
            assert_eq!(parse_list(rest).unwrap(), *others, "{text:?}");
        }
    }

    /// `split_first` reads an element before a text with characters outside ASCII.
    #[test]
    fn split_first_keeps_text_outside_ascii() {
        let (element, rest) = split_first("{OpenOCD -4} Größe ✓ 端").unwrap();

        assert_eq!(element, "OpenOCD -4");
        assert_eq!(rest, " Größe ✓ 端");
    }

    /// `split_first` refuses an empty text, leading whitespace and a broken element.
    #[test]
    fn split_first_refuses_bad_starts() {
        for text in ["", " a", "\ta", "{a b", "{a}b c", "\"a\"b c", "\"a"] {
            assert_eq!(split_first(text), None, "{text:?}");
        }

        assert_eq!(split_first("{a b}  c"), Some(("a b".to_owned(), "  c")));
        assert_eq!(split_first("a\\ b c"), Some(("a b".to_owned(), " c")));
        assert_eq!(split_first("{}"), Some((String::new(), "")));
    }

    /// The parser gives the same elements as Jim Tcl for separators, braces, quotes and
    /// each escape.
    #[test]
    fn agrees_with_jim_on_lists_that_jim_reads() {
        assert_lists(JIM_READS);
    }

    /// Empty text and text with only whitespace are the empty list.
    #[test]
    fn empty_text_is_the_empty_list() {
        assert_eq!(parse_list("").unwrap(), Vec::<String>::new());
        assert_eq!(parse_list(" \t\r\n").unwrap(), Vec::<String>::new());
    }

    /// Empty braces and empty quotes give an empty element, not a missing element.
    #[test]
    fn empty_elements_are_kept() {
        assert_eq!(parse_list("{} \"\" a {}").unwrap(), ["", "", "a", ""]);
    }

    /// An element that is a list parses again, one level for each call.
    #[test]
    fn nested_elements_parse_again() {
        let outer = parse_list("{a {b {c d}}} {\\{ {a b}}").unwrap();
        assert_eq!(outer, ["a {b {c d}}", "\\{ {a b}"]);

        let middle = parse_list(&outer[0]).unwrap();
        assert_eq!(middle, ["a", "b {c d}"]);
        assert_eq!(parse_list(&middle[1]).unwrap(), ["b", "c d"]);

        assert_eq!(parse_list(&outer[1]).unwrap(), ["{", "a b"]);
    }

    /// Jim Tcl reads `{a` as the element `a`. The parser reports the open brace.
    #[test]
    fn rejects_unbalanced_brace_that_jim_accepts() {
        for (text, offset) in [
            ("{a", 0),
            ("a {b {c}", 2),
            ("{a\\}", 0),
            ("{a\\", 0),
            ("  {", 2),
            ("{{a b}", 0),
        ] {
            assert_eq!(
                parse_list(text),
                Err(ListError::UnbalancedBrace { offset }),
                "{text:?}"
            );
        }
    }

    /// Jim Tcl reads `"a` as the element `a`. The parser reports the open quote.
    #[test]
    fn rejects_unterminated_quote_that_jim_accepts() {
        for (text, offset) in [("\"a", 0), ("a \"b c", 2), ("\"a\\\"", 0), ("\"a\\", 0)] {
            assert_eq!(
                parse_list(text),
                Err(ListError::UnterminatedQuote { offset }),
                "{text:?}"
            );
        }
    }

    /// Jim Tcl reads `{a}b` as the elements `a` and `b`. The parser reports the `b`.
    #[test]
    fn rejects_text_after_close_that_jim_accepts() {
        for (text, offset) in [
            ("{a}b", 3),
            ("\"a\"b", 3),
            ("{a}{b}", 3),
            ("\"a\"\"b\"", 3),
            ("{a}\"b\"", 3),
            ("x {a b}}", 7),
            ("{a};b", 3),
            ("{a}\\\n b", 3),
            ("é \"a\"}", 6),
        ] {
            assert_eq!(
                parse_list(text),
                Err(ListError::TrailingText { offset }),
                "{text:?}"
            );
        }
    }

    /// Jim Tcl keeps bytes that are not UTF-8. The parser reports the start of the element.
    #[test]
    fn rejects_escapes_that_give_invalid_utf8() {
        for (text, offset) in [
            ("\\x80", 0),
            ("a \\xff", 2),
            ("\\377", 0),
            ("a b\\xC3", 2),
            ("\"\\xA9\"", 0),
            ("\\ud800", 0),
            ("\\ud83d\\ude00", 0),
            ("\\u{d800}", 0),
            ("\\u{110000}", 0),
            ("\\u{1fffff}", 0),
            ("\\U00110000", 0),
            ("x \\U123456789", 2),
            ("\\Uffffffff", 0),
        ] {
            assert_eq!(
                parse_list(text),
                Err(ListError::InvalidUtf8 { offset }),
                "{text:?}"
            );
        }
    }

    /// Bytes in braces are not escapes, thus `\x80` in braces stays text.
    #[test]
    fn braces_keep_escapes_as_text() {
        assert_eq!(parse_list("{\\x80 \\ud800}").unwrap(), ["\\x80 \\ud800"]);
    }

    /// A dict gives its pairs in the order of the text.
    #[test]
    fn dict_keeps_the_order() {
        let pairs = parse_dict("name stm32f1x.flash base 0x08000000 {bus width} {}").unwrap();

        assert_eq!(
            pairs,
            [
                ("name".to_owned(), "stm32f1x.flash".to_owned()),
                ("base".to_owned(), "0x08000000".to_owned()),
                ("bus width".to_owned(), String::new()),
            ]
        );
    }

    /// The empty dict has no pairs.
    #[test]
    fn empty_dict() {
        assert_eq!(parse_dict(" ").unwrap(), []);
    }

    /// A key that occurs two times gives two pairs. `dict get {a 1 a 2} a` is `2` in Jim
    /// Tcl, which is the last pair.
    #[test]
    fn dict_keeps_duplicate_keys() {
        let pairs = parse_dict("a 1 a 2").unwrap();

        assert_eq!(
            pairs,
            [
                ("a".to_owned(), "1".to_owned()),
                ("a".to_owned(), "2".to_owned()),
            ]
        );
    }

    /// A nested dict is a value that parses again.
    #[test]
    fn nested_dict_parses_again() {
        let pairs = parse_dict("a {b {c d}} {e f} {1 2 3}").unwrap();
        assert_eq!(pairs[0].0, "a");
        assert_eq!(pairs[1], ("e f".to_owned(), "1 2 3".to_owned()));

        let inner = parse_dict(&pairs[0].1).unwrap();
        assert_eq!(inner, [("b".to_owned(), "c d".to_owned())]);
    }

    /// An odd number of elements reports the key that has no value. Jim Tcl replies
    /// `missing value to go with key` to `dict size {a 1 b}`.
    #[test]
    fn dict_rejects_odd_number_of_elements() {
        assert_eq!(
            parse_dict("a 1 b"),
            Err(ListError::MissingValue { offset: 4 })
        );
        assert_eq!(
            parse_dict("{a b}"),
            Err(ListError::MissingValue { offset: 0 })
        );
    }

    /// A dict reports the errors of the list in it.
    #[test]
    fn dict_reports_list_errors() {
        assert_eq!(
            parse_dict("a {b"),
            Err(ListError::UnbalancedBrace { offset: 2 })
        );
    }

    /// Each error names its offset in the message and returns it from `offset`.
    #[test]
    fn errors_show_the_offset() {
        assert_eq!(ListError::MissingValue { offset: 7 }.offset(), 7);

        for (error, message) in [
            (
                ListError::UnbalancedBrace { offset: 1 },
                "the open brace at byte 1 has no close brace",
            ),
            (
                ListError::UnterminatedQuote { offset: 2 },
                "the open quote at byte 2 has no close quote",
            ),
            (
                ListError::TrailingText { offset: 3 },
                "text follows a close brace or a close quote at byte 3",
            ),
            (
                ListError::InvalidUtf8 { offset: 4 },
                "the element at byte 4 is not valid UTF-8",
            ),
            (
                ListError::MissingValue { offset: 5 },
                "the dict key at byte 5 has no value",
            ),
        ] {
            assert_eq!(error.to_string(), message);
        }
    }

    /// A list error converts to the error type of the client and stays its source.
    #[test]
    fn converts_to_the_client_error() {
        use std::error::Error as _;

        let error = crate::tcl::Error::from(ListError::TrailingText { offset: 3 });

        assert!(matches!(
            error,
            crate::tcl::Error::InvalidList(ListError::TrailingText { offset: 3 })
        ));
        assert!(error.source().is_some(), "the list error is the source");
        assert!(error.to_string().contains("byte 3"), "{error}");
    }

    /// Characters that have a meaning in the list syntax, plus one character of 2 bytes.
    const ALPHABET: [&str; 12] = [
        "{", "}", "\"", "\\", " ", "\n", "a", "x", "u", "0", "8", "é",
    ];

    /// Returns each text of exactly `length` parts of [`ALPHABET`].
    fn texts(length: usize) -> Vec<String> {
        let mut texts = vec![String::new()];

        for _ in 0..length {
            texts = texts
                .iter()
                .flat_map(|prefix| ALPHABET.iter().map(move |part| format!("{prefix}{part}")))
                .collect();
        }

        texts
    }

    /// The parser returns for each short text, and no element is longer than the text.
    #[test]
    fn never_panics_and_never_grows() {
        for text in (0..=5).flat_map(texts) {
            let total: usize = match parse_list(&text) {
                Ok(elements) => elements.iter().map(String::len).sum(),
                Err(error) => {
                    assert!(error.offset() < text.len(), "{text:?}: {error}");
                    0
                }
            };

            assert!(total <= text.len(), "{text:?}");

            if let Ok(pairs) = parse_dict(&text) {
                assert!(pairs.len() <= text.len(), "{text:?}");
            }
        }
    }

    /// The work stays linear for deep nesting and for long runs of special characters.
    #[test]
    fn long_text_does_not_overflow_the_stack() {
        let depth = 200_000;
        let nested = format!("{}{}", "{".repeat(depth), "}".repeat(depth));
        let elements = parse_list(&nested).unwrap();
        assert_eq!(elements[0].len(), 2 * (depth - 1));

        assert_eq!(
            parse_list(&"{".repeat(depth)),
            Err(ListError::UnbalancedBrace { offset: 0 })
        );
        assert_eq!(parse_list(&"\\".repeat(depth)).unwrap().len(), 1);
        assert_eq!(parse_list(&"{} ".repeat(depth)).unwrap().len(), depth);
    }
}
