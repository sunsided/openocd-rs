//! The ordered list of directories in which OpenOCD looks for config scripts.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::slice;

/// Relative path from the directory of the OpenOCD binary to its data directory.
///
/// The build of OpenOCD sets this value. This is the value of the usual installation
/// layout (`<prefix>/bin` and `<prefix>/share/openocd`).
const BIN_TO_DATA: &str = "/../share/openocd";

/// The operating system family that selects the user directories of OpenOCD.
///
/// OpenOCD selects the family at build time. This type makes it an input, so that each
/// family can be computed on each host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Platform {
    /// Linux, the BSDs and other Unix systems. Verified with OpenOCD 0.12.0 on Linux.
    Unix,

    /// macOS. From the source, not tested.
    MacOs,

    /// Windows. From the source, not tested.
    Windows,
}

impl Platform {
    /// Returns the family of the system for which this crate was built.
    #[must_use]
    pub const fn host() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Unix
        }
    }
}

/// The inputs from which OpenOCD computes its default search directories.
///
/// A variable that is not set is `None`. A variable that is set but empty is an empty
/// string. OpenOCD uses an empty value as it is, and [`SearchPath::defaults`] does the
/// same.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Environment {
    /// The operating system family.
    pub platform: Platform,

    /// The value of `OPENOCD_SCRIPTS`: one directory that comes before all other defaults.
    pub openocd_scripts: Option<OsString>,

    /// The value of `HOME`. OpenOCD reads it on each platform, Windows included.
    pub home: Option<OsString>,

    /// The value of `XDG_CONFIG_HOME`. If set, it replaces `$HOME/.config`.
    pub xdg_config_home: Option<OsString>,

    /// The value of `APPDATA`. Only [`Platform::Windows`] uses it.
    pub appdata: Option<OsString>,
}

impl Environment {
    /// Makes the inputs for `platform` with no variable set.
    #[must_use]
    pub const fn new(platform: Platform) -> Self {
        Self {
            platform,
            openocd_scripts: None,
            home: None,
            xdg_config_home: None,
            appdata: None,
        }
    }

    /// Reads the inputs from the environment of this process, for the host platform.
    #[must_use]
    pub fn from_process() -> Self {
        Self {
            platform: Platform::host(),
            openocd_scripts: env::var_os("OPENOCD_SCRIPTS"),
            home: env::var_os("HOME"),
            xdg_config_home: env::var_os("XDG_CONFIG_HOME"),
            appdata: env::var_os("APPDATA"),
        }
    }
}

/// The ordered list of directories in which OpenOCD looks for config scripts.
///
/// The [module docs](super) give the order that OpenOCD uses and how it was verified. A
/// directory that does not exist stays in the list. A search skips it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPath {
    /// The search directories. An earlier directory wins.
    dirs: Vec<PathBuf>,

    /// The number of directories at the start of `dirs` that came from `-s` options.
    ///
    /// Never larger than the length of `dirs`.
    script_dirs: usize,
}

impl SearchPath {
    /// Makes a search path from an explicit list of directories, in search order.
    pub fn new<I>(dirs: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<PathBuf>,
    {
        Self {
            dirs: dirs.into_iter().map(Into::into).collect(),
            script_dirs: 0,
        }
    }

    /// Computes the default search directories of the OpenOCD binary at `openocd`.
    ///
    /// `openocd` is the path of the binary file. This function does not look for a name
    /// in `PATH`: the name `openocd` alone gives directories relative to the current
    /// directory.
    ///
    /// The result is the list of an OpenOCD that runs without `-s` options. This function
    /// only builds paths. It does not read the environment and does not touch the file
    /// system. Thus it does not resolve a symbolic link to the binary: give the resolved
    /// path, or use [`SearchPath::from_env`].
    #[must_use]
    pub fn defaults(openocd: &Path, environment: &Environment) -> Self {
        let mut dirs = Vec::new();

        dirs.extend(environment.openocd_scripts.as_deref().map(PathBuf::from));
        push_user_dirs(environment, &mut dirs);

        let bindir = match openocd.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.as_os_str(),
            _ => OsStr::new("."),
        };

        let data = concat(bindir, BIN_TO_DATA);
        dirs.push(concat(data.as_os_str(), "/site"));
        dirs.push(concat(data.as_os_str(), "/scripts"));

        Self {
            dirs,
            script_dirs: 0,
        }
    }

