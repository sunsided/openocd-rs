//! The arguments of the DAP requests `launch` and `attach`: the debug configuration.
//!
//! A DAP client sends the fields of its debug configuration as the arguments. Fields that
//! the debug adapter does not know, for example `type`, `request` and `name`, are ignored.
//! The README of `openocd-cli` has the schema.

use std::path::PathBuf;

use serde::Deserialize;
use serde_json::Value;

use crate::cli::Step;
use crate::failure::{Failure, Kind};

/// The default address of the GDB port for `attach`: the default of OpenOCD.
pub const DEFAULT_GDB_ADDRESS: &str = "127.0.0.1:3333";

/// The arguments of `launch`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Launch {
    /// The arguments for OpenOCD, as on the command line of `ocdctl`: `-f <SCRIPT>`,
    /// `-c <COMMAND>` and `-s <DIR>`, also in their long forms.
    #[serde(default)]
    pub openocd_args: Vec<String>,

    /// The ELF file of the program. GDB reads its symbols.
    pub program: Option<PathBuf>,

    /// Write the program to flash before GDB connects.
    #[serde(default)]
    pub flash: bool,
}

/// The arguments of `attach`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attach {
    /// The address of the GDB port of a running OpenOCD instance, as `host:port`.
    #[serde(default = "default_gdb_address")]
    pub gdb_address: String,

    /// The ELF file of the program. GDB reads its symbols.
    pub program: Option<PathBuf>,
}

/// Returns [`DEFAULT_GDB_ADDRESS`].
fn default_gdb_address() -> String {
    DEFAULT_GDB_ADDRESS.to_owned()
}

/// The OpenOCD arguments of a `launch`, sorted by type.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OpenOcdArgs {
    /// The `-f` and `-c` arguments, in their sequence.
    pub steps: Vec<Step>,

    /// The `-s` directories, in their sequence.
    pub search: Vec<PathBuf>,
}

/// Reads the arguments `arguments` of a request.
///
/// # Errors
///
/// A usage [`Failure`] with the text of `serde_json` for a field of the wrong type.
pub fn read<T: for<'de> Deserialize<'de>>(arguments: &Value) -> Result<T, Failure> {
    // A request without arguments has the defaults of each field.
    let arguments = if arguments.is_null() {
        Value::Object(serde_json::Map::new())
    } else {
        arguments.clone()
    };

    T::deserialize(arguments).map_err(|source| {
        Failure::new(
            Kind::Usage,
            format!("invalid debug configuration: {source}"),
        )
    })
}

/// Sorts the `openocdArgs` of a `launch` into steps and search directories.
///
/// # Errors
///
/// A usage [`Failure`] for an unknown option, an option without its value, or arguments
/// without `-f` and `-c`.
pub fn openocd_args(arguments: &[String]) -> Result<OpenOcdArgs, Failure> {
    let mut sorted = OpenOcdArgs::default();
    let mut words = arguments.iter();

    while let Some(option) = words.next() {
        let value = words.next().ok_or_else(|| {
            Failure::new(Kind::Usage, format!("openocdArgs: {option} needs a value"))
        })?;

        match option.as_str() {
            "-f" | "--file" => sorted.steps.push(Step::File(PathBuf::from(value))),
            "-c" | "--command" => sorted.steps.push(Step::Command(value.clone())),
            "-s" | "--search" => sorted.search.push(PathBuf::from(value)),
            _ => {
                return Err(Failure::new(
                    Kind::Usage,
                    format!("openocdArgs: unknown option {option}; use -f, -c or -s"),
                ));
            }
        }
    }

    if sorted.steps.is_empty() {
        return Err(Failure::new(
            Kind::Usage,
            "openocdArgs needs at least one -f or -c to start OpenOCD",
        ));
    }

    Ok(sorted)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Makes a list of texts.
    fn texts(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    /// The options keep their sequence, and `-s` goes to the search directories.
    #[test]
    fn openocd_args_keep_the_sequence() {
        let sorted = openocd_args(&texts(&[
            "-f",
            "board.cfg",
            "-s",
            "scripts",
            "--command",
            "init",
        ]))
        .unwrap();

        assert_eq!(
            sorted.steps,
            [
                Step::File(PathBuf::from("board.cfg")),
                Step::Command("init".to_owned())
            ]
        );
        assert_eq!(sorted.search, [PathBuf::from("scripts")]);
    }

    /// Unknown options, missing values and arguments without a step are refused.
    #[test]
    fn openocd_args_are_checked() {
        for words in [&["-x", "y"][..], &["-f"], &["-s", "dir"], &[]] {
            let failure = openocd_args(&texts(words)).unwrap_err();

            assert_eq!(failure.kind, Kind::Usage, "{words:?}");
        }
    }

    /// The configurations take the fields of a DAP client and ignore the others.
    #[test]
    fn configurations_are_read() {
        let launch: Launch = read(&json!({
            "type": "ocdctl", "request": "launch", "name": "x",
            "openocdArgs": ["-c", "init"], "program": "fw.elf", "flash": true,
        }))
        .unwrap();
        let attach: Attach = read(&Value::Null).unwrap();
        let wrong = read::<Launch>(&json!({ "flash": "yes" }));

        assert_eq!(launch.openocd_args, ["-c", "init"]);
        assert_eq!(launch.program, Some(PathBuf::from("fw.elf")));
        assert!(launch.flash, "flash is off");
        assert_eq!(attach.gdb_address, DEFAULT_GDB_ADDRESS);
        assert!(attach.program.is_none(), "{attach:?}");
        assert!(
            wrong.unwrap_err().message.contains("expected a boolean"),
            "the type error is absent"
        );
    }
}
