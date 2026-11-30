//! Output of results and errors: plain text, or JSON with `--json`.
//!
//! Results go to the standard output. Errors and notes go to the standard error. No
//! function here panics when a pipe is closed: a write error comes back to the caller.

use std::io::{self, Write};

use serde::Serialize;

use crate::failure::{Failure, Kind};

/// A result that has a plain text form.
pub trait Render {
    /// Writes the text form to `out`. The text ends with a line end.
    ///
    /// # Errors
    ///
    /// The error of `out`.
    fn render(&self, out: &mut dyn Write) -> io::Result<()>;
}

/// The JSON error object.
#[derive(Debug, Serialize)]
struct ErrorDocument<'a> {
    /// The only key, so that a reader can tell an error from a result.
    error: ErrorBody<'a>,
}

/// The fields of the JSON error object.
#[derive(Debug, Serialize)]
struct ErrorBody<'a> {
    /// The name of the failure kind, see [`Kind::name`].
    kind: &'static str,
    /// The exit code of the process.
    exit_code: u8,
    /// One line of text for the user.
    message: &'a str,
    /// The last log lines of an OpenOCD that did not start.
    log: &'a [String],
}

/// Where and how the tool writes its results.
#[derive(Debug)]
pub struct Output {
    /// `true` for JSON, `false` for plain text.
    json: bool,
}

impl Output {
    /// Makes the output for plain text, or for JSON when `json` is `true`.
    #[must_use]
    pub const fn new(json: bool) -> Self {
        Self { json }
    }

    /// Writes one result to the standard output and flushes it.
    ///
    /// With JSON, the result is one document on one line.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the standard output refuses the bytes.
    pub fn emit<T: Serialize + Render>(&self, value: &T) -> Result<(), Failure> {
        let mut out = io::stdout().lock();

        if self.json {
            serde_json::to_writer(&mut out, value).map_err(io::Error::from)?;
            out.write_all(b"\n")?;
        } else {
            value.render(&mut out)?;
        }

        out.flush()?;

        Ok(())
    }

    /// Writes `failure` to the standard error.
    ///
    /// Plain text gives the log lines of OpenOCD and then `error: <message>`. JSON gives
    /// one error object on one line.
    pub fn report(&self, failure: &Failure) {
        if failure.kind == Kind::ClosedOutput {
            return;
        }

        let mut err = io::stderr().lock();

        // Nothing can report a failure of the standard error.
        drop(if self.json {
            write_error_document(&mut err, failure)
        } else {
            write_error_text(&mut err, failure)
        });
    }
}

/// Writes the JSON error object for `failure` and a line end.
fn write_error_document(out: &mut dyn Write, failure: &Failure) -> io::Result<()> {
    let document = ErrorDocument {
        error: ErrorBody {
            kind: failure.kind.name(),
            exit_code: failure.kind.exit_code(),
            message: &failure.message,
            log: &failure.log,
        },
    };

    serde_json::to_writer(&mut *out, &document)?;
    writeln!(out)
}

/// Writes the log lines of `failure` and then its message.
fn write_error_text(out: &mut dyn Write, failure: &Failure) -> io::Result<()> {
    for line in &failure.log {
        writeln!(out, "openocd: {line}")?;
    }

    writeln!(out, "error: {}", failure.message)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The JSON error object has the documented fields on one line.
    #[test]
    fn error_document_has_fields() {
        let mut failure = Failure::new(Kind::Connect, "no OpenOCD");
        failure.log.push("Error: no adapter".to_owned());
        let mut out = Vec::new();

        write_error_document(&mut out, &failure).unwrap();

        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\"error\":{\"kind\":\"connect\",\"exit_code\":3,\"message\":\"no OpenOCD\",\
             \"log\":[\"Error: no adapter\"]}}\n"
        );
    }

    /// The text form shows the log lines before the message.
    #[test]
    fn error_text_shows_log_first() {
        let mut failure = Failure::new(Kind::Connect, "no OpenOCD");
        failure.log.push("Error: no adapter".to_owned());
        let mut out = Vec::new();

        write_error_text(&mut out, &failure).unwrap();

        assert_eq!(
            String::from_utf8(out).unwrap(),
            "openocd: Error: no adapter\nerror: no OpenOCD\n"
        );
    }
}
