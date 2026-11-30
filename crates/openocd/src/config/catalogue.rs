//! Walk over the search directories that collects the config scripts.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{self, Path, PathBuf};

use super::{ConfigEntry, ConfigKind, Error, SearchPath};

/// The largest number of directory levels below a search directory that a scan enters.
///
/// The script tree of OpenOCD 0.12.0 has two levels (`interface/ftdi/`).
pub const MAX_DEPTH: usize = 16;

/// The config scripts that OpenOCD can find through one [`SearchPath`].
///
/// The catalogue is a snapshot of the file system at the time of [`Catalogue::scan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalogue {
    /// The entries, sorted by script name in byte order. Each script name is unique.
    entries: Vec<ConfigEntry>,
}

impl Catalogue {
    /// Walks all directories of `search_path` and collects the config scripts.
    ///
    /// - Only files with the extension `.cfg` are config scripts. The script tree of
    ///   OpenOCD also has `*.tcl` helper files and one `.txt` file. They are left out.
    /// - Shadowing: if two search directories have the same script name, the entry of
    ///   the earlier directory wins, as with [`SearchPath::find`]. The catalogue does not
    ///   know the current directory, which `find` tries first.
    /// - Order: the entries are sorted by script name in byte order.
    /// - A search directory that does not exist, is not a directory or has an empty name
    ///   is skipped.
    /// - The scan follows symbolic links. A linked directory is listed below the name of
    ///   the link too, as `find` resolves that name. The scan does not enter a link that
    ///   points to the directory itself or to a directory above it, thus a loop of links
    ///   ends. It skips a link whose target does not exist.
    ///
    /// The scan stops at the first error and returns it. It does not return a part of
    /// the catalogue, because a caller could take the part for the complete list.
    ///
    /// # Errors
    ///
    /// - [`Error::Io`] when a directory or a file inside a search directory cannot be
    ///   read.
    /// - [`Error::TooDeep`] when a directory is more than [`MAX_DEPTH`] levels below its
    ///   search directory.
    /// - [`Error::NonUtf8Name`] when the name of a config script or of a directory is not
    ///   valid UTF-8.
    pub fn scan(search_path: &SearchPath) -> Result<Self, Error> {
        let mut found = BTreeMap::new();

        for dir in search_path {
            Walk::new(&mut found).run(dir)?;
        }

        let entries = found
            .into_iter()
            .map(|(name, path)| ConfigEntry::new(name, path))
            .collect();

        Ok(Self { entries })
    }

    /// Returns all entries, sorted by script name.
    #[must_use]
    pub fn entries(&self) -> &[ConfigEntry] {
        &self.entries
    }

    /// Returns the entry with the exact script name `script`.
    #[must_use]
    pub fn get(&self, script: &str) -> Option<&ConfigEntry> {
        let index = self
            .entries
            .binary_search_by(|entry| entry.name().cmp(script))
            .ok()?;

        self.entries.get(index)
    }

    /// Iterates over the entries of one kind, sorted by script name.
    pub fn of_kind(&self, kind: ConfigKind) -> impl Iterator<Item = &ConfigEntry> {
        self.entries
            .iter()
            .filter(move |entry| entry.kind() == kind)
    }

    /// Iterates over the entries whose script name contains `needle`.
    ///
    /// The comparison ignores case. An empty `needle` matches all entries. To filter by
    /// kind too, add `.filter(|entry| entry.kind() == kind)`.
    pub fn search<'a>(&'a self, needle: &str) -> impl Iterator<Item = &'a ConfigEntry> + use<'a> {
        let needle = needle.to_lowercase();

        self.entries
            .iter()
            .filter(move |entry| entry.name().to_lowercase().contains(&needle))
    }
}

/// One directory that the walk must read.
#[derive(Debug)]
struct Level {
    /// The absolute path of the directory.
    dir: PathBuf,

    /// The script name of the directory with a `/` at the end. Empty for the search
    /// directory itself.
    prefix: String,

    /// The resolved paths of the search directory, of the directories between it and
    /// this directory, and of this directory. Never empty.
    ///
    /// The number of items less one is the number of levels below the search directory.
    /// It is never larger than [`MAX_DEPTH`].
    ancestors: Vec<PathBuf>,
}

