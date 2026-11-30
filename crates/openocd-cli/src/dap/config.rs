//! The arguments of the DAP requests `launch` and `attach`: the debug configuration.
//!
//! A DAP client sends the fields of its debug configuration as the arguments. Fields that
//! the debug adapter does not know, for example `type`, `request` and `name`, are ignored.
//! The README of `openocd-cli` has the schema.

use std::num::{NonZeroU16, NonZeroU32};
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, de};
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

    /// The RTT channels to show as output.
    #[serde(default)]
    pub rtt: Option<Rtt>,

    /// The ITM stimulus ports to show as output, through SWO.
    #[serde(default)]
    pub swo: Option<Swo>,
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

    /// The address of the Tcl port of the OpenOCD instance, as `host:port`. RTT needs it.
    #[serde(default)]
    pub tcl_address: Option<String>,

    /// The RTT channels to show as output. Needs `tclAddress`.
    #[serde(default)]
    pub rtt: Option<Rtt>,

    /// The ITM stimulus ports to show as output, through SWO. Needs `tclAddress`.
    #[serde(default)]
    pub swo: Option<Swo>,
}

/// The SWO setup of a debug run: the TPIU of OpenOCD, the clocks, and which ITM stimulus
/// ports go to the DAP client.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Swo {
    /// The name of the TPIU object of OpenOCD, for example `stm32f3x.tpiu`. `None`
    /// selects the only one that `tpiu names` lists.
    #[serde(default)]
    pub tpiu: Option<String>,

    /// The frequency of the trace clock (`TRACECLKIN`) in Hz: usually the core clock of
    /// the running firmware.
    pub trace_clock: NonZeroU32,

    /// The data rate of the SWO pin in Hz. `None` lets the adapter select its highest
    /// rate.
    #[serde(default)]
    pub pin_frequency: Option<NonZeroU32>,

    /// The stimulus ports. Without the field, port 0 goes to `stdout`; an empty list sends
    /// no port.
    #[serde(default = "default_swo_ports")]
    pub ports: Vec<SwoPort>,
}

/// One ITM stimulus port that goes to the DAP client.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwoPort {
    /// The stimulus port, 0 to 31.
    pub port: u8,

    /// The category of the DAP `output` events. The default is `stdout`.
    #[serde(default = "default_category")]
    pub category: String,
}

/// The RTT setup of a debug run: where OpenOCD searches the control block, and which
/// up-channels go to the DAP client.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rtt {
    /// The start of the search range: a number, or a text with `0x` and hexadecimal
    /// digits.
    #[serde(deserialize_with = "address")]
    pub address: u64,

    /// The size of the search range in bytes.
    pub size: u32,

    /// The ID of the control block. The default is `SEGGER RTT`.
    #[serde(default = "default_rtt_id")]
    pub id: String,

    /// The up-channels. The default is channel 0 as `stdout`.
    #[serde(default = "default_rtt_channels")]
    pub channels: Vec<RttChannel>,
}

/// One RTT up-channel that goes to the DAP client.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RttChannel {
    /// The channel number.
    pub channel: u32,

    /// The TCP port of the RTT server of OpenOCD for this channel. `None` selects a free
    /// port of this computer.
    #[serde(default)]
    pub port: Option<NonZeroU16>,

    /// The category of the DAP `output` events. The default is `stdout`.
    #[serde(default = "default_category")]
    pub category: String,
}

/// Returns `SEGGER RTT`, the ID of the control block of SEGGER RTT.
fn default_rtt_id() -> String {
    "SEGGER RTT".to_owned()
}

/// Returns channel 0 as `stdout`.
fn default_rtt_channels() -> Vec<RttChannel> {
    vec![RttChannel {
        channel: 0,
        port: None,
        category: default_category(),
    }]
}

/// Returns stimulus port 0 as `stdout`.
fn default_swo_ports() -> Vec<SwoPort> {
    vec![SwoPort {
        port: 0,
        category: default_category(),
    }]
}

