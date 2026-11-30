//! Tcl wrapper that makes the return code of a command visible in the reply.
//!
//! OpenOCD sends only the result text of a command. A failed command and a successful
//! command look the same. The wrapper runs the command with `catch` and replies with
//! `<code> <text>`. The wrapper text was verified with OpenOCD 0.12.0.

use super::Error;

/// Tcl return code for success.
const TCL_OK: i32 = 0;

/// Tcl return code of a command that called `return`. The text is the returned value.
const TCL_RETURN: i32 = 2;

/// Characters that Tcl gives a special meaning inside a double-quoted word.
const SPECIAL: [char; 7] = ['\\', '"', '$', '[', ']', '{', '}'];

/// Builds the request that runs `command` with `catch`.
///
/// The command becomes one double-quoted word with all special characters escaped.
/// The helper variables have a prefix to prevent a collision with user variables.
pub(crate) fn wrap(command: &str) -> String {
    let mut request = String::with_capacity(command.len().saturating_add(128));

    request.push_str("set ::openocd_rs_rc [catch \"");
    for character in command.chars() {
        if SPECIAL.contains(&character) {
            request.push('\\');
        }

        request.push(character);
    }

    request.push_str("\" ::openocd_rs_out]; ");
    request.push_str("set ::openocd_rs_out \"$::openocd_rs_rc $::openocd_rs_out\"");

    request
}

/// Splits a `<code> <text>` reply and returns the text of a successful command.
///
/// The codes 0 (ok) and 2 (`return`) are a success. The codes 3 (`break`) and 4
/// (`continue`) are a failure on purpose: a command that is not in a loop cannot use them
/// correctly. All other codes are a failure too.
///
/// # Errors
///
/// - [`Error::Command`] when the return code shows a failure.
/// - [`Error::Protocol`] when the reply does not start with a return code.
pub(crate) fn unwrap_reply(reply: String) -> Result<String, Error> {
    // The wrapper always sends the code, one space and the text, also for an empty text.
    let Some((code, text)) = reply.split_once(' ') else {
        return Err(Error::Protocol(reply));
    };

    let Ok(code) = code.parse::<i32>() else {
        return Err(Error::Protocol(reply));
    };

    match code {
        TCL_OK | TCL_RETURN => Ok(text.to_owned()),
        _ => Err(Error::Command {
            code,
            message: text.to_owned(),
        }),
    }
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
            "set ::openocd_rs_rc [catch \"version\" ::openocd_rs_out]; \
             set ::openocd_rs_out \"$::openocd_rs_rc $::openocd_rs_out\""
        );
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

    /// Return code 1 gives a command error with the message.
    #[test]
    fn unwrap_failure() {
        let error = unwrap_reply("1 invalid command name \"x\"".to_owned()).unwrap_err();

        assert!(matches!(
            error,
            Error::Command { code: 1, message } if message == "invalid command name \"x\""
        ));
    }

    /// A reply without a return code is a protocol error.
    #[test]
    fn unwrap_malformed() {
        assert!(matches!(
            unwrap_reply("garbage".to_owned()),
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            unwrap_reply("x y".to_owned()),
            Err(Error::Protocol(_))
        ));
    }
}
