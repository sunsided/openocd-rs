//! Error type of the config script catalogue.

use std::fmt;
use std::io;
use std::path::PathBuf;

/// A failure while the catalogue reads the search directories or a config script.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The file system reported an error for a file or a directory.
    Io {
        /// The file or directory that caused the error.
        path: PathBuf,
        /// The error from the file system.
        source: io::Error,
    },

    /// A directory is nested deeper below its search directory than the limit permits.
    TooDeep {
        /// The directory that is past the limit.
        path: PathBuf,
        /// The largest permitted number of directory levels below a search directory.
        limit: usize,
    },

    /// The name of a config script or of a directory is not valid UTF-8.
    ///
    /// A script name is text that goes to OpenOCD, thus the catalogue cannot hold it.
    NonUtf8Name {
        /// The file or directory with the name.
        path: PathBuf,
    },
}

impl Error {
    /// Returns a closure that adds `path` to an I/O error.
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(io::Error) -> Self {
        let path = path.into();

        move |source| Self::Io { path, source }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "I/O error for {}: {source}", path.display())
            }
            Self::TooDeep { path, limit } => write!(
                f,
                "the directory {} is deeper than the limit of {limit} levels",
                path.display()
            ),
            Self::NonUtf8Name { path } => {
                write!(f, "the name of {} is not valid UTF-8", path.display())
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
