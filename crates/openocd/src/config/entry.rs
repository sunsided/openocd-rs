//! One config script in the catalogue.

use std::fs;
use std::path::{Path, PathBuf};

use super::Error;
use super::references::references;

/// What a config script describes, as its place in the script tree shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ConfigKind {
    /// An interface script (`interface/...`). It describes an adapter.
    Interface,

    /// A board script (`board/...`). It describes a complete board.
    Board,

    /// A target script (`target/...`). It describes a target.
    Target,

    /// A config script in a different place, for example `chip/...` or `cpld/...`.
    Other,
}

impl ConfigKind {
    /// Returns the kind of the script name `script`.
    ///
    /// The first path component decides. A name without a directory is
    /// [`ConfigKind::Other`].
    #[must_use]
    pub fn of(script: &str) -> Self {
        match script.split_once('/') {
            Some(("interface", _)) => Self::Interface,
            Some(("board", _)) => Self::Board,
            Some(("target", _)) => Self::Target,
            _ => Self::Other,
        }
    }
}

/// One config script that a [`Catalogue`](super::Catalogue) found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigEntry {
    /// The kind, derived from `name`.
    kind: ConfigKind,

    /// The script name relative to its search directory, with forward slashes.
    name: String,

    /// The absolute path of the file.
    path: PathBuf,
}

impl ConfigEntry {
    /// Makes the entry for the script name `name` whose file is at `path`.
    pub(crate) fn new(name: String, path: PathBuf) -> Self {
        Self {
            kind: ConfigKind::of(&name),
            name,
            path,
        }
    }

    /// Returns what the config script describes.
    #[must_use]
    pub const fn kind(&self) -> ConfigKind {
        self.kind
    }

    /// Returns the script name as the option `-f` and the Tcl command `find` take it.
    ///
    /// The name is relative to a search directory and has forward slashes on each
    /// platform, for example `interface/ftdi/olimex-arm-usb-ocd.cfg`.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the absolute path of the file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the file name without directories and without `.cfg`.
    ///
    /// For `board/stm32f3discovery.cfg` this is `stm32f3discovery`. Short names are not
    /// unique in a catalogue.
    #[must_use]
    pub fn short_name(&self) -> &str {
        let file = self.name.rsplit('/').next().unwrap_or(&self.name);

        file.strip_suffix(".cfg").unwrap_or(file)
    }

    /// Reads the config script and returns the script names that it pulls in.
    ///
    /// This is [`references`] on the text of the file: a hint from the text, not an
    /// evaluation. Bytes that are not valid UTF-8 become replacement characters.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the file cannot be read.
    pub fn references(&self) -> Result<Vec<String>, Error> {
        let bytes = fs::read(&self.path).map_err(Error::io(&self.path))?;

        Ok(references(&String::from_utf8_lossy(&bytes)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testdir::TestDir;
    use super::*;

    /// The first path component gives the kind.
    #[test]
    fn kind_from_first_component() {
        assert_eq!(
            ConfigKind::of("interface/stlink.cfg"),
            ConfigKind::Interface
        );
        assert_eq!(
            ConfigKind::of("interface/ftdi/olimex-arm-usb-ocd.cfg"),
            ConfigKind::Interface
        );
        assert_eq!(ConfigKind::of("board/x.cfg"), ConfigKind::Board);
        assert_eq!(ConfigKind::of("target/x.cfg"), ConfigKind::Target);
        assert_eq!(ConfigKind::of("chip/st/x.cfg"), ConfigKind::Other);
        assert_eq!(ConfigKind::of("board.cfg"), ConfigKind::Other);
        assert_eq!(ConfigKind::of("cpld/board/x.cfg"), ConfigKind::Other);
    }

    /// The short name has no directory and no extension.
    #[test]
    fn short_name() {
        let nested = ConfigEntry::new("interface/ftdi/a.b.cfg".to_owned(), PathBuf::new());
        let plain = ConfigEntry::new("openocd.cfg".to_owned(), PathBuf::new());

        assert_eq!(nested.short_name(), "a.b");
        assert_eq!(plain.short_name(), "openocd");
    }

    /// The entry reads its file, also when the file has bytes that are not UTF-8.
    #[test]
    fn references_from_file() {
        let dir = TestDir::new();
        let path = dir.write("board/x.cfg", "");
        fs::write(&path, b"# \xb5C\nsource [find target/a.cfg]\n").unwrap();

        let entry = ConfigEntry::new("board/x.cfg".to_owned(), path);

        assert_eq!(entry.references().unwrap(), ["target/a.cfg"]);
    }

    /// A file that does not exist gives an I/O error with its path.
    #[test]
    fn references_of_missing_file() {
        let dir = TestDir::new();
        let path = dir.path().join("none.cfg");
        let entry = ConfigEntry::new("none.cfg".to_owned(), path.clone());

        let error = entry.references().unwrap_err();

        assert!(matches!(&error, Error::Io { path: failed, .. } if *failed == path));
        assert!(
            error.to_string().contains("none.cfg"),
            "the text has the path"
        );
    }
}
