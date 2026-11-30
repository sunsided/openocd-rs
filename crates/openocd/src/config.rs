//! Catalogue of the config scripts that OpenOCD can find.
//!
//! A config script is a Tcl file that OpenOCD reads at start, for example with
//! `-f board/stm32f3discovery.cfg`. OpenOCD looks for a script in a list of search
//! directories. This module finds the scripts and lists them, so that a tool can search
//! and select them. It does not run Tcl, and it does not change a config script into a
//! Rust model.
//!
//! - [`SearchPath`] holds the search directories in the order of OpenOCD.
//! - [`Catalogue`] lists the config scripts in these directories as [`ConfigEntry`] values.
//! - [`references()`] gives the script names that a config script pulls in with `find`.
//! - [`adapters`] gives the interface script for a USB adapter, from its USB IDs.
//!
//! ```no_run
//! use std::path::Path;
//!
//! use openocd::config::{Catalogue, ConfigKind, SearchPath};
//!
//! # fn main() -> Result<(), openocd::config::Error> {
//! let search_path = SearchPath::from_env(Path::new("/usr/bin/openocd"));
//! let catalogue = Catalogue::scan(&search_path)?;
//!
//! for entry in catalogue.search("stm32f3").filter(|entry| entry.kind() == ConfigKind::Board) {
//!     println!("{} needs {:?}", entry.name(), entry.references()?);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # Search order of OpenOCD
//!
//! OpenOCD 0.12.0 on Linux showed this order. The function `add_default_dirs` in
//! `src/helper/options.c` of the tag `v0.12.0` agrees with it.
//!
//! 1. Each `-s <dir>` directory, in the order of the command line.
//! 2. The value of `OPENOCD_SCRIPTS`, if the variable is set.
//! 3. `$XDG_CONFIG_HOME/openocd` if `XDG_CONFIG_HOME` is set. If it is not set,
//!    `$HOME/.config/openocd`. If `HOME` is not set too, there is no such directory.
//! 4. `$HOME/.openocd`, if `HOME` is set.
//! 5. `<bindir>/../share/openocd/site`.
//! 6. `<bindir>/../share/openocd/scripts`. The scripts that come with OpenOCD are here.
//!
//! `<bindir>` is the directory of the OpenOCD binary. On Linux, OpenOCD resolves symbolic
//! links to the binary first. This command shows the list. Put `-d3` first: OpenOCD does
//! not log the `-s` directories that come before it.
//!
//! ```text
//! openocd -d3 -s /tmp/x -s /tmp/y -c "adapter driver dummy" -c noinit -c shutdown 2>&1 \
//!     | grep add_script_search_dir
//! ```
//!
//! Other facts from the same tests and from the source:
//!
//! - OpenOCD puts a variable that is set but empty into the paths as it is. An empty
//!   `XDG_CONFIG_HOME` gives `/openocd`, not `$HOME/.config/openocd`. An empty
//!   `OPENOCD_SCRIPTS` gives an empty directory name, thus `find` tries `/<name>`.
//!   [`SearchPath`] does the same. [`Catalogue::scan`] skips the empty name, because a
//!   scan of the root directory is not useful.
//! - OpenOCD does not remove directories that do not exist. This module keeps them too
//!   and skips them in a search.
//! - The part `../share/openocd` is the relative path from the binary directory to the
//!   data directory. The build of OpenOCD sets it (the log line `bin2data=`). This module
//!   assumes the usual value. For a different build, give the directories to
//!   [`SearchPath::new`].
//! - From the source, not tested: on macOS, `$HOME/Library/Preferences/org.openocd` comes
//!   before step 3.
//! - From the source, not tested: on Windows, `%APPDATA%/OpenOCD` comes before step 3.
//!   Steps 3 and 4 apply on Windows too. OpenOCD does not resolve symbolic links to the
//!   binary there.
//!
//! # How `find` resolves a script name
//!
//! The Tcl command `find` and the option `-f` use the function `find_file` in
//! `src/helper/configuration.c`. It first tries the name as it is: an absolute path, or a
//! path relative to the current directory. If such a file exists, OpenOCD returns the
//! name without a change. Only then it tries `<dir>/<name>` for each search directory in
//! order. The tests with OpenOCD 0.12.0 agree. [`SearchPath::find`] does the same steps.

pub mod adapters;
mod catalogue;
mod entry;
mod error;
mod references;
mod search_path;
#[cfg(test)]
mod testdir;

pub use catalogue::{Catalogue, MAX_DEPTH};
pub use entry::{ConfigEntry, ConfigKind};
pub use error::Error;
pub use references::references;
pub use search_path::{Environment, Platform, SearchPath};
