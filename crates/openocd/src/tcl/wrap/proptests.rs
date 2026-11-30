//! Property tests for the Tcl wrapper.

use proptest::prelude::*;

use super::*;

/// The text of a request before the command.
const PREFIX: &str = "set ::errorCode NONE; set ::openocd_rs_rc [catch \"";

/// The text of a request after the close quote of the command.
const SUFFIX: &str = " ::openocd_rs_out]; \
                      if {$::openocd_rs_rc == 0 || $::openocd_rs_rc == 2} \
                      {set ::openocd_rs_out \"$::openocd_rs_rc $::openocd_rs_out\"} \
                      else {set ::openocd_rs_out \
                      \"$::openocd_rs_rc [list $::errorCode] $::openocd_rs_out\"}";

/// The reason why a double-quoted word does not stand for plain text.
#[derive(Debug, PartialEq, Eq)]
enum WordError {
    /// The text ends before the close quote.
    Unterminated,
    /// A character with a function has no backslash. `$` and `[` start a substitution.
    /// Brackets and braces change where Jim Tcl finds the end of the `catch` command.
    Unescaped(char),
    /// A backslash is before a character that Tcl can replace with a different character.
    Escape(char),
}

/// Reads a Tcl double-quoted word. `text` starts after the open quote.
///
/// This reader knows only the rules that the wrapper uses: a backslash makes the next
/// character plain text, and a quote ends the word. Returns the content of the word and
/// the text after the close quote.
fn read_quoted_word(text: &str) -> Result<(String, &str), WordError> {
    let mut content = String::new();
    let mut characters = text.chars();

    loop {
        match characters.next() {
            None => return Err(WordError::Unterminated),
            Some('"') => return Ok((content, characters.as_str())),
            Some('\\') => content.push(escaped(characters.next())?),
            Some(character @ ('$' | '[' | ']' | '{' | '}')) => {
                return Err(WordError::Unescaped(character));
            }
            Some(character) => content.push(character),
        }
    }
}

/// Returns the character that a backslash and `next` stand for.
///
/// Only punctuation that Tcl replaces with itself is accepted. A letter, a digit or a line
/// end after a backslash has a different meaning in Tcl.
fn escaped(next: Option<char>) -> Result<char, WordError> {
    match next {
        None => Err(WordError::Unterminated),
        Some(character @ ('\\' | '"' | '$' | '[' | ']' | '{' | '}')) => Ok(character),
        Some(character) => Err(WordError::Escape(character)),
    }
}

/// Makes commands. A part of them has many characters with a function in Tcl.
fn command() -> impl Strategy<Value = String> {
    prop_oneof![any::<String>(), r#"[\\"$\[\]{}ab \n;\x00\x1a]{0,40}"#,]
}

/// Makes return codes. A part of them is near the codes that have a meaning in Tcl.
fn return_code() -> impl Strategy<Value = i32> {
    prop_oneof![any::<i32>(), -1..=5]
}

/// Makes an `errorCode` word as Jim Tcl `list` writes it, and its value.
///
/// The forms are a bare word, `OpenOCD <code>` in braces, and braced text without braces
/// and backslashes.
fn error_code() -> impl Strategy<Value = (String, String)> {
    prop_oneof![
        "[A-Za-z0-9_:-]{1,12}".prop_map(|word| (word.clone(), word)),
        any::<i32>().prop_map(|code| (format!("{{OpenOCD {code}}}"), format!("OpenOCD {code}"))),
        r"[^{}\\]{0,20}".prop_map(|value| (format!("{{{value}}}"), value)),
    ]
}

proptest! {
    /// A request for a command without the bytes `0x1a` and `0x00` has none of them.
    #[test]
    fn request_has_no_terminator_and_no_nul(command in r"[^\x00\x1a]*") {
        let request = wrap(&command);

        prop_assert!(!request.bytes().any(|byte| byte == 0x1a || byte == 0));
    }

    /// The request has the documented structure, and Tcl reads the command back unchanged.
    #[test]
    fn tcl_reads_the_command_back(command in command()) {
        let request = wrap(&command);

        let word = request.strip_prefix(PREFIX);
        prop_assert!(word.is_some(), "{request:?}");
        let (content, rest) = read_quoted_word(word.unwrap_or_default()).unwrap();

        prop_assert_eq!(content, command);
        prop_assert_eq!(rest, SUFFIX);
    }

    /// Each reply text gives a result, and the result keeps the text.
    #[test]
    fn unwrap_reply_accepts_each_text(reply in any::<String>()) {
        match unwrap_reply(reply.clone()) {
            Ok(text) | Err(Error::Command { message: text, .. }) => {
                prop_assert!(reply.ends_with(&text));
            }
            Err(Error::Protocol(raw)) => prop_assert_eq!(raw, reply),
            Err(error) => prop_assert!(false, "{error}"),
        }
    }

    /// The codes 0 and 2 give the text. Each other code gives a command error with the
    /// value of `errorCode` and the text.
    #[test]
    fn unwrap_reply_splits_code_and_text(
        code in return_code(),
        (word, error_code) in error_code(),
        text in any::<String>(),
    ) {
        if code == TCL_OK || code == TCL_RETURN {
            prop_assert_eq!(unwrap_reply(format!("{code} {text}")).unwrap(), text);
        } else {
            let failure = match unwrap_reply(format!("{code} {word} {text}")) {
                Err(Error::Command { code, error_code, message }) => {
                    Some((code, error_code, message))
                }
                _ => None,
            };

            prop_assert_eq!(failure, Some((code, error_code, text)));
        }
    }
}