    /// Computes the default search directories from the environment of this process.
    ///
    /// This is [`SearchPath::defaults`] with [`Environment::from_process`]. On all
    /// platforms but Windows it first resolves symbolic links to the binary. OpenOCD
    /// does the same on Linux (verified) and on macOS (from the source, not tested). If
    /// that fails, for example because the binary does not exist, it uses `openocd` as
    /// it is.
    #[must_use]
    pub fn from_env(openocd: &Path) -> Self {
        let resolved = if cfg!(windows) {
            None
        } else {
            fs::canonicalize(openocd).ok()
        };

        Self::defaults(
            resolved.as_deref().unwrap_or(openocd),
            &Environment::from_process(),
        )
    }

    /// Adds the directories of `-s <dir>` options, in the order of the command line.
    ///
    /// OpenOCD searches the `-s` directories before all default directories. A second
    /// call puts its directories after the `-s` directories of the first call.
    #[must_use]
    pub fn with_script_dirs<I>(mut self, dirs: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<PathBuf>,
    {
        let defaults = self.dirs.split_off(self.script_dirs.min(self.dirs.len()));

        self.dirs.extend(dirs.into_iter().map(Into::into));
        self.script_dirs = self.dirs.len();
        self.dirs.extend(defaults);

        self
    }

    /// Iterates over the search directories in search order.
    pub fn iter(&self) -> slice::Iter<'_, PathBuf> {
        self.dirs.iter()
    }

    /// Resolves the script name `script` to a file, as the Tcl command `find` does.
    ///
    /// If `script` exists as given (an absolute path, or a path relative to the current
    /// directory), the result is `script` without a change. If not, the result is
    /// `<dir>/<script>` for the first search directory that has this file. The result is
    /// `None` if no such file exists.
    ///
    /// One difference to OpenOCD: on Linux, OpenOCD also accepts a name that is a
    /// directory. This function accepts files only.
    #[must_use]
    pub fn find(&self, script: &str) -> Option<PathBuf> {
        if Path::new(script).is_file() {
            return Some(PathBuf::from(script));
        }

        self.dirs
            .iter()
            .map(|dir| in_dir(dir, script))
            .find(|path| path.is_file())
    }
}

