//! Register access on the current target.

use futures_lite::io::{AsyncRead, AsyncWrite};

use super::parse::{hex, is_hex};
use super::quote::list;
use super::{Client, Error};
use crate::tcl::parse_dict;

/// The value of one register.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Register {
    /// The register name, as the caller gave it.
    pub name: String,

    /// The value as hexadecimal digits without the prefix `0x`, most significant digit
    /// first. Never empty.
    ///
    /// The value is text because a register can have more than 64 bits. OpenOCD writes
    /// all digits of the register size.
    pub value: String,
}

impl Register {
    /// Returns the value as a number, or `None` when it has more than 64 bits.
    #[must_use]
    pub fn as_u64(&self) -> Option<u64> {
        hex(&self.value)
    }
}

/// One line of the register list of a target.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RegisterInfo {
    /// The number of the register in the list of OpenOCD.
    pub number: u32,

    /// The register name.
    pub name: String,

    /// The size of the register in bits.
    pub bits: u32,

    /// The value in the register cache of OpenOCD, as hexadecimal digits without `0x`.
    ///
    /// `None` when the cache has no valid value. OpenOCD does not read the target for
    /// the list.
    pub value: Option<String>,

    /// `true` when OpenOCD has a new value that it did not yet write to the target.
    pub dirty: bool,
}

impl<S> Client<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Lists the registers of the current target, with the values that OpenOCD has in
    /// its cache.
    ///
    /// Sends `reg`. OpenOCD 0.12.0 has no command that gives this list in a form for
    /// programs. The reply is text for persons, and the parser accepts exactly the three
    /// line formats of `handle_reg_command` in `src/target/target.c`:
    ///
    /// ```text
    /// (0) r0 (/32): 0x00000000
    /// (15) pc (/32): 0x08000130 (dirty)
    /// (16) xPSR (/32)
    /// ```
    ///
    /// OpenOCD also writes one line for each register group: five `=` characters and the
    /// group name. The parser ignores these lines. A line without a value is a register
    /// that has no valid value in the cache. From the
    /// source of OpenOCD 0.12.0, not observed with content. Observed: an empty reply for
    /// a target without registers.
    ///
    /// # Errors
    ///
    /// [`Error::UnexpectedReply`] when a line has another format. See [`Error`] for the
    /// other errors.
    pub async fn registers(&mut self) -> Result<Vec<RegisterInfo>, Error> {
        let command = "reg";
        let reply = self.run(command).await?;

        parse_register_list(&reply).ok_or_else(|| Error::unexpected(command, &reply))
    }

    /// Reads registers of the current target by name.
    ///
    /// Sends `get_reg <names>` or `get_reg -force <names>`, with the names as one Tcl
    /// list. The reply is a Tcl dict of name and value, for example
    /// `pc 0x08000130 sp 0x20001000`. From the source of OpenOCD 0.12.0
    /// (`target_jim_get_reg` in `src/target/target.c`), not observed with content.
    ///
    /// Without `force`, OpenOCD returns the value in its register cache and does not
    /// check if that value is valid. With `force`, OpenOCD reads each register from the
    /// target first. Use `force` unless the target is halted and the cache is known to be
    /// current.
    ///
    /// An empty `names` sends nothing. The result has one entry for each pair of the
    /// reply, in the order of the reply.
    ///
    /// # Errors
    ///
    /// - [`Error::Unsupported`] when the OpenOCD instance has no `get_reg`.
    /// - [`Error::Command`] with the text `unknown register '<name>'` for a name that the
    ///   target does not have. Observed.
    /// - [`Error::TargetNotHalted`] when the target is not halted. Observed on upstream
    ///   master and the Espressif fork with a `testee` target.
    /// - [`Error::UnexpectedReply`] when the reply is not a dict of hexadecimal values.
    /// - [`Error::InvalidArgument`] when a name contains the byte `0x00` or `0x1a`.
    /// - See [`Error`] for the other errors.
    pub async fn read_registers(
        &mut self,
        names: &[&str],
        force: bool,
    ) -> Result<Vec<Register>, Error> {
        if names.is_empty() {
            return Ok(Vec::new());
        }

        let names = list(names.iter().copied())?;
        self.require(|capabilities| capabilities.get_reg, "get_reg")
            .await?;

        let option = if force { "-force " } else { "" };
        let command = format!("get_reg {option}{names}");
        let reply = self.run(&command).await?;

        parse_register_values(&reply).ok_or_else(|| Error::unexpected(&command, &reply))
    }

    /// Writes `value` to the register `name` of the current target.
    ///
    /// This is a destructive operation. Sends `set_reg <dict>` with one pair, for example
    /// `set_reg "pc 0x8000130"`. From the source of OpenOCD 0.12.0 (`target_jim_set_reg`),
    /// not observed with content: the reply is empty.
    ///
    /// The method cannot write a register of more than 64 bits. Use [`Client::tcl`] for
    /// such a register.
    ///
    /// # Errors
    ///
    /// - [`Error::Unsupported`] when the OpenOCD instance has no `set_reg`.
    /// - [`Error::Command`] with the text `unknown register '<name>'` for a name that the
    ///   target does not have. Observed.
    /// - [`Error::InvalidArgument`] when the name contains the byte `0x00` or `0x1a`.
    /// - See [`Error`] for the other errors.
    pub async fn write_register(&mut self, name: &str, value: u64) -> Result<(), Error> {
        let pair = list([name, format!("{value:#x}").as_str()])?;
        self.require(|capabilities| capabilities.set_reg, "set_reg")
            .await?;

        let command = format!("set_reg {pair}");
        self.run(&command).await?;

        Ok(())
    }
}

