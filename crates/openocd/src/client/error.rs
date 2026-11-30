//! Error type of the typed client.

use std::fmt;

use crate::tcl;

/// Error code of OpenOCD for a target that is not halted (`ERROR_TARGET_NOT_HALTED`).
///
/// From `src/target/target.h` of OpenOCD 0.12.0. Observed on upstream master and the
/// Espressif fork in `errorCode` (`get_reg {pc}` on a `testee` target that is not halted).
const CODE_NOT_HALTED: i32 = -304;

/// Error code of OpenOCD for a target that is not examined (`ERROR_TARGET_NOT_EXAMINED`).
///
/// From `src/target/target.h` of OpenOCD 0.12.0. Not observed.
const CODE_NOT_EXAMINED: i32 = -311;

/// Start of the text that Jim Tcl gives for a command that does not exist.
const UNKNOWN_COMMAND: &str = "invalid command name ";

/// End of the text for a target that is not halted, for example `Error: [t.cpu] not
/// halted` from upstream master.
const NOT_HALTED: &str = "not halted";

/// First element of `errorCode` when OpenOCD set it (`src/helper/command.c` of upstream
/// master: the list `OpenOCD <code>`).
const ERROR_CODE_TAG: &str = "OpenOCD";

/// A failure of a typed command.
///
/// # How OpenOCD reports a failure
///
/// A command error has a return code, the Tcl variable `errorCode` and a text. On OpenOCD
/// 0.12.0, commands that OpenOCD implements with its own handler type give the OpenOCD
/// error code as the return code, for example `-4`, and `errorCode` is `NONE`. These
/// commands write the reason to the OpenOCD log, and the text is frequently empty.
/// Commands that OpenOCD implements as Jim Tcl commands give the return code `1` and a
/// text.
///
/// Upstream master (since commit `d2aeb5fcc`, 2025-11-22) and the Espressif fork
/// `v0.12.0-esp32-20260831` give the return code `1` for each failed command, and put the
/// OpenOCD error code into `errorCode` as the list `OpenOCD <code>`. The client uses the
/// code from `errorCode` when it has this form, else the return code. Thus a command with
/// an OpenOCD handler gives the same code on all variants. Observed: `mdw 0 2` gives the
/// return code `-4` on 0.12.0, and the return code `1` with `errorCode` `OpenOCD -4` on
/// the newer variants. Commands that 0.12.0 implements in Jim Tcl can differ: the code of
/// `read_memory` is `1` on 0.12.0 and `-4` on the newer variants, and the code of a miss
/// of `ocd_find` is `1` and `-603`.
///
/// This type has a variant for each failure that has a stable code or a stable text. All
/// other failures are [`Error::Command`] with the text as it is.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The connection or the Tcl-RPC protocol failed.
    ///
    /// The value is never [`tcl::Error::Command`]: a command error becomes one of the
    /// other variants.
    Tcl(tcl::Error),

    /// The OpenOCD instance does not have a command that the operation needs.
    ///
    /// The client found this with a capability probe. It did not send the command.
    Unsupported {
        /// The command that is absent.
        command: &'static str,
    },

    /// The reply does not have the shape that the command usually gives.
    UnexpectedReply {
        /// The command that the client sent.
        command: String,
        /// The result text of the reply, as it is.
        reply: String,
    },

    /// The client refused an argument. Nothing was sent.
    InvalidArgument {
        /// The rule that the argument breaks.
        reason: &'static str,
    },

    /// OpenOCD does not know the command, or a target with this name does not exist.
    ///
    /// The text starts with `invalid command name`. Observed on OpenOCD 0.12.0.
    UnknownCommand {
        /// The error text from OpenOCD.
        message: String,
    },

    /// The operation needs a halted target, and the target is not halted.
    ///
    /// The error code is `-304`. Observed on upstream master and the Espressif fork for
    /// `get_reg {pc}` on a `testee` target that is not halted, with the text `Error: [t.cpu] not halted`.
    /// Without an error code, a text that ends with `not halted` gives this variant too.
    TargetNotHalted {
        /// The error text from OpenOCD. It can be empty.
        message: String,
    },

    /// OpenOCD did not examine the target, thus it cannot use the target.
    ///
    /// The error code is `-311`. From the source of OpenOCD 0.12.0, not observed.
    TargetNotExamined {
        /// The error text from OpenOCD. It can be empty.
        message: String,
    },

    /// The target did not get into the requested state.
    ///
    /// The usual cause is the timeout. A failed poll of the target gives the same text.
    /// The OpenOCD log has the reason. Observed on OpenOCD 0.12.0.
    StateNotReached {
        /// The error text from OpenOCD.
        message: String,
    },

    /// The command failed and OpenOCD gave no text. Look at the OpenOCD log for the reason.
    ///
    /// OpenOCD 0.12.0 showed this with the code `-4` (`mdw 0 2` and `wait_halt 10` on a
    /// target that is not examined), with the code `1` (a sub-command that does not
    /// exist, `ocd_find` for a file that does not exist) and with the code `-1202`
    /// (`verify_image` for a file that does not exist). Upstream master and the Espressif
    /// fork give the code `-4` from `errorCode` for `mdw 0 2` and `wait_halt 10`.
    NoDetail {
        /// The OpenOCD error code from `errorCode`, else the return code of the command.
        code: i32,
    },

    /// The command failed with a text that this crate does not classify.
    Command {
        /// The OpenOCD error code from `errorCode`, else the return code of the command.
        /// `1` is a usual Tcl error.
        code: i32,
        /// The error text from OpenOCD, as it is.
        message: String,
    },
}

