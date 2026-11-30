//! Quoting of caller text for a Tcl command.
//!
//! A target name, a register name or a file path comes from the caller and goes into a
//! Tcl command. Without quoting, text such as `x; shutdown` would run a second command.
//! All typed commands use [`word`] for such text, or [`list`] when the text is an element
//! of a Tcl list. Numbers do not need quoting: this crate formats them.
//!
//! # The rule
//!
//! [`word`] makes one double-quoted Tcl word:
//!
//! - It puts a backslash before `\`, `"`, `$`, `[`, `]`, `{` and `}`.
//! - It writes each ASCII control character as `\xhh`. This includes the line feed.
//! - It keeps all other characters, which includes the space, `;` and all text that is
//!   not ASCII.
//! - It refuses the bytes `0x00` and `0x1a`, because Tcl-RPC cannot carry them.
//!
//! # Why the rule is safe
//!
//! In a double-quoted word, Tcl gives a special meaning to four characters only: the
//! backslash, `$`, `[` and the closing `"`. The helper escapes all four. Thus the word
//! ends at the quote that the helper writes, and Tcl substitutes nothing. `;`, whitespace
//! and a line feed do not end a command while they are in a quoted word. The backslash
//! before `]`, `{` and `}` is not necessary. It keeps the braces of the text out of the
//! brace count if a script puts the command in braces.
//!
//! The Tcl client puts the complete command through a second quoting step for `catch`.
//! That step is independent and does not change this rule.
//!
//! The rule was verified with OpenOCD 0.12.0: `set x <word>` returns the original text for
//! each character class above, and `lindex <list> <n>` returns the original element.
//!
//! # Limit
//!
//! The rule protects one evaluation. A Tcl procedure that evaluates its argument again,
//! for example with `eval`, removes the protection. `program` is such a procedure, thus
//! [`Client::program`](super::Client::program) refuses more characters.

use super::Error;

/// The characters that get a backslash in a double-quoted word.
const WORD_SPECIAL: [char; 7] = ['\\', '"', '$', '[', ']', '{', '}'];

/// The ASCII punctuation that needs no backslash in a bare list element.
const ELEMENT_PLAIN: [char; 5] = ['_', '.', '-', '/', ':'];

/// Makes one double-quoted Tcl word that has the value `text`.
///
/// # Errors
///
/// [`Error::InvalidArgument`] when the text contains the byte `0x00` or `0x1a`.
pub(crate) fn word(text: &str) -> Result<String, Error> {
    refuse_frame_bytes(text)?;

    let mut quoted = String::with_capacity(text.len().saturating_add(2));
    quoted.push('"');

    for character in text.chars() {
        if WORD_SPECIAL.contains(&character) {
            quoted.push('\\');
            quoted.push(character);
        } else if character.is_ascii_control() {
            push_hex_escape(&mut quoted, character);
        } else {
            quoted.push(character);
        }
    }

    quoted.push('"');

    Ok(quoted)
}

/// Makes one double-quoted Tcl word whose value is a Tcl list of `elements`.
///
/// Each element is quoted for the list first, then the list is quoted as a word.
///
/// # Errors
///
/// [`Error::InvalidArgument`] when an element contains the byte `0x00` or `0x1a`.
pub(crate) fn list<'a>(elements: impl IntoIterator<Item = &'a str>) -> Result<String, Error> {
    let mut text = String::new();

    for element in elements {
        refuse_frame_bytes(element)?;

        if !text.is_empty() {
            text.push(' ');
        }

        push_element(&mut text, element);
    }

    word(&text)
}

/// Makes sure that `text` has no byte that Tcl-RPC cannot carry.
///
/// # Errors
///
/// [`Error::InvalidArgument`] when the text contains the byte `0x00` or `0x1a`.
fn refuse_frame_bytes(text: &str) -> Result<(), Error> {
    if text.contains(['\0', '\u{1a}']) {
        return Err(Error::InvalidArgument {
            reason: "the text contains the byte 0x00 or 0x1a",
        });
    }

    Ok(())
}

/// Appends `element` to `list` as one bare list element, or as `{}` when it is empty.
///
/// A bare element ends at whitespace, and the list parser of Tcl replaces backslash
/// escapes in it. Thus each ASCII character that is not a letter, not a digit and not in
/// [`ELEMENT_PLAIN`] gets a backslash, and whitespace and control characters become
/// `\xhh`. The backslash also keeps a `{` or a `"` at the start from opening a group.
fn push_element(list: &mut String, element: &str) {
    if element.is_empty() {
        list.push_str("{}");
        return;
    }

    for character in element.chars() {
        if character.is_ascii_control() || character == ' ' {
            push_hex_escape(list, character);
        } else if character.is_ascii_punctuation() && !ELEMENT_PLAIN.contains(&character) {
            list.push('\\');
            list.push(character);
        } else {
            list.push(character);
        }
    }
}