/// Reads the reply of `get_reg`: a Tcl dict of name and `0x` value.
fn parse_register_values(reply: &str) -> Option<Vec<Register>> {
    parse_dict(reply)
        .ok()?
        .into_iter()
        .map(|(name, value)| {
            let digits = strip_hex_prefix(&value)?;

            Some(Register {
                name,
                value: digits.to_owned(),
            })
        })
        .collect()
}

/// Reads the reply of `reg`. Returns `None` when a line has an unknown format.
fn parse_register_list(reply: &str) -> Option<Vec<RegisterInfo>> {
    reply
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("====="))
        .map(parse_register_line)
        .collect()
}

/// Reads one register line of `reg`.
///
/// The formats are `(%i) %s (/%u): 0x%s%s` for a valid value, where the last part is
/// empty or ` (dirty)`, and `(%i) %s (/%u)` for a register without a valid value.
fn parse_register_line(line: &str) -> Option<RegisterInfo> {
    let rest = line.strip_prefix('(')?;
    let (number, rest) = rest.split_once(") ")?;
    let (name, rest) = rest.rsplit_once(" (/")?;
    let (bits, rest) = rest.split_once(')')?;

    let (value, dirty) = parse_register_tail(rest)?;

    Some(RegisterInfo {
        number: number.parse().ok()?,
        name: (!name.is_empty()).then(|| name.to_owned())?,
        bits: bits.parse().ok()?,
        value,
        dirty,
    })
}

/// Reads the part of a register line after the size: nothing, or a colon and the value.
///
/// Returns the value and the dirty flag, or `None` for other text.
fn parse_register_tail(tail: &str) -> Option<(Option<String>, bool)> {
    if tail.is_empty() {
        return Some((None, false));
    }

    let text = tail.strip_prefix(": ")?;
    let (text, dirty) = match text.strip_suffix(" (dirty)") {
        Some(text) => (text, true),
        None => (text, false),
    };

    Some((Some(strip_hex_prefix(text)?.to_owned()), dirty))
}

