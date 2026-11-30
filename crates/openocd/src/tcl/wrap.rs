//! Tcl wrapper that makes the return code of a command visible in the reply.
//!
//! OpenOCD sends only the result text of a command. A failed command and a successful
//! command look the same. The wrapper runs the command with `catch` and replies with
//! `<code> <text>` for a success and `<code> <errorCode> <text>` for a failure. See the
//! wire format in the module docs of [`tcl`](super). The wrapper text was verified with
//! OpenOCD 0.12.0, upstream master and the Espressif fork.

use super::Error;
use super::list::split_first;

/// Tcl return code for success.
const TCL_OK: i32 = 0;

/// Tcl return code of a command that called `return`. The text is the returned value.
const TCL_RETURN: i32 = 2;

/// Characters that Tcl gives a special meaning inside a double-quoted word.
const SPECIAL: [char; 7] = ['\\', '"', '$', '[', ']', '{', '}'];

/// The text of a request before the escaped command.
///
/// `errorCode` is set first: the Espressif fork does not have the variable before the
/// first failure, and a value from an earlier request must not show in this reply.
const BEFORE: &str = "set ::errorCode NONE; set ::openocd_rs_rc [catch \"";

/// The text of a request after the escaped command.
///
/// A success gives `<code> <text>`. A failure gives `<code> <errorCode> <text>`, where
/// `list` makes `errorCode` one list element.
const AFTER: &str = "\" ::openocd_rs_out]; \
                     if {$::openocd_rs_rc == 0 || $::openocd_rs_rc == 2} \
                     {set ::openocd_rs_out \"$::openocd_rs_rc $::openocd_rs_out\"} \
                     else {set ::openocd_rs_out \
                     \"$::openocd_rs_rc [list $::errorCode] $::openocd_rs_out\"}";

/// Builds the request that runs `command` with `catch`.
///
/// The command becomes one double-quoted word with all special characters escaped.
/// The helper variables have a prefix to prevent a collision with user variables.
pub(crate) fn wrap(command: &str) -> String {
    // Most commands have few special characters. A longer command grows the string.
    let capacity = command
        .len()
        .saturating_add(BEFORE.len())
        .saturating_add(AFTER.len())
        .saturating_add(16);
    let mut request = String::with_capacity(capacity);

    request.push_str(BEFORE);
    for character in command.chars() {
        if SPECIAL.contains(&character) {
            request.push('\\');
        }

        request.push(character);
    }

    request.push_str(AFTER);

    request
}

/// Splits a reply of the wrapper and returns the text of a successful command.
///
/// The codes 0 (ok) and 2 (`return`) are a success, and the reply is `<code> <text>`.
/// The codes 3 (`break`) and 4 (`continue`) are a failure on purpose: a command that is
/// not in a loop cannot use them correctly. All other codes are a failure too, and the
/// reply is `<code> <errorCode> <text>`, where `<errorCode>` is one Tcl list element.
///
/// # Errors
///
/// - [`Error::Command`] when the return code shows a failure.
/// - [`Error::Protocol`] when the reply does not start with a return code, or when a
///   failure reply does not have one list element and one space after the code.
pub(crate) fn unwrap_reply(reply: String) -> Result<String, Error> {
    // The wrapper always sends the code, one space and the text, also for an empty text.
    let Some((code, text)) = reply.split_once(' ') else {
        return Err(Error::Protocol(reply));
    };

    let Ok(code) = code.parse::<i32>() else {
        return Err(Error::Protocol(reply));
    };

    if code == TCL_OK || code == TCL_RETURN {
        return Ok(text.to_owned());
    }

    let Some((error_code, message)) = split_error_code(text) else {
        return Err(Error::Protocol(reply));
    };

    Err(Error::Command {
        code,
        error_code,
        message: message.to_owned(),
    })
}

/// Splits `<errorCode> <text>` into the value of `errorCode` and the text.
///
/// Returns `None` when `text` does not start with a list element and one space.
fn split_error_code(text: &str) -> Option<(String, &str)> {
    let (error_code, rest) = split_first(text)?;

    Some((error_code, rest.strip_prefix(' ')?))
}

#[cfg(test)]
mod proptests;

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain command is quoted and not changed.
    #[test]
    fn wrap_plain() {
        assert_eq!(
            wrap("version"),
            "set ::errorCode NONE; set ::openocd_rs_rc [catch \"version\" ::openocd_rs_out]; \
             if {$::openocd_rs_rc == 0 || $::openocd_rs_rc == 2} \
             {set ::openocd_rs_out \"$::openocd_rs_rc $::openocd_rs_out\"} \
             else {set ::openocd_rs_out \"$::openocd_rs_rc [list $::errorCode] $::openocd_rs_out\"}"
        );

        // The module docs of `tcl` give this number.
        assert_eq!(wrap("").len(), 267);
    }

    /// Each special character gets a backslash.
    #[test]
    fn wrap_escapes_special_characters() {
        let request = wrap(r#"a\ "b" $c [d] {e}"#);

        assert!(request.contains(r#"catch "a\\ \"b\" \$c \[d\] \{e\}" "#));
    }

    /// Return code 0 gives the text, which can contain spaces or be empty.
    #[test]
    fn unwrap_success() {
        assert_eq!(unwrap_reply("0 a b".to_owned()).unwrap(), "a b");
        assert_eq!(unwrap_reply("0 ".to_owned()).unwrap(), "");
        assert_eq!(unwrap_reply("2 value".to_owned()).unwrap(), "value");
    }

    /// A failure gives the code, the value of `errorCode` and the text, as observed.
    #[test]
    fn unwrap_failure() {
        let replies = [
            // OpenOCD 0.12.0: `nosuchcmd`, `mdw 0`.
            (
                "1 NONE invalid command name \"x\"",
                1,
                "NONE",
                "invalid command name \"x\"",
            ),
            ("-4 NONE ", -4, "NONE", ""),
            // Upstream master and the Espressif fork: `get_reg {pc}`, `mdw 0`.
            (
                "1 {OpenOCD -304} Error: [t.cpu] not halted",
                1,
                "OpenOCD -304",
                "Error: [t.cpu] not halted",
            ),
            ("1 {OpenOCD -4} ", 1, "OpenOCD -4", ""),
            // `error " lead"`: the text keeps its first space.
            ("1 NONE  lead", 1, "NONE", " lead"),
            // An empty `errorCode` and one with an escape.
            ("5 {} x", 5, "", "x"),
            ("1 a\\ b c", 1, "a b", "c"),
        ];

        for (reply, code, error_code, message) in replies {
            let error = unwrap_reply(reply.to_owned()).unwrap_err();

            assert!(
                matches!(
                    &error,
                    Error::Command { code: found, error_code: value, message: text }
                        if *found == code && value == error_code && text == message
                ),
                "{reply:?}: {error:?}"
            );
        }
    }

    /// A reply without a return code, or a failure without `errorCode`, is a protocol
    /// error.
    #[test]
    fn unwrap_malformed() {
        for reply in [
            "garbage", "x y", "1 NONE", "1 ", "1  x", "1 {a b", "1 {a}b c",
        ] {
            assert!(
                matches!(unwrap_reply(reply.to_owned()), Err(Error::Protocol(raw)) if raw == reply),
                "{reply:?}"
            );
        }
    }
}