/// Returns `stdout`.
fn default_category() -> String {
    "stdout".to_owned()
}

/// A number in a debug configuration: JSON has no hexadecimal numbers.
#[derive(Deserialize)]
#[serde(untagged)]
enum Number {
    /// A JSON number.
    Number(u64),
    /// A text with `0x` and hexadecimal digits, or decimal digits.
    Text(String),
}

/// Reads an address as a number or as a text.
///
/// # Errors
///
/// The error of the deserializer for another type or a text that is not a number.
fn address<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    match Number::deserialize(deserializer)? {
        Number::Number(number) => Ok(number),
        Number::Text(text) => parse_number(&text)
            .ok_or_else(|| de::Error::custom(format!("not an address: {text:?}"))),
    }
}

/// Reads `0x` and hexadecimal digits, or decimal digits.
#[must_use]
pub fn parse_number(text: &str) -> Option<u64> {
    let text = text.trim();

    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(digits) => u64::from_str_radix(digits, 16).ok(),
        None => text.parse().ok(),
    }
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
mod vscode;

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

    /// The RTT setup takes hexadecimal texts and numbers, and has defaults.
    #[test]
    fn rtt_is_read() {
        let attach: Attach = read(&json!({
            "tclAddress": "127.0.0.1:6666",
            "rtt": { "address": "0x20000000", "size": 1024,
                     "channels": [{ "channel": 1, "port": 9090, "category": "rtt1" }] },
        }))
        .unwrap();
        let launch: Launch = read(&json!({
            "openocdArgs": ["-c", "init"],
            "rtt": { "address": 536_870_912, "size": 16 },
        }))
        .unwrap();
        let wrong = read::<Launch>(&json!({ "rtt": { "address": "ram", "size": 1 } }));

        let rtt = attach.rtt.unwrap();
        assert_eq!(rtt.address, 0x2000_0000);
        assert_eq!(rtt.id, "SEGGER RTT");
        assert_eq!(rtt.channels[0].port.map(NonZeroU16::get), Some(9090));
        assert_eq!(attach.tcl_address.as_deref(), Some("127.0.0.1:6666"));
        let rtt = launch.rtt.unwrap();
        assert_eq!(rtt.address, 0x2000_0000);
        assert_eq!(rtt.channels, default_rtt_channels());
        assert!(
            wrong.unwrap_err().message.contains("not an address"),
            "the address error is absent"
        );
        assert_eq!(parse_number("0X1f"), Some(31));
        assert_eq!(parse_number(" 42 "), Some(42));
        assert_eq!(parse_number("0x"), None);
    }

    /// The SWO setup has defaults for the TPIU, the pin frequency and the ports.
    #[test]
    fn swo_is_read() {
        let launch: Launch = read(&json!({ "swo": { "traceClock": 8_000_000 } })).unwrap();
        let attach: Attach = read(&json!({
            "swo": { "tpiu": "stm32f3x.tpiu", "traceClock": 72_000_000, "pinFrequency": 2_000_000,
                     "ports": [{ "port": 1, "category": "itm1" }] },
        }))
        .unwrap();
        let wrong = read::<Launch>(&json!({ "swo": { "traceClock": 0 } }));

        let swo = launch.swo.unwrap();
        assert_eq!(swo.tpiu, None);
        assert_eq!(swo.trace_clock.get(), 8_000_000);
        assert_eq!(swo.pin_frequency, None);
        assert_eq!(swo.ports, default_swo_ports());
        let swo = attach.swo.unwrap();
        assert_eq!(swo.tpiu.as_deref(), Some("stm32f3x.tpiu"));
        assert_eq!(swo.pin_frequency.map(NonZeroU32::get), Some(2_000_000));
        assert_eq!(swo.ports[0].category, "itm1");
        assert!(wrong.is_err(), "a trace clock of 0 Hz was accepted");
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