/// Removes the prefix `0x` and makes sure that hexadecimal digits follow.
fn strip_hex_prefix(text: &str) -> Option<&str> {
    let digits = text.trim().strip_prefix("0x")?;

    is_hex(digits).then_some(digits)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{all, assert_sent, block_on, none, scripted};
    use super::*;

    /// The count of register lines in `fixtures/samd21/reg.txt`, the headers excluded.
    const REAL_REGISTER_LINES: usize = 23;

    /// A `reg` reply built from the format strings of `handle_reg_command`.
    const REG_REPLY: &str = "0 ===== arm v7m registers\n\
                             (0) r0 (/32): 0x00000000\n\
                             (15) pc (/32): 0x08000130 (dirty)\n\
                             (16) xPSR (/32)\n\
                             ===== cortex-m dwt registers\n\
                             (23) d0 (/64): 0x400921fb54442d18\n\
                             (40) v0 (/128): 0x000102030405060708090a0b0c0d0e0f\n";

    /// Reads the `reg` reply of a real target: an Arduino MKR WiFi 1010 (SAMD21G18A,
    /// Cortex-M0+) through a CMSIS-DAP adapter, OpenOCD 0.12.0, target halted.
    #[test]
    fn register_list_of_a_samd21() {
        let reply = include_str!("fixtures/samd21/reg.txt");

        let registers = parse_register_list(reply).unwrap();

        assert_eq!(registers.len(), REAL_REGISTER_LINES);
        assert_eq!(registers[0].name, "r0");
        assert_eq!(registers[0].value.as_deref(), Some("00000015"));
        assert!(registers.iter().all(|register| !register.dirty));

        let pc = registers
            .iter()
            .find(|register| register.name == "pc")
            .unwrap();
        assert_eq!((pc.number, pc.bits), (15, 32));
        assert_eq!(pc.value.as_deref(), Some("00002db8"));
    }

    /// Reads a `get_reg` reply of the same target.
    #[test]
    fn register_values_of_a_samd21() {
        let reply = include_str!("fixtures/samd21/get_reg.txt");

        let values = parse_register_values(reply.trim_end()).unwrap();
        let names: Vec<_> = values.iter().map(|value| value.name.as_str()).collect();

        assert_eq!(names, ["r0", "pc", "sp", "lr", "xPSR"]);
        assert_eq!(values[1].as_u64(), Some(0x2db8));
        assert_eq!(values[4].as_u64(), Some(0x2100_0003));
    }

    /// Each line format of the register list is read.
    #[test]
    fn register_list() {
        let mut client = scripted(None, &[REG_REPLY, "0 "]);

        let registers = block_on(client.registers()).unwrap();

        assert_eq!(registers.len(), 5);
        assert_eq!(
            registers[0],
            RegisterInfo {
                number: 0,
                name: "r0".to_owned(),
                bits: 32,
                value: Some("00000000".to_owned()),
                dirty: false,
            }
        );
        assert_eq!(registers[1].name, "pc");
        assert!(registers[1].dirty);
        assert_eq!(registers[1].value.as_deref(), Some("08000130"));
        assert_eq!(registers[2].number, 16);
        assert_eq!(registers[2].value, None);
        assert!(!registers[2].dirty);
        assert_eq!(registers[3].bits, 64);
        assert_eq!(registers[4].bits, 128);

        assert_eq!(block_on(client.registers()).unwrap(), Vec::new());
        assert_sent(client, &["reg", "reg"]);
    }

    /// Lines in another format are refused.
    #[test]
    fn register_list_refuses_other_lines() {
        for reply in [
            "0 r0 (/32): 0x0",
            "0 (0) r0",
            "0 (x) r0 (/32)",
            "0 (0) r0 (/wide)",
            "0 (0) r0 (/32): 12",
            "0 (0) r0 (/32): 0xzz",
            "0 (0) r0 (/32) text",
            "0 (0)  (/32)",
            "0 register pc not found in current target",
        ] {
            let mut client = scripted(None, &[reply]);

            assert!(
                matches!(
                    block_on(client.registers()),
                    Err(Error::UnexpectedReply { command, .. }) if command == "reg"
                ),
                "{reply}"
            );
            assert_sent(client, &["reg"]);
        }
    }

    /// A `get_reg` reply as the source builds it: a dict with `0x%s` values.
    #[test]
    fn read_registers_by_name() {
        let mut client = scripted(
            all(),
            &[
                "0 pc 0x08000130 sp 0x20001000",
                "0 v0 0x000102030405060708090a0b0c0d0e0f",
            ],
        );

        let registers = block_on(client.read_registers(&["pc", "sp"], true)).unwrap();
        assert_eq!(registers.len(), 2);
        assert_eq!(registers[0].name, "pc");
        assert_eq!(registers[0].value, "08000130");
        assert_eq!(registers[0].as_u64(), Some(0x0800_0130));
        assert_eq!(registers[1].as_u64(), Some(0x2000_1000));

        let wide = block_on(client.read_registers(&["v0"], false)).unwrap();
        assert_eq!(wide[0].value.len(), 32);
        assert_eq!(wide[0].as_u64(), None);

        assert_sent(client, &["get_reg -force \"pc sp\"", "get_reg \"v0\""]);
    }

    /// Replies that are not a dict of hexadecimal values are refused.
    #[test]
    fn read_registers_refuses_malformed_replies() {
        for reply in ["0 pc", "0 pc 123", "0 pc 0x", "0 pc 0xzz", "0 {pc 0x1"] {
            let mut client = scripted(all(), &[reply]);

            assert!(
                matches!(
                    block_on(client.read_registers(&["pc"], false)),
                    Err(Error::UnexpectedReply { .. })
                ),
                "{reply}"
            );
            assert_sent(client, &["get_reg \"pc\""]);
        }
    }

    /// The observed text for an unknown register stays as it is.
    #[test]
    fn unknown_register_text() {
        let mut client = scripted(
            all(),
            &[
                "1 NONE unknown register 'pc'",
                "1 NONE unknown register 'pc'",
            ],
        );

        assert!(matches!(
            block_on(client.read_registers(&["pc"], false)),
            Err(Error::Command { code: 1, message }) if message == "unknown register 'pc'"
        ));
        assert!(matches!(
            block_on(client.write_register("pc", 0)),
            Err(Error::Command { code: 1, .. })
        ));
        assert_sent(client, &["get_reg \"pc\"", "set_reg \"pc 0x0\""]);
    }

    /// The write command carries one pair with the value in hexadecimal.
    #[test]
    fn write_register_command() {
        let mut client = scripted(all(), &["0 ", "0 "]);

        block_on(client.write_register("pc", 0x0800_0130)).unwrap();
        block_on(client.write_register("x0", u64::MAX)).unwrap();

        assert_sent(
            client,
            &[
                "set_reg \"pc 0x8000130\"",
                "set_reg \"x0 0xffffffffffffffff\"",
            ],
        );
    }

    /// A register name cannot add a command or a second dict pair.
    #[test]
    fn register_names_are_quoted() {
        let mut client = scripted(all(), &["0 ", "0 "]);

        block_on(client.read_registers(&["pc; shutdown", "[exit]", ""], false)).unwrap();
        block_on(client.write_register("pc 0x0 sp", 1)).unwrap();

        assert_sent(
            client,
            &[
                r#"get_reg "pc\\;\\x20shutdown \\\[exit\\\] \{\}""#,
                r#"set_reg "pc\\x200x0\\x20sp 0x1""#,
            ],
        );
    }

    /// Without the commands, nothing but the typed error comes back.
    #[test]
    fn unsupported_commands() {
        let mut client = scripted(none(), &[]);

        assert!(matches!(
            block_on(client.read_registers(&["pc"], true)),
            Err(Error::Unsupported { command: "get_reg" })
        ));
        assert!(matches!(
            block_on(client.write_register("pc", 0)),
            Err(Error::Unsupported { command: "set_reg" })
        ));
        assert_eq!(
            block_on(client.read_registers(&[], true)).unwrap(),
            Vec::new()
        );
        assert!(matches!(
            block_on(client.write_register("a\0", 0)),
            Err(Error::InvalidArgument { .. })
        ));
        assert_sent(client, &[]);
    }
}
