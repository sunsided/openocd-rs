//! Peripheral registers from CMSIS-SVD files.
//!
//! An SVD file is the description of the peripherals of a chip that the vendor supplies. This
//! module reads an SVD file into a [`Device`] model: peripherals, registers with their
//! absolute addresses and fields with their enumerated values. A tool can then find a register
//! by name or by address, read it through OpenOCD with [`read_register`] and decode the value
//! into fields with [`Register::decode`].
//!
//! ```no_run
//! use openocd::svd::Device;
//!
//! # fn main() -> Result<(), openocd::svd::Error> {
//! let device = Device::load("ATSAMD21G18A.svd".as_ref())?;
//! let did = device.register("DSU.DID").expect("the file has DSU.DID");
//!
//! for field in did.decode(0x1001_0305) {
//!     println!("{} = {:#x}", field.field().name(), field.value());
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # The model
//!
//! - Each `dim` array is expanded. `PORT%s` with `dim` 2 gives `PORT0` and `PORT1`.
//! - Each `derivedFrom` is resolved.
//! - The path of a register is `PERIPH.REG`, or `PERIPH.CLUSTER.REG` for a register in a
//!   cluster. Nested clusters give more parts.
//! - `size`, `access` and `resetValue` come from the register. If the register does not
//!   have them, they come from the cluster, then the peripheral, then the device. Without
//!   any value, the size is 32 bits and the access is read-write, as CMSIS-SVD specifies.
//! - A field without `access` has the access of its register.
//! - Only enumerated values for reads are in the model: sets with `usage` read,
//!   read-write or no `usage`. A set with `usage` write is dropped.
//!
//! The model has no types of `svd-parser` or `svd-rs` in its public API. A new version of
//! these crates is thus not a breaking change of this module.
//!
//! # Read and write
//!
//! [`read_register`] refuses a register that has a `readAction` (on the register or on one
//! of its fields) and a write-only register, unless the caller gives
//! [`ReadPolicy::AllowSideEffects`]. Many SVD files do not have `readAction` for registers
//! with read side effects: for example a data register of a UART, or a flag that a read
//! clears. The SVD file of the SAMD21 has no `readAction` at all. Thus this guard is only as
//! good as the file. This module does not write registers. A write changes the state of
//! the target. It is left for a later change.
//!
//! # Limits
//!
//! An SVD file is untrusted input. These limits apply before each step that they protect:
//!
//! | Limit | Value | Checked |
//! |---|---|---|
//! | File size | [`MAX_FILE_SIZE`] (32 MiB) | before the read and before the parse |
//! | Element depth | [`MAX_DEPTH`] (64) | before the XML parse, with a scan of the text |
//! | XML nodes | [`MAX_NODES`] | by `roxmltree` during the parse |
//! | `dim` and `dimIndex` range | [`MAX_DIM`] | on the XML tree, before the SVD parse |
//! | Expanded elements | [`MAX_ELEMENTS`] | before each expansion |
//! | `derivedFrom` chain | [`MAX_DERIVE_HOPS`] | for each `derivedFrom` |
//!
//! `roxmltree` rejects a DTD, thus there are no entities that expand. Without the depth
//! scan, `roxmltree` 0.20 overflows the stack at a nesting of 1,000,000 elements, and
//! `svd-parser` at 200,000 nested clusters.
//!
//! # Dependencies
//!
//! The XML parse and the SVD elements come from `svd-parser` 0.14 and `svd-rs` 0.14 of the
//! rust-embedded project (MIT OR Apache-2.0, MSRV 1.84). They pull in `roxmltree` (XML,
//! no C code), `regex` (name checks), `anyhow`, `thiserror` and `once_cell`.
//!
//! The expansion of `svd-parser` (feature `expand`) is not used. This module expands the
//! elements itself, for these reasons, each found in a test with `svd-parser` 0.14.10:
//!
//! - It moves the registers of a cluster into the peripheral and renames them to
//!   `CLUSTER_REG`. The path `PERIPH.CLUSTER.REG` is then lost.
//! - A `derivedFrom` cycle that does not include the start element overflows the stack.
//!   It checks only an element that derives from itself.
//! - `addressOffset + i * dimIncrement` in `svd-rs` is not checked. A large increment
//!   panics in a debug build.
//!
//! This module uses only the parse of `svd-parser` and the `derivedFrom` merge of `svd-rs`
//! (`DeriveFrom`). It resolves the `derivedFrom` paths as `svd-parser` 0.14 does.

