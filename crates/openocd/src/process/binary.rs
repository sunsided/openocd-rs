//! Discovery of the OpenOCD binary and the question for its version.

use std::env;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_io::Timer;
use async_process::Command;
use futures_lite::future;

use super::builder::Builder;
use super::error::Error;
use super::version::Version;

/// The program name that the operating system searches on `PATH`.
const PROGRAM: &str = "openocd";

/// The time that `openocd --version` can use.
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

/// An OpenOCD binary on this computer.
///
/// # Discovery
///
/// [`OpenOcd::locate`] and a [`Builder`] without [`Builder::binary`] use the first of:
///
/// 1. the environment variable [`OpenOcd::ENV`] (`OPENOCD`), when it is set and not empty;
/// 2. the program name `openocd`, which the operating system searches on `PATH`.
///
/// The search occurs when the binary starts. A missing binary is thus reported by
/// [`OpenOcd::version`] and [`Builder::spawn`] as [`Error::BinaryNotFound`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenOcd {
    /// The path of the binary, or a program name for the search on `PATH`.
    path: PathBuf,
}

impl OpenOcd {
    /// The name of the environment variable that gives the path of the binary.
    pub const ENV: &'static str = "OPENOCD";

    /// Starts the description of a session. This is the same as [`Builder::new`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # futures_lite::future::block_on(async {
    /// use openocd::process::OpenOcd;
    ///
    /// let session = OpenOcd::builder()
    ///     .config("board/stm32f3discovery.cfg")
    ///     .spawn()
    ///     .await?;
    ///
    /// let status = session.shutdown().await?;
    /// # Ok::<(), openocd::process::Error>(())
    /// # });
    /// ```
    pub fn builder() -> Builder {
        Builder::new()
    }

    /// Selects the binary by the discovery rules: the environment, then `PATH`.
    #[must_use]
    pub fn locate() -> Self {
        Self {
            path: resolve(None, env::var_os(Self::ENV)),
        }
    }

    /// Selects the binary at `path`. The environment has no effect.
    #[must_use]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Returns the path of the binary, or the program name for the search on `PATH`.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Runs the binary with `--version` and reads what it reports.
    ///
    /// # Errors
    ///
    /// - [`Error::BinaryNotFound`] when the operating system does not find the binary.
    /// - [`Error::Io`] when the binary does not start for another reason, or does not end
    ///   in 10 seconds.
    /// - [`Error::UnknownVersion`] when the output does not contain the product name
    ///   `Open On-Chip Debugger`.
    pub async fn version(&self) -> Result<Version, Error> {
        let mut command = Command::new(&self.path);
        command
            .arg("--version")
            .stdin(Stdio::null())
            .kill_on_drop(true);

        let expiry = async {
            Timer::after(VERSION_TIMEOUT).await;
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the version request did not end in the permitted time",
            ))
        };
        let output = future::or(command.output(), expiry)
            .await
            .map_err(|source| start_error(&self.path, source))?;

        // OpenOCD writes the version to the standard error.
        let mut text = String::from_utf8_lossy(&output.stderr).into_owned();
        text.push_str(&String::from_utf8_lossy(&output.stdout));

        Version::find(&text).ok_or(Error::UnknownVersion { output: text })
    }
}

/// Applies the discovery rules to an explicit path and the value of the environment.
pub(super) fn resolve(explicit: Option<&Path>, environment: Option<OsString>) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_owned();
    }

    match environment {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => PathBuf::from(PROGRAM),
    }
}

/// Turns the error of a process start into the error of this module.
pub(super) fn start_error(path: &Path, source: io::Error) -> Error {
    if source.kind() == io::ErrorKind::NotFound {
        Error::BinaryNotFound {
            path: path.to_owned(),
            source,
        }
    } else {
        Error::Io(source)
    }
}

#[cfg(test)]
mod tests {
    use futures_lite::future::block_on;

    use super::*;

    /// The explicit path wins, then the environment, then the program name.
    #[test]
    fn discovery_order() {
        let explicit = Path::new("/opt/openocd/bin/openocd");
        let environment = Some(OsString::from("/usr/local/bin/openocd"));

        assert_eq!(resolve(Some(explicit), environment.clone()), explicit);
        assert_eq!(
            resolve(None, environment),
            Path::new("/usr/local/bin/openocd")
        );
        assert_eq!(resolve(None, None), Path::new("openocd"));
        assert_eq!(resolve(None, Some(OsString::new())), Path::new("openocd"));
    }

    /// A binary that does not exist gives the typed error with its path.
    #[test]
    fn missing_binary() {
        let binary = OpenOcd::at("/nonexistent/directory/openocd");
        let error = block_on(binary.version()).unwrap_err();

        assert!(
            matches!(&error, Error::BinaryNotFound { path, .. } if path == binary.path()),
            "{error}"
        );
        assert!(std::error::Error::source(&error).is_some());
    }
}