impl Error {
    /// Makes the error for a command error with this return code, `errorCode` and text.
    ///
    /// The text of an unknown command decides first: a script that caught an earlier
    /// failure leaves its code in `errorCode` (observed on upstream master). Then the code
    /// decides, because OpenOCD sets it without a text in most cases.
    pub(crate) fn classify(code: i32, error_code: &str, message: String) -> Self {
        if message.starts_with(UNKNOWN_COMMAND) {
            return Self::UnknownCommand { message };
        }

        let openocd_code = openocd_code(error_code);
        let code = openocd_code.unwrap_or(code);

        if code == CODE_NOT_HALTED {
            return Self::TargetNotHalted { message };
        }

        if code == CODE_NOT_EXAMINED {
            return Self::TargetNotExamined { message };
        }

        // Only a fallback: no observed reply has this text without the code.
        if openocd_code.is_none() && message.trim_end().ends_with(NOT_HALTED) {
            return Self::TargetNotHalted { message };
        }

        if is_wait_failure(&message) {
            return Self::StateNotReached { message };
        }

        if message.trim().is_empty() {
            return Self::NoDetail { code };
        }

        Self::Command { code, message }
    }

    /// Makes the error for a reply of `command` that does not have the usual shape.
    pub(crate) fn unexpected(command: &str, reply: &str) -> Self {
        Self::UnexpectedReply {
            command: command.to_owned(),
            reply: reply.to_owned(),
        }
    }
}

/// Returns the OpenOCD error code from `errorCode` of the form `OpenOCD <code>`.
///
/// Returns `None` for each other value, for example `NONE` from OpenOCD 0.12.0.
fn openocd_code(error_code: &str) -> Option<i32> {
    match tcl::parse_list(error_code).ok()?.as_slice() {
        [tag, code] if tag == ERROR_CODE_TAG => code.parse().ok(),
        _ => None,
    }
}

/// Reports if `message` is the text of a failed `arp_waitstate` command.
///
/// The format in `jim_target_wait_state` (`src/target/target.c`, OpenOCD 0.12.0) is
/// `target: %s wait %s fails (%#s) %s`.
fn is_wait_failure(message: &str) -> bool {
    message.starts_with("target: ") && message.contains(" wait ") && message.contains(" fails (")
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcl(source) => write!(f, "Tcl-RPC failure: {source}"),
            Self::Unsupported { command } => {
                write!(f, "this OpenOCD instance has no command `{command}`")
            }
            Self::UnexpectedReply { command, reply } => {
                write!(f, "unexpected reply to `{command}`: {reply:?}")
            }
            Self::InvalidArgument { reason } => write!(f, "invalid argument: {reason}"),
            Self::UnknownCommand { message } => write!(f, "unknown command: {message}"),
            Self::TargetNotHalted { message } => write!(f, "the target is not halted: {message}"),
            Self::TargetNotExamined { message } => {
                write!(f, "the target is not examined: {message}")
            }
            Self::StateNotReached { message } => {
                write!(f, "the target did not get into the state: {message}")
            }
            Self::NoDetail { code } => write!(
                f,
                "the command failed with code {code} and no text; look at the OpenOCD log"
            ),
            Self::Command { code, message } => {
                write!(f, "the command failed with code {code}: {message}")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Tcl(source) => Some(source),
            _ => None,
        }
    }
}