/// Appends the escape `\xhh` for an ASCII character.
///
/// Two digits are always written, thus a hexadecimal digit after the escape is not read
/// as a part of it.
fn push_hex_escape(text: &mut String, character: char) {
    let escape = format!("\\x{:02x}", u32::from(character));

    text.push_str(&escape);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tcl::parse_list;

    /// Text that tries to leave the word or to start a substitution.
    ///
    /// The live test `quoting_round_trip` sends a set like this one to a real OpenOCD.
    const NASTY: [&str; 16] = [
        "plain",
        "",
        "two words",
        "a;shutdown",
        "[shutdown]",
        "$::env(HOME)",
        "{open",
        "close}",
        "{balanced}",
        "\"quoted\"",
        "back\\slash",
        "trailing\\",
        "line\nfeed",
        "tab\tcarriage\rreturn",
        "non-ASCII é ü 日本 \u{a0}",
        "#comment ]} \\\" \\n",
    ];

    /// Reports if `quoted` is one double-quoted word in which Tcl substitutes nothing.
    ///
    /// The check reads the text as Tcl does: after the open quote, a backslash takes the
    /// subsequent character, and the first quote without a backslash must be the last
    /// character. `$` and `[` must not occur without a backslash.
    fn is_inert_word(quoted: &str) -> bool {
        let Some(body) = quoted.strip_prefix('"') else {
            return false;
        };

        let mut characters = body.chars();
        while let Some(character) = characters.next() {
            match character {
                '\\' => {
                    if characters.next().is_none() {
                        return false;
                    }
                }
                '"' => return characters.next().is_none(),
                '$' | '[' => return false,
                _ => {}
            }
        }

        false
    }

    /// Plain text gets quotes only, and each special character gets a backslash.
    #[test]
    fn word_exact_text() {
        assert_eq!(word("t.cpu").unwrap(), "\"t.cpu\"");
        assert_eq!(word("").unwrap(), "\"\"");
        assert_eq!(word("a b;c").unwrap(), "\"a b;c\"");
        assert_eq!(
            word(r#"\ " $ [ ] { }"#).unwrap(),
            r#""\\ \" \$ \[ \] \{ \}""#
        );
        assert_eq!(word("a\nb\tc\rd").unwrap(), r#""a\x0ab\x09c\x0dd""#);
        assert_eq!(word("é日本").unwrap(), "\"é日本\"");
    }

    /// Each nasty text gives a word that Tcl cannot leave, and the value is the text.
    #[test]
    fn word_is_inert_and_round_trips() {
        for text in NASTY {
            let quoted = word(text).unwrap();

            assert!(is_inert_word(&quoted), "{quoted}");
            assert_eq!(parse_list(&quoted).unwrap(), [text], "{quoted}");
        }
    }

    /// The bytes that Tcl-RPC cannot carry are refused.
    #[test]
    fn word_refuses_frame_bytes() {
        for text in ["a\0b", "a\u{1a}b"] {
            assert!(matches!(word(text), Err(Error::InvalidArgument { .. })));
            assert!(matches!(list([text]), Err(Error::InvalidArgument { .. })));
        }
    }

    /// A list of plain names is the names with spaces, and an empty name is `{}`.
    #[test]
    fn list_exact_text() {
        assert_eq!(list(["pc", "sp"]).unwrap(), "\"pc sp\"");
        assert_eq!(list([]).unwrap(), "\"\"");
        assert_eq!(list([""]).unwrap(), r#""\{\}""#);
        assert_eq!(list(["a b", "c;d"]).unwrap(), r#""a\\x20b c\\;d""#);
    }

    /// The nasty set as one list: the word is inert, and each element comes back.
    #[test]
    fn list_is_inert_and_round_trips() {
        let quoted = list(NASTY).unwrap();
        assert!(is_inert_word(&quoted), "{quoted}");

        let text = parse_list(&quoted).unwrap();
        assert_eq!(text.len(), 1, "{quoted}");
        assert_eq!(parse_list(&text[0]).unwrap(), NASTY);
    }

    /// Each nasty text alone is a list of one element, also when it starts with a brace.
    #[test]
    fn single_elements_round_trip() {
        for element in NASTY {
            let quoted = list([element]).unwrap();
            let text = parse_list(&quoted).unwrap();

            assert_eq!(parse_list(&text[0]).unwrap(), [element], "{quoted}");
        }
    }

    /// A real OpenOCD reads each quoted word and each list element as the original text.
    ///
    /// This test is here and not in `tests/it`, because the helper is private. Start
    /// OpenOCD as the docs of `tests/it/live.rs` describe.
    #[test]
    #[ignore = "needs a running OpenOCD"]
    fn quoting_round_trip_live() {
        use crate::tcl::TclClient;

        futures_lite::future::block_on(async {
            let address =
                std::env::var("OPENOCD_TCL_ADDR").unwrap_or_else(|_| "127.0.0.1:6666".to_owned());
            let stream = async_net::TcpStream::connect(&address).await.unwrap();
            let mut client = TclClient::new(stream);

            for text in NASTY {
                let command = format!("set ::openocd_rs_quote {}", word(text).unwrap());

                assert_eq!(client.execute(&command).await.unwrap(), text, "{command}");
            }

            let quoted = list(NASTY).unwrap();
            let length = client.execute(&format!("llength {quoted}")).await.unwrap();
            assert_eq!(length, NASTY.len().to_string());

            for (index, text) in NASTY.iter().enumerate() {
                let command = format!("lindex {quoted} {index}");

                assert_eq!(client.execute(&command).await.unwrap(), *text, "{command}");
            }

            // OpenOCD still runs: no text was able to send `shutdown`.
            let version = client.execute("version").await.unwrap();
            assert!(version.starts_with("Open On-Chip Debugger"), "{version}");
        });
    }
}
