//! The discovery commands: `adapters`, `transports` and `configs`.
//!
//! `adapters` and `transports` ask an OpenOCD instance. `configs` reads the script
//! directories on this computer and needs no OpenOCD instance.

use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use openocd::config::{Catalogue, ConfigEntry, ConfigKind, SearchPath};
use openocd::process::OpenOcd;
use serde::Serialize;

use crate::cli::Options;
use crate::failure::{Failure, Kind};
use crate::instance::Instance;
use crate::output::{Output, Render, table};

/// The arguments of `configs`.
#[derive(Debug, Args)]
pub struct ConfigsArgs {
    /// The kind of config script to list
    #[arg(value_enum, default_value_t = KindArg::All)]
    pub kind: KindArg,

    /// List only the scripts whose name contains this text. The case is ignored
    #[arg(value_name = "QUERY")]
    pub query: Option<String>,

    /// Show the script names that this config script pulls in with `find`
    ///
    /// The value is a script name as -f takes it, for example
    /// board/stm32f3discovery.cfg. The result is a hint from the text of the script.
    /// OpenOCD does not run the script for it.
    #[arg(long, value_name = "SCRIPT", conflicts_with_all = ["kind", "query"])]
    pub refs: Option<String>,
}

/// The kind of config script on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum KindArg {
    /// Each config script
    All,
    /// Scripts in interface/: they describe an adapter
    Interface,
    /// Scripts in board/: they describe a complete board
    Board,
    /// Scripts in target/: they describe a target
    Target,
    /// Scripts in each other place, for example chip/ or cpld/
    Other,
}

impl KindArg {
    /// Returns the kind of the library, or `None` for each kind.
    const fn kind(self) -> Option<ConfigKind> {
        match self {
            Self::All => None,
            Self::Interface => Some(ConfigKind::Interface),
            Self::Board => Some(ConfigKind::Board),
            Self::Target => Some(ConfigKind::Target),
            Self::Other => Some(ConfigKind::Other),
        }
    }
}

/// The result of `adapters`.
#[derive(Debug, Serialize)]
struct Adapters {
    /// The names of the adapter drivers, in the sequence of OpenOCD.
    adapters: Vec<String>,
}

impl Render for Adapters {
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        render_lines(out, &self.adapters)
    }
}

/// The result of `transports`.
#[derive(Debug, Serialize)]
struct Transports {
    /// The names of the transports, in the sequence of OpenOCD.
    transports: Vec<String>,
}

impl Render for Transports {
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        render_lines(out, &self.transports)
    }
}

/// One config script in the output of `configs`.
#[derive(Debug, Serialize)]
struct ConfigRow {
    /// The kind: `interface`, `board`, `target` or `other`.
    kind: &'static str,
    /// The script name, as `-f` takes it. It has forward slashes on each platform.
    name: String,
    /// The path of the file.
    path: String,
}

impl From<&ConfigEntry> for ConfigRow {
    fn from(entry: &ConfigEntry) -> Self {
        Self {
            kind: match entry.kind() {
                ConfigKind::Interface => "interface",
                ConfigKind::Board => "board",
                ConfigKind::Target => "target",
                _ => "other",
            },
            name: entry.name().to_owned(),
            path: entry.path().display().to_string(),
        }
    }
}

/// The result of `configs`.
#[derive(Debug, Serialize)]
pub struct ConfigList {
    /// The config scripts, sorted by name.
    configs: Vec<ConfigRow>,
}

impl Render for ConfigList {
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        if self.configs.is_empty() {
            return writeln!(out, "no config scripts");
        }

        let rows: Vec<Vec<String>> = self
            .configs
            .iter()
            .map(|config| {
                vec![
                    config.kind.to_owned(),
                    config.name.clone(),
                    config.path.clone(),
                ]
            })
            .collect();

        table(out, &["KIND", "NAME", "PATH"], &rows)
    }
}

/// The result of `configs --refs`.
#[derive(Debug, Serialize)]
struct Refs {
    /// The script name that was asked for.
    script: String,
    /// The path of the file.
    path: String,
    /// The script names that the script pulls in, in the sequence of the text.
    references: Vec<String>,
}

impl Render for Refs {
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        if self.references.is_empty() {
            return writeln!(out, "no references");
        }

        render_lines(out, &self.references)
    }
}

/// Writes each name on its own line.
fn render_lines(out: &mut dyn Write, names: &[String]) -> io::Result<()> {
    names.iter().try_for_each(|name| writeln!(out, "{name}"))
}

/// Lists the adapter drivers of the OpenOCD instance.
///
/// # Errors
///
/// The [`Failure`] of the connection or of the command.
pub async fn adapters(instance: &Instance, output: &Output) -> Result<(), Failure> {
    let mut client = instance.client().await?;
    let adapters = client.adapter_drivers().await?;

    output.emit(&Adapters { adapters })
}

/// Lists the transports of the OpenOCD instance.
///
/// # Errors
///
/// The [`Failure`] of the connection or of the command.
pub async fn transports(instance: &Instance, output: &Output) -> Result<(), Failure> {
    let mut client = instance.client().await?;
    let transports = client.transports().await?;

    output.emit(&Transports { transports })
}

