//! Output of results and errors: plain text, or JSON with `--json`.
//!
//! Results go to the standard output. Errors and notes go to the standard error. No
//! function here panics when a pipe is closed: a write error comes back to the caller.

use std::io::{self, Write};

use serde::Serialize;

use crate::failure::{Failure, Kind};

/// The space between two columns of a table.
const COLUMN_GAP: &str = "  ";

/// A result that has a plain text form.
pub trait Render {
    /// Writes the text form to `out`. The text ends with a line end.
    ///
    /// # Errors
    ///
    /// The error of `out`.
    fn render(&self, out: &mut dyn Write) -> io::Result<()>;
}

/// The result of a command that returns no data.
#[derive(Debug, Serialize)]
pub struct Done {
    /// The name of the action that is complete, for example `halt`.
    pub action: &'static str,
}

impl Render for Done {
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        writeln!(out, "{}: done", self.action)
    }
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

    /// Writes a note for a person to the standard error. JSON mode has no notes.
    pub fn note(&self, text: &str) {
        if !self.json {
            // A closed standard error must not stop the command.
            drop(writeln!(io::stderr(), "{text}"));
        }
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

/// Writes a table with one header line. Each column is as wide as its longest cell.
///
/// A row with fewer cells than the header has empty cells at its end. Cells past the
/// header are not written.
///
/// # Errors
///
/// The error of `out`.
pub fn table(out: &mut dyn Write, header: &[&str], rows: &[Vec<String>]) -> io::Result<()> {
    let mut widths: Vec<usize> = header.iter().map(|cell| cell.chars().count()).collect();

    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }

    write_row(out, header.iter().copied(), &widths)?;

    for row in rows {
        write_row(out, row.iter().map(String::as_str), &widths)?;
    }

    Ok(())
}

/// Writes one line of a table. The line has no space at its end.
fn write_row<'a>(
    out: &mut dyn Write,
    cells: impl Iterator<Item = &'a str>,
    widths: &[usize],
) -> io::Result<()> {
    let line = cells
        .zip(widths)
        .map(|(cell, width)| format!("{cell:<width$}"))
        .collect::<Vec<_>>()
        .join(COLUMN_GAP);

    writeln!(out, "{}", line.trim_end())
}

/// Returns `bytes` as hexadecimal text: two lower-case digits for each byte.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .flat_map(|byte| [byte / 16, byte % 16])
        .filter_map(|digit| char::from_digit(u32::from(digit), 16))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Columns are aligned to the longest cell, and no line ends with a space.
    #[test]
    fn table_aligns_columns() {
        let mut out = Vec::new();
        let rows = vec![
            vec!["t.cpu".to_owned(), "halted".to_owned()],
            vec!["long.name.cpu".to_owned(), String::new()],
        ];

        table(&mut out, &["TARGET", "STATE"], &rows).unwrap();

        assert_eq!(
            String::from_utf8(out).unwrap(),
            "TARGET         STATE\nt.cpu          halted\nlong.name.cpu\n"
        );
    }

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

    /// Each byte gives two digits, also a byte below 16.
    #[test]
    fn hex_has_two_digits_for_each_byte() {
        assert_eq!(hex(&[0x00, 0x0a, 0xff]), "000aff");
        assert_eq!(hex(&[]), "");
    }
}
