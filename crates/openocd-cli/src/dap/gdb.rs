//! The GDB process: discovery, start, the commands to it and the reader of its output.
//!
//! GDB runs with `-i=mi3 -q -nx`: GDB/MI version 3, no banner and no `.gdbinit`. MI3 needs
//! GDB 9 or later. A GDB before 9 refuses `-i=mi3` and ends at once. The debug adapter
//! also reads the version with `-gdb-version` and refuses a version before 9.
//!
//! A thread reads the standard output of GDB, parses each line with [`mi::parse`] and
//! sends it to the queue of the debug adapter. The standard error of GDB is the standard
//! error of `ocdctl`.

use std::env;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;
use std::time::Duration;

use async_channel::Sender;
use async_io::Timer;
use futures_lite::future;

use super::Input;
use super::mi;
use crate::failure::{Failure, Kind};

/// The GDB programs that the debug adapter looks for on `PATH`, in this sequence.
pub const CANDIDATES: [&str; 3] = ["gdb-multiarch", "arm-none-eabi-gdb", "gdb"];

/// The first major version of GDB with GDB/MI 3.
pub const FIRST_MI3_VERSION: u32 = 9;

/// The largest line of GDB output that the reader keeps, in bytes. The rest of a longer
/// line is dropped.
const MAX_LINE: u64 = 1024 * 1024;

/// The time that GDB gets to end after `-gdb-exit` before the debug adapter kills it.
const EXIT_LIMIT: Duration = Duration::from_secs(2);

/// A running GDB process.
///
/// When the value is dropped, the process is killed.
#[derive(Debug)]
pub struct Gdb {
    /// The process.
    child: Child,

    /// The standard input of GDB, for the commands.
    stdin: ChildStdin,

    /// The path or the name of the program, for messages.
    program: PathBuf,

    /// The token of the next command.
    next_token: u64,
}

impl Gdb {
    /// Starts GDB in GDB/MI 3 mode and the reader thread that sends its output to
    /// `queue`.
    ///
    /// `program` is the value of `--gdb`. `None` selects the first of [`CANDIDATES`] on
    /// `PATH`.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when no GDB is found or the process does not start.
    pub fn start(program: Option<&Path>, queue: Sender<Input>) -> Result<Self, Failure> {
        let program = match program {
            Some(program) => program.to_owned(),
            None => discover(env::var_os("PATH")).ok_or_else(not_found)?,
        };

        let mut child = Command::new(&program)
            .args(["-i=mi3", "-q", "-nx"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|source| {
                Failure::new(
                    Kind::Other,
                    format!("cannot start GDB {}: {source}", program.display()),
                )
            })?;

        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            drop(child.kill());
            return Err(Failure::new(Kind::Other, "GDB has no pipes"));
        };

        spawn_reader(stdout, queue)?;

        Ok(Self {
            child,
            stdin,
            program,
            next_token: 1,
        })
    }

    /// Returns the path or the name of the program.
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Sends the GDB/MI command `command` with a new token and returns the token.
    ///
    /// # Errors
    ///
    /// A [`Failure`] when the write to GDB fails, for example because GDB ended.
    pub fn send(&mut self, command: &str) -> Result<u64, Failure> {
        let token = self.next_token;
        self.next_token = token.wrapping_add(1);

        writeln!(self.stdin, "{token}{command}")
            .and_then(|()| self.stdin.flush())
            .map_err(|source| {
                Failure::new(Kind::Other, format!("cannot write to GDB: {source}"))
            })?;

        Ok(token)
    }

    /// Reports if the GDB process has ended.
    pub fn has_ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// Waits until GDB ends, at most [`EXIT_LIMIT`], then kills it.
    ///
    /// The caller sends `-gdb-exit` first.
    pub async fn finish(mut self) {
        let ended = async {
            while matches!(self.child.try_wait(), Ok(None)) {
                Timer::after(Duration::from_millis(20)).await;
            }
        };
        let expiry = async {
            Timer::after(EXIT_LIMIT).await;
        };

        future::or(ended, expiry).await;
    }
}

impl Drop for Gdb {
    /// Kills GDB, when it still runs, and collects its exit status.
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            // The process can end between the check and the kill.
            drop(self.child.kill());
        }

        drop(self.child.wait());
    }
}

/// Returns the first of [`CANDIDATES`] in the directories of `path`, the value of `PATH`.
#[must_use]
pub fn discover(path: Option<OsString>) -> Option<PathBuf> {
    let directories: Vec<PathBuf> = env::split_paths(&path?).collect();

    CANDIDATES.iter().find_map(|name| {
        let file = format!("{name}{}", env::consts::EXE_SUFFIX);

        directories
            .iter()
            .map(|directory| directory.join(&file))
            .find(|candidate| candidate.is_file())
    })
}

/// Makes the failure for a GDB that is not on `PATH`.
fn not_found() -> Failure {
    Failure::new(
        Kind::Other,
        format!(
            "no GDB found on PATH ({}); install one or give --gdb <PATH>",
            CANDIDATES.join(", ")
        ),
    )
}

