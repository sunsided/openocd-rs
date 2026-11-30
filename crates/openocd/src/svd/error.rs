//! Error types of the SVD module.

use std::fmt;

use crate::client;

/// A failure to read an SVD file into a [`Device`](super::Device).
///
/// The variants carry text, not the error types of the SVD and XML crates. A new version of
/// these crates thus does not change this type.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The file cannot be read.
    Io(std::io::Error),

    /// The file is larger than the limit.
    TooLarge {
        /// The size of the file in bytes. A file that is read stops at `limit + 1`.
        size: u64,
        /// The limit in bytes.
        limit: u64,
    },

    /// The XML elements nest deeper than the limit.
    TooDeep {
        /// The largest permitted depth.
        limit: usize,
    },

    /// The text is not well-formed XML, or the XML parser refuses it.
    Xml(String),

    /// A `dim` or a `dimIndex` range is larger than the limit.
    DimTooLarge {
        /// The text of the element.
        text: String,
        /// The largest permitted value.
        limit: u32,
    },

    /// The XML is not a valid SVD device.
    Svd(String),

    /// The expansion of the arrays gives more elements than the limit.
    TooManyElements {
        /// The largest permitted number of elements.
        limit: usize,
    },

    /// A `derivedFrom` names no element, or the chain of `derivedFrom` is too long.
    Derive(String),

    /// An address or a bit offset does not fit in 64 bits.
    Address(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "cannot read the SVD file: {error}"),
            Self::TooLarge { size, limit } => write!(
                f,
                "the SVD file has more than {limit} bytes (at least {size} bytes)"
            ),
            Self::TooDeep { limit } => {
                write!(f, "the XML elements nest deeper than {limit} levels")
            }
            Self::Xml(text) => write!(f, "XML error: {text}"),
            Self::DimTooLarge { text, limit } => {
                write!(f, "the array size {text:?} is larger than {limit}")
            }
            Self::Svd(text) => write!(f, "SVD error: {text}"),
            Self::TooManyElements { limit } => {
                write!(f, "the expanded device has more than {limit} elements")
            }
            Self::Derive(text) => write!(f, "derivedFrom error: {text}"),
            Self::Address(text) => write!(f, "address overflow: {text}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

/// A failure to read a register through OpenOCD.
#[derive(Debug)]
#[non_exhaustive]
pub enum ReadError {
    /// A read of the register has side effects (`readAction`), and the policy refuses it.
    SideEffects,

    /// The register is write-only, and the policy refuses it.
    WriteOnly,

    /// The register size is not 8, 16, 32 or 64 bits.
    Size(u32),

    /// OpenOCD gave no value.
    NoValue,

    /// The read through OpenOCD failed.
    Client(client::Error),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SideEffects => {
                f.write_str("a read of this register has side effects (readAction)")
            }
            Self::WriteOnly => f.write_str("the register is write-only"),
            Self::Size(bits) => write!(f, "cannot read a register of {bits} bits"),
            Self::NoValue => f.write_str("OpenOCD gave no value"),
            Self::Client(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Client(error) => Some(error),
            _ => None,
        }
    }
}

impl From<client::Error> for ReadError {
    fn from(error: client::Error) -> Self {
        Self::Client(error)
    }
}