impl From<tcl::Error> for Error {
    /// Classifies a command error and keeps each other error as it is.
    fn from(source: tcl::Error) -> Self {
        match source {
            tcl::Error::Command {
                code,
                error_code,
                message,
            } => Self::classify(code, &error_code, message),
            other => Self::Tcl(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The return codes for "not halted" and "not examined" decide, with or without text.
    #[test]
    fn codes_classify_target_conditions() {
        assert!(matches!(
            Error::classify(-304, "NONE", String::new()),
            Error::TargetNotHalted { message } if message.is_empty()
        ));
        assert!(matches!(
            Error::classify(-311, "NONE", "text".to_owned()),
            Error::TargetNotExamined { message } if message == "text"
        ));
    }

    /// The text of Jim Tcl for an absent command gives `UnknownCommand`.
    #[test]
    fn unknown_command_text() {
        assert!(matches!(
            Error::classify(1, "NONE", "invalid command name \"x\"".to_owned()),
            Error::UnknownCommand { message } if message == "invalid command name \"x\""
        ));
    }

    /// The text of a failed `arp_waitstate`, as observed on 0.12.0.
    #[test]
    fn wait_failure_text() {
        assert!(matches!(
            Error::classify(
                1,
                "NONE",
                "target: t.cpu wait halted fails (-4) unknown".to_owned()
            ),
            Error::StateNotReached { .. }
        ));
    }

    /// A failure without text tells the caller to read the log, for each code.
    #[test]
    fn empty_text_is_no_detail() {
        for code in [-4, 1, -1202] {
            assert!(matches!(
                Error::classify(code, "NONE", String::new()),
                Error::NoDetail { code: found } if found == code
            ));
        }

        assert!(matches!(
            Error::classify(-4, "NONE", "\n".to_owned()),
            Error::NoDetail { code: -4 }
        ));
    }

    /// Text that this crate does not know stays as it is.
    #[test]
    fn other_text_is_kept() {
        assert!(matches!(
            Error::classify(1, "NONE", "unknown register 'pc'".to_owned()),
            Error::Command { code: 1, message } if message == "unknown register 'pc'"
        ));
    }

    /// The code in `errorCode` of upstream master and the Espressif fork takes the place
    /// of the return code `1`. The replies were observed on both variants.
    #[test]
    fn error_code_gives_the_openocd_code() {
        assert!(matches!(
            Error::classify(1, "OpenOCD -304", "Error: [t.cpu] not halted".to_owned()),
            Error::TargetNotHalted { message } if message == "Error: [t.cpu] not halted"
        ));
        assert!(matches!(
            Error::classify(1, "OpenOCD -311", String::new()),
            Error::TargetNotExamined { .. }
        ));
        assert!(matches!(
            Error::classify(1, "OpenOCD -4", String::new()),
            Error::NoDetail { code: -4 }
        ));
        assert!(matches!(
            Error::classify(1, "OpenOCD -4", "failed to read memory".to_owned()),
            Error::Command { code: -4, message } if message == "failed to read memory"
        ));
    }

    /// An `errorCode` of another form leaves the return code.
    #[test]
    fn other_error_code_keeps_the_return_code() {
        for error_code in [
            "NONE",
            "",
            "OpenOCD",
            "OpenOCD x",
            "POSIX ENOENT {no file}",
            "{",
        ] {
            assert!(
                matches!(
                    Error::classify(-4, error_code, String::new()),
                    Error::NoDetail { code: -4 }
                ),
                "{error_code:?}"
            );
        }
    }

    /// The text of an unknown command wins over a code that an earlier caught failure
    /// left in `errorCode`, as observed on upstream master.
    #[test]
    fn unknown_command_wins_over_a_stale_code() {
        assert!(matches!(
            Error::classify(1, "OpenOCD -304", "invalid command name \"x\"".to_owned()),
            Error::UnknownCommand { .. }
        ));
    }

    /// Without an OpenOCD code, the text `not halted` gives `TargetNotHalted`. With a code,
    /// the code decides.
    #[test]
    fn not_halted_text_without_code() {
        assert!(matches!(
            Error::classify(1, "NONE", "Error: [t.cpu] not halted\n".to_owned()),
            Error::TargetNotHalted { .. }
        ));
        assert!(matches!(
            Error::classify(1, "OpenOCD -4", "Error: [t.cpu] not halted".to_owned()),
            Error::Command { code: -4, .. }
        ));
    }

    /// A command error from the Tcl client is classified, other errors are wrapped.
    #[test]
    fn conversion_from_tcl_error() {
        let command = tcl::Error::Command {
            code: -4,
            error_code: "NONE".to_owned(),
            message: String::new(),
        };
        let master = tcl::Error::Command {
            code: 1,
            error_code: "OpenOCD -304".to_owned(),
            message: String::new(),
        };

        assert!(matches!(Error::from(command), Error::NoDetail { code: -4 }));
        assert!(matches!(Error::from(master), Error::TargetNotHalted { .. }));
        assert!(matches!(
            Error::from(tcl::Error::Poisoned),
            Error::Tcl(tcl::Error::Poisoned)
        ));
    }

    /// Each variant has a display text, and only `Tcl` has a source.
    #[test]
    fn display_and_source() {
        use std::error::Error as _;

        let no_detail = Error::NoDetail { code: -4 };
        assert!(no_detail.to_string().contains("OpenOCD log"));
        assert!(no_detail.source().is_none());

        let wrapped = Error::Tcl(tcl::Error::Poisoned);
        assert!(wrapped.to_string().contains("poisoned"));
        assert!(wrapped.source().is_some());

        let unexpected = Error::unexpected("flash list", "{");
        assert_eq!(
            unexpected.to_string(),
            "unexpected reply to `flash list`: \"{\""
        );
    }
}