/// The state of the walk over one search directory.
#[derive(Debug)]
struct Walk<'a> {
    /// Script names and file paths from this and all earlier search directories.
    found: &'a mut BTreeMap<String, PathBuf>,

    /// The directories that the walk must read. It replaces recursion.
    stack: Vec<Level>,
}

impl<'a> Walk<'a> {
    /// Makes a walk that adds its scripts to `found`.
    fn new(found: &'a mut BTreeMap<String, PathBuf>) -> Self {
        Self {
            found,
            stack: Vec::new(),
        }
    }

    /// Walks the search directory `dir` and all directories below it.
    fn run(mut self, dir: &Path) -> Result<(), Error> {
        if dir.as_os_str().is_empty() || !dir.is_dir() {
            return Ok(());
        }

        let root = path::absolute(dir).map_err(Error::io(dir))?;
        let ancestors = vec![resolved(&root)?];
        self.stack.push(Level {
            dir: root,
            prefix: String::new(),
            ancestors,
        });

        while let Some(level) = self.stack.pop() {
            for child in sorted_children(&level.dir)? {
                self.visit(&level, child)?;
            }
        }

        Ok(())
    }

    /// Handles the directory entry `child` of `level`.
    ///
    /// A directory goes on the stack and a `.cfg` file goes into the result. All other
    /// entries have no effect.
    fn visit(&mut self, level: &Level, child: PathBuf) -> Result<(), Error> {
        let metadata = match fs::metadata(&child) {
            Ok(metadata) => metadata,
            // A link without a target, or an entry that someone removed after the read.
            Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(source) => return Err(Error::io(child)(source)),
        };

        if metadata.is_dir() {
            self.enter(level, child)
        } else if metadata.is_file() && child.extension() == Some(OsStr::new("cfg")) {
            let name = script_name(level, &child)?;

            // An earlier search directory shadows this one.
            self.found.entry(name).or_insert(child);

            Ok(())
        } else {
            Ok(())
        }
    }

    /// Puts the directory `dir` of `level` on the stack.
    ///
    /// A link to `level` or to a directory above it would be a loop. The walk does not
    /// enter such a directory.
    fn enter(&mut self, level: &Level, dir: PathBuf) -> Result<(), Error> {
        let target = resolved(&dir)?;

        if level.ancestors.contains(&target) {
            return Ok(());
        }

        if level.ancestors.len() > MAX_DEPTH {
            return Err(Error::TooDeep {
                path: dir,
                limit: MAX_DEPTH,
            });
        }

        let mut prefix = script_name(level, &dir)?;
        prefix.push('/');

        let mut ancestors = level.ancestors.clone();
        ancestors.push(target);

        self.stack.push(Level {
            dir,
            prefix,
            ancestors,
        });

        Ok(())
    }
}

/// Returns the script name of the entry `child` of `level`.
fn script_name(level: &Level, child: &Path) -> Result<String, Error> {
    let name = child
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| Error::NonUtf8Name {
            path: child.to_path_buf(),
        })?;

    Ok(format!("{}{name}", level.prefix))
}

/// Returns `path` with all symbolic links resolved.
fn resolved(path: &Path) -> Result<PathBuf, Error> {
    fs::canonicalize(path).map_err(Error::io(path))
}

/// Returns the paths of the entries of `dir`, sorted.
///
/// The sort makes the walk independent of the order that the file system gives.
fn sorted_children(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut children = Vec::new();

    for entry in fs::read_dir(dir).map_err(Error::io(dir))? {
        children.push(entry.map_err(Error::io(dir))?.path());
    }

    children.sort();

    Ok(children)
}

#[cfg(test)]
mod tests {
    use super::super::testdir::TestDir;
    use super::*;