mod decode;
mod error;
mod expand;
mod index;
mod model;
mod read;
mod scan;

use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use svd_parser::Parse as _;

pub use decode::FieldValue;
pub use error::{Error, ReadError};
pub use model::{Access, Device, EnumeratedValue, Field, Peripheral, ReadAction, Register};
pub use read::{ReadPolicy, read_register};

/// The largest SVD file in bytes: 32 MiB.
///
/// Large SVD files of vendors have a few MiB. The SVD file of the SAMD21G18A has 709 KiB.
pub const MAX_FILE_SIZE: u64 = 32 * 1024 * 1024;

/// The largest depth of XML elements.
///
/// An SVD file without clusters has a depth of about 11. The rest is for nested clusters.
pub const MAX_DEPTH: usize = 64;

/// The largest number of XML nodes (elements, attributes and text) in one file.
pub const MAX_NODES: u32 = 8_000_000;

/// The largest `dim` of one array, and the largest number range of one `dimIndex`.
pub const MAX_DIM: u32 = 65_536;

/// The largest number of elements after the expansion: peripherals, registers, fields
/// and enumerated values together.
pub const MAX_ELEMENTS: usize = 1 << 20;

/// The largest number of `derivedFrom` steps from one element. A longer chain is an error.
pub const MAX_DERIVE_HOPS: usize = 16;

impl Device {
    /// Reads the SVD file at `path`.
    ///
    /// # Errors
    ///
    /// - [`Error::Io`]: the file cannot be read.
    /// - [`Error::TooLarge`]: the file has more than [`MAX_FILE_SIZE`] bytes.
    /// - The errors of [`Device::parse`].
    pub fn load(path: &Path) -> Result<Self, Error> {
        let file = File::open(path).map_err(Error::Io)?;
        let mut bytes = Vec::new();

        // One byte more than the limit shows a file that is too large.
        file.take(MAX_FILE_SIZE.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(Error::Io)?;
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if size > MAX_FILE_SIZE {
            return Err(Error::TooLarge {
                size,
                limit: MAX_FILE_SIZE,
            });
        }

        let text = String::from_utf8(bytes)
            .map_err(|error| Error::Xml(format!("the file is not UTF-8: {error}")))?;

        Self::parse(&text)
    }

    /// Reads an SVD file from its text.
    ///
    /// # Errors
    ///
    /// - [`Error::TooLarge`]: the text has more than [`MAX_FILE_SIZE`] bytes.
    /// - [`Error::TooDeep`]: the elements nest deeper than [`MAX_DEPTH`].
    /// - [`Error::Xml`]: the text is not well-formed XML, has a DTD or has more than
    ///   [`MAX_NODES`] nodes.
    /// - [`Error::DimTooLarge`]: a `dim` or a `dimIndex` range is larger than [`MAX_DIM`].
    /// - [`Error::Svd`]: the XML is not a valid SVD device.
    /// - [`Error::TooManyElements`]: the expansion gives more than [`MAX_ELEMENTS`].
    /// - [`Error::Derive`]: a `derivedFrom` names no element, or its chain is too long.
    /// - [`Error::Address`]: an address or a bit offset does not fit in 64 bits.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let size = u64::try_from(text.len()).unwrap_or(u64::MAX);
        if size > MAX_FILE_SIZE {
            return Err(Error::TooLarge {
                size,
                limit: MAX_FILE_SIZE,
            });
        }

        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        scan::check_depth(text, MAX_DEPTH)?;

        let options = roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_NODES,
        };
        let document = roxmltree::Document::parse_with_options(text, options)
            .map_err(|error| Error::Xml(error.to_string()))?;
        scan::check_dims(&document)?;

        let node = document
            .root()
            .children()
            .find(|node| node.has_tag_name("device"))
            .ok_or_else(|| Error::Svd("the file has no <device> element".to_owned()))?;
        let raw = svd_parser::svd::Device::parse(&node, &svd_parser::Config::default())
            .map_err(|error| Error::Svd(error.to_string()))?;

        expand::device(&raw)
    }
}

#[cfg(test)]
mod tests;