impl<'a> IntoIterator for &'a SearchPath {
    type Item = &'a PathBuf;
    type IntoIter = slice::Iter<'a, PathBuf>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Adds the directories that depend on the user to `dirs`, in the order of OpenOCD.
///
/// This is the function `add_user_dirs` of OpenOCD.
fn push_user_dirs(environment: &Environment, dirs: &mut Vec<PathBuf>) {
    let home = environment.home.as_deref();

    match (environment.platform, environment.appdata.as_deref(), home) {
        (Platform::Windows, Some(appdata), _) => dirs.push(concat(appdata, "/OpenOCD")),
        (Platform::MacOs, _, Some(home)) => {
            dirs.push(concat(home, "/Library/Preferences/org.openocd"));
        }
        _ => {}
    }

    if let Some(xdg_config_home) = environment.xdg_config_home.as_deref() {
        dirs.push(concat(xdg_config_home, "/openocd"));
    } else if let Some(home) = home {
        dirs.push(concat(home, "/.config/openocd"));
    }

    dirs.extend(home.map(|home| concat(home, "/.openocd")));
}

/// Returns `base` with `suffix` appended as text.
///
/// OpenOCD builds its paths with `"%s/..."`. [`Path::join`] gives a different result for
/// an empty base, thus this function does not use it.
fn concat(base: &OsStr, suffix: &str) -> PathBuf {
    let mut path = base.to_os_string();
    path.push(suffix);

    PathBuf::from(path)
}

/// Returns `<dir>/<script>`, built as text in the way of OpenOCD.
fn in_dir(dir: &Path, script: &str) -> PathBuf {
    let mut path = dir.as_os_str().to_os_string();
    path.push("/");
    path.push(script);

    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::super::testdir::TestDir;
    use super::*;

    /// Returns the directories of `search_path` as text.
    fn listed(search_path: &SearchPath) -> Vec<String> {
        search_path
            .iter()
            .map(|dir| dir.to_str().unwrap().to_owned())
            .collect()
    }

    /// Returns inputs for `platform` with `HOME` set to `/home/u`.
    fn with_home(platform: Platform) -> Environment {
        let mut environment = Environment::new(platform);
        environment.home = Some("/home/u".into());

        environment
    }

    /// Without other variables, the order is the one that OpenOCD 0.12.0 logs on Linux.
    #[test]
    fn default_order_on_unix() {
        let search_path =
            SearchPath::defaults(Path::new("/usr/bin/openocd"), &with_home(Platform::Unix));

        assert_eq!(
            listed(&search_path),
            [
                "/home/u/.config/openocd",
                "/home/u/.openocd",
                "/usr/bin/../share/openocd/site",
                "/usr/bin/../share/openocd/scripts",
            ]
        );
    }

    /// `OPENOCD_SCRIPTS` comes first and `XDG_CONFIG_HOME` replaces `$HOME/.config`.
    #[test]
    fn openocd_scripts_and_xdg_config_home() {
        let mut environment = with_home(Platform::Unix);
        environment.openocd_scripts = Some("/tmp/envdir".into());
        environment.xdg_config_home = Some("/tmp/xdg".into());

        let search_path = SearchPath::defaults(Path::new("/usr/bin/openocd"), &environment);

        assert_eq!(
            listed(&search_path),
            [
                "/tmp/envdir",
                "/tmp/xdg/openocd",
                "/home/u/.openocd",
                "/usr/bin/../share/openocd/site",
                "/usr/bin/../share/openocd/scripts",
            ]
        );
    }

    /// Without `HOME`, only `XDG_CONFIG_HOME` gives a user directory.
    #[test]
    fn no_home() {
        let mut environment = Environment::new(Platform::Unix);
        let binary = Path::new("/usr/bin/openocd");

        assert_eq!(SearchPath::defaults(binary, &environment).iter().len(), 2);

        environment.xdg_config_home = Some("/tmp/xdg".into());
        let search_path = SearchPath::defaults(binary, &environment);

        assert_eq!(listed(&search_path).first().unwrap(), "/tmp/xdg/openocd");
        assert_eq!(search_path.iter().len(), 3);
    }

    /// Variables that are set but empty go into the paths as they are, as in OpenOCD.
    #[test]
    fn empty_variables_are_used_as_they_are() {
        let mut environment = with_home(Platform::Unix);
        environment.openocd_scripts = Some(OsString::new());
        environment.xdg_config_home = Some(OsString::new());

        let search_path = SearchPath::defaults(Path::new("/usr/bin/openocd"), &environment);

        assert_eq!(
            listed(&search_path).get(..3).unwrap(),
            ["", "/openocd", "/home/u/.openocd"]
        );
    }

    /// macOS has the preferences directory before the XDG directory.
    #[test]
    fn default_order_on_macos() {
        let search_path = SearchPath::defaults(
            Path::new("/opt/homebrew/bin/openocd"),
            &with_home(Platform::MacOs),
        );

        assert_eq!(
            listed(&search_path),
            [
                "/home/u/Library/Preferences/org.openocd",
                "/home/u/.config/openocd",
                "/home/u/.openocd",
                "/opt/homebrew/bin/../share/openocd/site",
                "/opt/homebrew/bin/../share/openocd/scripts",
            ]
        );
    }

    /// Windows has `%APPDATA%/OpenOCD` first and uses `HOME` too, if it is set.
    #[test]
    fn default_order_on_windows() {
        let mut environment = with_home(Platform::Windows);
        environment.appdata = Some("C:/Users/u/AppData/Roaming".into());

        let search_path = SearchPath::defaults(Path::new("C:/oo/bin/openocd.exe"), &environment);

        assert_eq!(
            listed(&search_path),
            [
                "C:/Users/u/AppData/Roaming/OpenOCD",
                "/home/u/.config/openocd",
                "/home/u/.openocd",
                "C:/oo/bin/../share/openocd/site",
                "C:/oo/bin/../share/openocd/scripts",
            ]
        );
    }

    /// `APPDATA` has no effect on other platforms.
    #[test]
    fn appdata_only_on_windows() {
        let mut environment = Environment::new(Platform::Unix);
        environment.appdata = Some("C:/Users/u/AppData/Roaming".into());

        let search_path = SearchPath::defaults(Path::new("/usr/bin/openocd"), &environment);

        assert_eq!(search_path.iter().len(), 2);
    }

    /// A binary path without a directory gives directories relative to `.`.
    #[test]
    fn binary_without_directory() {
        let search_path =
            SearchPath::defaults(Path::new("openocd"), &Environment::new(Platform::Unix));

        assert_eq!(
            listed(&search_path),
            ["./../share/openocd/site", "./../share/openocd/scripts"]
        );
    }

    /// The convenience function ends with the two data directories.
    #[test]
    fn from_env_ends_with_data_directories() {
        let search_path = SearchPath::from_env(Path::new("/no/such/bin/openocd"));
        let dirs = listed(&search_path);

        assert!(
            dirs.ends_with(&[
                "/no/such/bin/../share/openocd/site".to_owned(),
                "/no/such/bin/../share/openocd/scripts".to_owned(),
            ]),
            "the data directories are last: {dirs:?}"
        );
    }

    /// `-s` directories go before the defaults, and a second call keeps the order.
    #[test]
    fn script_dirs_go_first_in_order() {
        let search_path = SearchPath::new(["/default/a", "/default/b"])
            .with_script_dirs(["/tmp/x", "/tmp/y"])
            .with_script_dirs(["/tmp/z"]);

        assert_eq!(
            listed(&search_path),
            ["/tmp/x", "/tmp/y", "/tmp/z", "/default/a", "/default/b"]
        );
    }

    /// The loop over a reference gives the same directories as `iter`.
    #[test]
    fn into_iterator() {
        let search_path = SearchPath::new(["/a", "/b"]);
        let mut dirs = Vec::new();

        for dir in &search_path {
            dirs.push(dir.as_path());
        }

        assert_eq!(dirs, [Path::new("/a"), Path::new("/b")]);
    }

    /// The first directory that has the file wins. A missing directory is skipped.
    #[test]
    fn find_takes_the_first_directory() {
        let first = TestDir::new();
        let second = TestDir::new();
        let missing = first.path().join("missing");
        second.write("board/both.cfg", "");
        second.write("board/second.cfg", "");
        let expected = first.write("board/both.cfg", "");

        let search_path = SearchPath::new([missing.as_path(), first.path(), second.path()]);

        assert_eq!(search_path.find("board/both.cfg").unwrap(), expected);
        assert_eq!(
            search_path.find("board/second.cfg").unwrap(),
            second.path().join("board/second.cfg")
        );
        assert_eq!(search_path.find("board/none.cfg"), None);
        assert_eq!(search_path.find("board"), None, "a directory is no script");
        assert_eq!(search_path.find(""), None);
    }

    /// A path that exists as given comes back without a change.
    #[test]
    fn find_returns_an_existing_path_as_given() {
        let dir = TestDir::new();
        let file = dir.write("my.cfg", "");
        let given = file.to_str().unwrap();

        let search_path = SearchPath::new([dir.path().join("other")]);

        assert_eq!(search_path.find(given).unwrap(), PathBuf::from(given));
    }
}