/// Reads the version from the first line of the output of `-gdb-version`.
///
/// The line is for example `GNU gdb (Ubuntu 15.0.50.20240403-0ubuntu1) 15.0.50.20240403-git`.
/// The version is the last word, and its major version is the number before the first
/// dot. Returns the version text and the major version.
#[must_use]
pub fn version(text: &str) -> Option<(&str, u32)> {
    let line = text.lines().next()?;
    let word = line.split_whitespace().last()?;
    let (major, _) = word.split_once('.')?;

    Some((word, major.parse().ok()?))
}

/// Checks the output of `-gdb-version` of the GDB `program`.
///
/// # Errors
///
/// A [`Failure`] when the version cannot be read or is before
/// [`FIRST_MI3_VERSION`].
pub fn check_version(program: &Path, text: &str) -> Result<(), Failure> {
    let program = program.display();
    let Some((version, major)) = version(text) else {
        return Err(Failure::new(
            Kind::Other,
            format!("cannot read the version of GDB {program} from {text:?}"),
        ));
    };

    if major < FIRST_MI3_VERSION {
        return Err(Failure::new(
            Kind::Other,
            format!(
                "GDB {program} has version {version}; GDB/MI 3 needs GDB {FIRST_MI3_VERSION} or later"
            ),
        ));
    }

    Ok(())
}

/// Starts the thread that reads the output of GDB and sends each line to `queue`.
///
/// The thread sends [`Input::GdbEnd`] at the end of the output and then ends.
///
/// # Errors
///
/// A [`Failure`] when the operating system cannot start the thread.
fn spawn_reader(stdout: ChildStdout, queue: Sender<Input>) -> Result<(), Failure> {
    thread::Builder::new()
        .name("gdb-output".to_owned())
        .spawn(move || read_output(BufReader::new(stdout), &queue))?;

    Ok(())
}

/// Reads lines from `output` until its end and sends them to `queue`.
fn read_output(mut output: impl BufRead, queue: &Sender<Input>) {
    let mut line = Vec::new();

    loop {
        line.clear();

        match output.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }

        if !line.ends_with(b"\n") {
            skip_rest_of_line(&mut output);
        }

        let text = String::from_utf8_lossy(&line);
        let input = match mi::parse(&text) {
            Ok(record) => Input::Gdb(record),
            Err(_) => Input::GdbText(text.trim_end().to_owned()),
        };

        if queue.send_blocking(input).is_err() {
            return;
        }
    }

    // The debug adapter can be gone already.
    drop(queue.send_blocking(Input::GdbEnd));
}

/// Drops the bytes of `output` up to the next line end.
fn skip_rest_of_line(output: &mut impl BufRead) {
    let mut sink = Vec::new();

    loop {
        sink.clear();

        match output.by_ref().take(MAX_LINE).read_until(b'\n', &mut sink) {
            Ok(0) | Err(_) => return,
            Ok(_) if sink.ends_with(b"\n") => return,
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The version is the last word of the first line.
    #[test]
    fn versions_are_read() {
        assert_eq!(
            version("GNU gdb (Ubuntu 17.1-2ubuntu1) 17.1\nCopyright"),
            Some(("17.1", 17))
        );
        assert_eq!(
            version("GNU gdb (Arm GNU Toolchain 13.2.rel1 (Release)) 13.2.90.20231008-git\n"),
            Some(("13.2.90.20231008-git", 13))
        );
        assert_eq!(version("GNU gdb (GDB) 8.3\n"), Some(("8.3", 8)));
        assert_eq!(version("no version"), None);
        assert_eq!(version(""), None);
    }

    /// A version before 9 and an unknown version are refused.
    #[test]
    fn old_versions_are_refused() {
        let program = Path::new("gdb");

        assert!(check_version(program, "GNU gdb (GDB) 9.2\n").is_ok(), "9.2");
        assert!(
            check_version(program, "GNU gdb (GDB) 8.3.1\n")
                .unwrap_err()
                .message
                .contains("GDB 9 or later"),
            "8.3.1"
        );
        assert!(check_version(program, "gdb\n").is_err(), "no version");
    }

    /// Discovery takes the first candidate in the sequence of the names, then of the
    /// directories.
    #[test]
    fn discovery_follows_the_candidates() {
        let base = env::temp_dir().join(format!("ocdctl-gdb-{}", std::process::id()));
        let first = base.join("first");
        let second = base.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let suffix = env::consts::EXE_SUFFIX;
        std::fs::write(first.join(format!("gdb{suffix}")), b"").unwrap();
        std::fs::write(second.join(format!("arm-none-eabi-gdb{suffix}")), b"").unwrap();

        let path = env::join_paths([&first, &second]).unwrap();
        let found = discover(Some(path));
        let none = discover(Some(env::join_paths([&base]).unwrap()));
        std::fs::remove_dir_all(&base).unwrap();

        assert_eq!(
            found,
            Some(second.join(format!("arm-none-eabi-gdb{suffix}")))
        );
        assert_eq!(none, None);
        assert_eq!(discover(None), None);
    }
}