    /// Returns the script names of `entries`.
    fn names<'a>(entries: impl IntoIterator<Item = &'a ConfigEntry>) -> Vec<&'a str> {
        entries.into_iter().map(ConfigEntry::name).collect()
    }

    /// Makes a tree with each kind, a nested directory and files that are no scripts.
    fn sample_tree() -> TestDir {
        let dir = TestDir::new();

        dir.write("target/stm32f3x.cfg", "");
        dir.write("board/STM32F3Discovery.cfg", "");
        dir.write("interface/stlink.cfg", "");
        dir.write("interface/ftdi/olimex-arm-usb-ocd.cfg", "");
        dir.write("chip/st/stm32/stm32.tcl", "");
        dir.write("cpld/xilinx-xc6s.cfg", "");
        dir.write("mem_helper.tcl", "");
        dir.write("target/readme.txt", "");
        dir.write("target/backup.cfg.bak", "");

        dir
    }

    /// The scan finds the `.cfg` files in nested directories, sorted by script name.
    #[test]
    fn scan_finds_cfg_files_only() {
        let dir = sample_tree();

        let catalogue = Catalogue::scan(&SearchPath::new([dir.path()])).unwrap();

        assert_eq!(
            names(catalogue.entries()),
            [
                "board/STM32F3Discovery.cfg",
                "cpld/xilinx-xc6s.cfg",
                "interface/ftdi/olimex-arm-usb-ocd.cfg",
                "interface/stlink.cfg",
                "target/stm32f3x.cfg",
            ]
        );
    }

    /// An entry has its kind, the absolute path of its file and a short name.
    #[test]
    fn entry_fields() {
        let dir = sample_tree();
        let catalogue = Catalogue::scan(&SearchPath::new([dir.path()])).unwrap();

        let entry = catalogue
            .get("interface/ftdi/olimex-arm-usb-ocd.cfg")
            .unwrap();

        assert_eq!(entry.kind(), ConfigKind::Interface);
        assert_eq!(entry.short_name(), "olimex-arm-usb-ocd");
        assert!(entry.path().is_absolute(), "the path is absolute");
        assert_eq!(
            entry.path(),
            dir.path().join("interface/ftdi/olimex-arm-usb-ocd.cfg")
        );
        assert!(catalogue.get("interface/ftdi").is_none(), "no directory");
        assert_eq!(
            catalogue.get("cpld/xilinx-xc6s.cfg").unwrap().kind(),
            ConfigKind::Other
        );
    }

    /// The earlier search directory wins. Missing and empty directories are skipped.
    #[test]
    fn earlier_directory_shadows_later() {
        let first = TestDir::new();
        let second = TestDir::new();
        let expected = first.write("board/both.cfg", "");
        second.write("board/both.cfg", "");
        second.write("board/second.cfg", "");

        let search_path = SearchPath::new([
            first.path().join("missing"),
            PathBuf::new(),
            first.path().to_path_buf(),
            second.path().to_path_buf(),
        ]);
        let catalogue = Catalogue::scan(&search_path).unwrap();

        assert_eq!(
            names(catalogue.entries()),
            ["board/both.cfg", "board/second.cfg"]
        );
        assert_eq!(catalogue.get("board/both.cfg").unwrap().path(), expected);
        assert_eq!(
            search_path.find("board/both.cfg").unwrap(),
            expected,
            "find agrees"
        );
    }

    /// The kind filter gives the entries of that kind only.
    #[test]
    fn filter_by_kind() {
        let dir = sample_tree();
        let catalogue = Catalogue::scan(&SearchPath::new([dir.path()])).unwrap();

        assert_eq!(
            names(catalogue.of_kind(ConfigKind::Interface)),
            [
                "interface/ftdi/olimex-arm-usb-ocd.cfg",
                "interface/stlink.cfg"
            ]
        );
        assert_eq!(
            names(catalogue.of_kind(ConfigKind::Other)),
            ["cpld/xilinx-xc6s.cfg"]
        );
    }

    /// The search ignores case in the needle and in the script name.
    #[test]
    fn search_ignores_case() {
        let dir = sample_tree();
        let catalogue = Catalogue::scan(&SearchPath::new([dir.path()])).unwrap();

        assert_eq!(
            names(catalogue.search("stm32F3")),
            ["board/STM32F3Discovery.cfg", "target/stm32f3x.cfg"]
        );
        assert_eq!(
            names(
                catalogue
                    .search("STM32f3")
                    .filter(|entry| entry.kind() == ConfigKind::Target)
            ),
            ["target/stm32f3x.cfg"]
        );
        assert_eq!(catalogue.search("").count(), 5);
        assert_eq!(catalogue.search("nrf52").count(), 0);
    }

    /// A directory at the depth limit is read. A deeper directory is an error.
    #[test]
    fn depth_limit() {
        let dir = TestDir::new();
        let at_limit = "d/".repeat(MAX_DEPTH);
        dir.write(&format!("{at_limit}x.cfg"), "");
        let search_path = SearchPath::new([dir.path()]);

        let catalogue = Catalogue::scan(&search_path).unwrap();
        assert_eq!(catalogue.entries().len(), 1);

        dir.write(&format!("{at_limit}d/y.cfg"), "");
        let error = Catalogue::scan(&search_path).unwrap_err();

        assert!(matches!(
            error,
            Error::TooDeep {
                limit: MAX_DEPTH,
                ..
            }
        ));
        assert!(
            error.to_string().contains("16 levels"),
            "the text has the limit"
        );
    }

    /// A loop of symbolic links ends. Links to a file and to a directory give entries.
    ///
    /// The directory link `aaa` sorts before its target `ftdi`. Both names stay.
    #[cfg(unix)]
    #[test]
    fn symlinks() {
        use std::os::unix::fs::symlink;

        let dir = TestDir::new();
        let real = dir.write("target/real.cfg", "");
        dir.write("interface/ftdi/x.cfg", "");
        symlink(dir.path(), dir.path().join("target/loop")).unwrap();
        symlink(dir.path().join("target"), dir.path().join("target/self")).unwrap();
        symlink(&real, dir.path().join("target/alias.cfg")).unwrap();
        symlink("ftdi", dir.path().join("interface/aaa")).unwrap();
        symlink(
            dir.path().join("none"),
            dir.path().join("target/dangling.cfg"),
        )
        .unwrap();

        let catalogue = Catalogue::scan(&SearchPath::new([dir.path()])).unwrap();

        assert_eq!(
            names(catalogue.entries()),
            [
                "interface/aaa/x.cfg",
                "interface/ftdi/x.cfg",
                "target/alias.cfg",
                "target/real.cfg"
            ]
        );
    }

    /// Two directories that link to each other end the walk without an error.
    #[cfg(unix)]
    #[test]
    fn mutual_symlinks() {
        use std::os::unix::fs::symlink;

        let dir = TestDir::new();
        dir.write("a/x.cfg", "");
        dir.write("b/y.cfg", "");
        symlink(dir.path().join("b"), dir.path().join("a/to_b")).unwrap();
        symlink(dir.path().join("a"), dir.path().join("b/to_a")).unwrap();

        let catalogue = Catalogue::scan(&SearchPath::new([dir.path()])).unwrap();

        assert_eq!(
            names(catalogue.entries()),
            ["a/to_b/y.cfg", "a/x.cfg", "b/to_a/x.cfg", "b/y.cfg"]
        );
    }

    /// A directory that the process cannot read makes the scan fail with its path.
    #[cfg(unix)]
    #[test]
    fn unreadable_directory_is_an_error() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TestDir::new();
        dir.write("target/secret/x.cfg", "");
        let secret = dir.path().join("target/secret");
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();

        let result = Catalogue::scan(&SearchPath::new([dir.path()]));
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o755)).unwrap();

        // The user root can read each directory, thus the scan can pass there.
        if let Err(error) = result {
            assert!(matches!(error, Error::Io { path, .. } if path == secret));
        }
    }

    /// The script tree of an installed OpenOCD has the STM32F3 Discovery board script.
    ///
    /// The test needs `/usr/share/openocd/scripts`. Without this directory it passes and
    /// checks nothing. It does not use the environment, thus no user directory can shadow
    /// an entry.
    #[test]
    fn real_script_tree() {
        let scripts = Path::new("/usr/share/openocd/scripts");

        if !scripts.is_dir() {
            return;
        }

        let catalogue = Catalogue::scan(&SearchPath::new([scripts])).unwrap();
        let board = catalogue.get("board/stm32f3discovery.cfg").unwrap();

        assert!(!catalogue.entries().is_empty(), "the tree has scripts");
        assert_eq!(board.kind(), ConfigKind::Board);
        assert_eq!(board.short_name(), "stm32f3discovery");
        assert_eq!(
            board.references().unwrap(),
            ["interface/stlink.cfg", "target/stm32f3x.cfg"]
        );
        assert!(
            catalogue.of_kind(ConfigKind::Interface).count() > 0,
            "has interface scripts"
        );
        assert!(
            catalogue.of_kind(ConfigKind::Target).count() > 0,
            "has target scripts"
        );

        for entry in catalogue.entries() {
            entry.references().unwrap();
        }
    }
}