/// Lists the config scripts in the search path, or the references of one script.
///
/// # Errors
///
/// A [`Failure`] when a search directory cannot be read, or when the script of `--refs`
/// is not in the search path.
pub fn configs(arguments: &ConfigsArgs, options: &Options, output: &Output) -> Result<(), Failure> {
    let catalogue = Catalogue::scan(&search_path(options))?;

    if let Some(script) = &arguments.refs {
        return output.emit(&references(&catalogue, script)?);
    }

    let query = arguments.query.as_deref().unwrap_or_default();

    output.emit(&config_list(&catalogue, arguments.kind.kind(), query))
}

/// Lists the config scripts of the search path that `options` give.
///
/// `kind` selects one kind of script. `None` selects each kind. `query` is a part of the
/// name, and the case is ignored.
///
/// # Errors
///
/// A [`Failure`] when a search directory cannot be read.
#[cfg(feature = "mcp")]
pub fn read_configs(
    kind: Option<ConfigKind>,
    query: &str,
    options: &Options,
) -> Result<ConfigList, Failure> {
    let catalogue = Catalogue::scan(&search_path(options))?;

    Ok(config_list(&catalogue, kind, query))
}

/// Selects the scripts of `catalogue` with the kind `kind` and the name part `query`.
fn config_list(catalogue: &Catalogue, kind: Option<ConfigKind>, query: &str) -> ConfigList {
    let configs = catalogue
        .search(query)
        .filter(|entry| kind.is_none_or(|kind| entry.kind() == kind))
        .map(ConfigRow::from)
        .collect();

    ConfigList { configs }
}

/// Reads the references of the config script `script`.
///
/// # Errors
///
/// A [`Failure`] when the script is not in `catalogue` or its file cannot be read.
fn references(catalogue: &Catalogue, script: &str) -> Result<Refs, Failure> {
    let entry = catalogue.get(script).ok_or_else(|| {
        Failure::new(
            Kind::Other,
            format!("the config script {script} is not in the search path"),
        )
    })?;

    Ok(Refs {
        script: script.to_owned(),
        path: entry.path().display().to_string(),
        references: entry.references()?,
    })
}

/// Builds the search path of the OpenOCD binary that the options select.
///
/// The `-s` directories come first, then the default directories of the binary.
pub fn search_path(options: &Options) -> SearchPath {
    let named = options
        .openocd
        .clone()
        .unwrap_or_else(|| OpenOcd::locate().path().to_owned());
    let binary = on_path(&named, env::var_os("PATH")).unwrap_or(named);

    SearchPath::from_env(&binary).with_script_dirs(&options.search)
}

/// Finds the file of the program name `program` in the directories of `path`.
///
/// The default directories of OpenOCD are relative to the file of its binary. A program
/// name alone does not show that file, thus this function does the search of the
/// operating system. Returns `None` when `program` has a directory part, or when no
/// directory has the file.
fn on_path(program: &Path, path: Option<OsString>) -> Option<PathBuf> {
    if program.components().count() != 1 {
        return None;
    }

    let mut with_suffix = program.as_os_str().to_owned();
    with_suffix.push(env::consts::EXE_SUFFIX);

    env::split_paths(&path?)
        .flat_map(|directory| [directory.join(program), directory.join(&with_suffix)])
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program name is found in a directory of the path, with or without the suffix
    /// for programs.
    #[test]
    fn program_is_found_on_the_path() {
        let test = env::current_exe().unwrap();
        let directory = test.parent().unwrap();
        let path = env::join_paths([Path::new("no-such-directory"), directory]).unwrap();
        let name = Path::new(test.file_name().unwrap());
        let stem = Path::new(test.file_stem().unwrap());

        assert_eq!(on_path(name, Some(path.clone())), Some(test.clone()));
        assert_eq!(on_path(stem, Some(path.clone())), Some(test.clone()));
        assert_eq!(on_path(Path::new("no-such-program"), Some(path)), None);
    }

    /// A name with a directory part is not searched, and no path gives no result.
    #[test]
    fn path_with_directory_is_not_searched() {
        let test = env::current_exe().unwrap();
        let path = env::join_paths([test.parent().unwrap()]).unwrap();

        assert_eq!(on_path(&test, Some(path)), None);
        assert_eq!(on_path(Path::new("openocd"), None), None);
    }

    /// The text form of a script list is a table, and an empty list is one line.
    #[test]
    fn configs_are_a_table() {
        let list = ConfigList {
            configs: vec![ConfigRow {
                kind: "board",
                name: "board/a.cfg".to_owned(),
                path: "/scripts/board/a.cfg".to_owned(),
            }],
        };
        let mut out = Vec::new();
        list.render(&mut out).unwrap();

        assert_eq!(
            String::from_utf8(out).unwrap(),
            "KIND   NAME         PATH\nboard  board/a.cfg  /scripts/board/a.cfg\n"
        );
    }
}
