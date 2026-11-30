//! Flash banks and flash operations.
//!
//! OpenOCD does the flash work. The methods here send its commands and return what it
//! reports. The reply of a flash operation is text for persons with a duration in it, for
//! example `wrote 1024 bytes from file fw.bin in 0.5s (2.000 KiB/s)`. The methods return
//! that text as it is and do not parse it.

use futures_lite::io::{AsyncRead, AsyncWrite};

use super::parse::{field, number};
use super::quote::word;
use super::{Client, Error};
use crate::tcl::{parse_dict, parse_list};

/// One flash bank of the OpenOCD instance.
///
/// The fields are the keys of one entry of `flash list`. From `jim_flash_list` in
/// `src/flash/nor/tcl.c` of OpenOCD 0.12.0, not observed with content.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FlashBank {
    /// The name of the bank, for example `stm32f1x.flash`.
    pub name: String,

    /// The name of the flash driver, for example `stm32f1x`.
    pub driver: String,

    /// The address of the first byte of the bank.
    pub base: u64,

    /// The size of the bank in bytes. Zero when OpenOCD did not yet probe the bank.
    pub size: u64,

    /// The bus width in bytes. Zero for most internal flash.
    pub bus_width: u32,

    /// The chip width in bytes. Zero for most internal flash.
    pub chip_width: u32,

    /// The name of the target that the bank belongs to.
    pub target: String,
}

/// Options of [`Client::program`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProgramOptions {
    /// The address at which the image starts. Necessary for a raw binary image. An ELF or
    /// HEX image has its own addresses, and this value is then an offset.
    pub address: Option<u64>,

    /// Compare the flash contents with the image after the write.
    pub verify: bool,

    /// Reset the targets and let them run after the write.
    pub reset: bool,
}

impl<S> Client<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Lists the flash banks, in the order of their bank numbers.
    ///
    /// Sends `flash list`. The reply is a Tcl list in which each element is a Tcl dict
    /// with the keys `name`, `driver`, `base`, `size`, `bus_width`, `chip_width` and
    /// `target`. The numbers are decimal. Keys that this crate does not know are ignored.
    ///
    /// Observed on OpenOCD 0.12.0: an empty reply without a flash bank. The entry format
    /// is from the source (`jim_flash_list`), not observed.
    ///
    /// # Errors
    ///
    /// [`Error::UnexpectedReply`] when an entry is not a dict, a key is absent or a
    /// number is not valid. See [`Error`] for the other errors.
    pub async fn flash_banks(&mut self) -> Result<Vec<FlashBank>, Error> {
        let command = "flash list";
        let reply = self.run(command).await?;

        parse_banks(&reply).ok_or_else(|| Error::unexpected(command, &reply))
    }

    /// Writes an image file to flash with the `program` procedure of OpenOCD.
    ///
    /// This is a destructive operation. Sends
    /// `program <path> [<address>] [verify] [reset]`. OpenOCD reads the file, thus the
    /// path is a path on the host of the OpenOCD instance.
    ///
    /// From `src/flash/startup.tcl` of OpenOCD 0.12.0, not observed. The procedure does
    /// more than a write:
    ///
    /// 1. It runs `init` and then `reset init`. All targets are reset and halted.
    /// 2. It runs `flash write_image erase`, which erases each sector that the image
    ///    touches.
    /// 3. With `verify`, it runs `verify_image`.
    /// 4. With `reset`, it runs `reset run`.
    ///
    /// The reply is empty on success. A failed step gives [`Error::Command`] with the
    /// return code `1` and one of the texts `** Unable to reset target **`,
    /// `** Programming Failed **` or `** Verify Failed **`. The OpenOCD log has the
    /// reason. This method never sends the option `exit`, which would stop OpenOCD.
    ///
    /// The procedure puts the path in braces and evaluates it a second time. Thus this
    /// method refuses a path with `{`, `}` or a backslash. Use
    /// [`Client::flash_write_image`] for such a path.
    ///
    /// # Errors
    ///
    /// - [`Error::Unsupported`] when the OpenOCD instance has no `flash write_image`. The
    ///   procedure needs it, and without this check it would reset the targets first and
    ///   fail after that.
    /// - [`Error::InvalidArgument`] when the path contains `{`, `}`, a backslash or the
    ///   byte `0x00` or `0x1a`. Nothing is sent.
    /// - See [`Error`] for the other errors.
    pub async fn program(&mut self, path: &str, options: &ProgramOptions) -> Result<(), Error> {
        if path.contains(['{', '}', '\\']) {
            return Err(Error::InvalidArgument {
                reason: "`program` cannot take a path with a brace or a backslash",
            });
        }

        self.require_flash().await?;

        let mut command = format!(
            "program {}{}",
            word(path)?,
            offset_argument(options.address)
        );

        if options.verify {
            command.push_str(" verify");
        }

        if options.reset {
            command.push_str(" reset");
        }

        self.run(&command).await?;

        Ok(())
    }

    /// Writes an image file to flash.
    ///
    /// This is a destructive operation. Sends `flash write_image [erase] <path> [<offset>]`.
    /// With `erase`, OpenOCD first erases each sector that the image touches. Without it,
    /// the sectors must be erased already. OpenOCD finds the image type from the file.
    /// The target must be halted. The command does not reset the target.
    ///
    /// Returns the text of OpenOCD. From `handle_flash_write_image_command` in
    /// `src/flash/nor/tcl.c` of OpenOCD 0.12.0, not observed: the line
    /// `auto erase enabled` with `erase`, then
    /// `wrote <n> bytes from file <path> in <t>s (<rate> KiB/s)`.
    ///
    /// # Errors
    ///
    /// - [`Error::Unsupported`] when the OpenOCD instance has no `flash write_image`.
    ///   OpenOCD has the command only when a flash bank is configured.
    /// - [`Error::InvalidArgument`] when the path contains the byte `0x00` or `0x1a`, or
    ///   when the path is exactly `erase` or `unlock`: OpenOCD reads these as options.
    ///   Use `./erase` for such a file.
    /// - See [`Error`] for the other errors. A failure has frequently no text.
    pub async fn flash_write_image(
        &mut self,
        path: &str,
        offset: Option<u64>,
        erase: bool,
    ) -> Result<String, Error> {
        if matches!(path, "erase" | "unlock") {
            return Err(Error::InvalidArgument {
                reason: "OpenOCD reads the path `erase` or `unlock` as an option",
            });
        }

        let path = word(path)?;
        self.require_flash().await?;

        let erase = if erase { "erase " } else { "" };
        let command = format!("flash write_image {erase}{path}{}", offset_argument(offset));

        self.run(&command).await
    }

    /// Compares an image file with the memory of the current target.
    ///
    /// Sends `verify_image <path> [<offset>]`. The command does not write. OpenOCD
    /// compares checksums first and compares the bytes only when a checksum differs.
    ///
    /// Returns the text of OpenOCD. From `handle_verify_image_command_internal` in
    /// `src/target/target.c` of OpenOCD 0.12.0, not observed:
    /// `verified <n> bytes in <t>s (<rate> KiB/s)`. A difference gives a failure whose
    /// text has a line `diff <n> address 0x... Was 0x.. instead of 0x..` for each of the
    /// first 128 different bytes.
    ///
    /// # Errors
    ///
    /// - [`Error::NoDetail`] with the code `-1202` when OpenOCD cannot open the file.
    ///   Observed.
    /// - [`Error::InvalidArgument`] when the path contains the byte `0x00` or `0x1a`.
    /// - See [`Error`] for the other errors.
    pub async fn verify_image(&mut self, path: &str, offset: Option<u64>) -> Result<String, Error> {
        let command = format!("verify_image {}{}", word(path)?, offset_argument(offset));

        self.run(&command).await
    }

    /// Erases the sectors `first` to `last` of the flash bank with the number `bank`.
    ///
    /// This is a destructive operation. Sends `flash erase_sector <bank> <first> <last>`.
    /// Both sector numbers are in the range. The bank number is the position of the bank
    /// in [`Client::flash_banks`], from zero (`flash_bank_add` and
    /// `get_flash_bank_by_num_noprobe` in `src/flash/nor/core.c` of OpenOCD 0.12.0).
    ///
    /// Returns the text of OpenOCD. From `handle_flash_erase_command` in
    /// `src/flash/nor/tcl.c` of OpenOCD 0.12.0, not observed:
    /// `erased sectors <first> through <last> on flash bank <bank> in <t>s`.
    ///
    /// # Errors
    ///
    /// - [`Error::Unsupported`] when the OpenOCD instance has no flash bank commands.
    /// - [`Error::InvalidArgument`] when `first` is above `last`. Nothing is sent.
    /// - See [`Error`] for the other errors.
    pub async fn flash_erase_sector(
        &mut self,
        bank: u32,
        first: u32,
        last: u32,
    ) -> Result<String, Error> {
        if first > last {
            return Err(Error::InvalidArgument {
                reason: "the first sector is above the last sector",
            });
        }

        self.require_flash().await?;
        let command = format!("flash erase_sector {bank} {first} {last}");

        self.run(&command).await
    }

    /// Erases `length` bytes of flash from `address`.
    ///
    /// This is a destructive operation. Sends `flash erase_address <address> <length>`.
    /// OpenOCD finds the flash bank from the address. The range must start and end at a
    /// sector limit: this method does not send the option `pad`, thus OpenOCD refuses
    /// other ranges and erases no byte outside the range.
    ///
    /// Returns the text of OpenOCD. From `handle_flash_erase_address_command` in
    /// `src/flash/nor/tcl.c` of OpenOCD 0.12.0, not observed:
    /// `erased address 0x... (length <n>) in <t>s (<rate> KiB/s)`.
    ///
    /// # Errors
    ///
    /// - [`Error::Unsupported`] when the OpenOCD instance has no flash bank commands.
    /// - [`Error::InvalidArgument`] when `length` is zero. Nothing is sent.
    /// - See [`Error`] for the other errors.
    pub async fn flash_erase_address(
        &mut self,
        address: u64,
        length: u32,
    ) -> Result<String, Error> {
        if length == 0 {
            return Err(Error::InvalidArgument {
                reason: "the erase length is zero",
            });
        }

        self.require_flash().await?;
        let command = format!("flash erase_address {address:#x} {length}");

        self.run(&command).await
    }

    /// Makes sure that the commands for a flash bank exist.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when they are absent, and the errors of
    /// [`Client::capabilities`].
    async fn require_flash(&mut self) -> Result<(), Error> {
        self.require(
            |capabilities| capabilities.flash_write_image,
            "flash write_image",
        )
        .await
    }
}

/// Formats the optional offset argument with a space before it.
fn offset_argument(offset: Option<u64>) -> String {
    offset.map_or_else(String::new, |offset| format!(" {offset:#x}"))
}

/// Reads the reply of `flash list`: a list of dicts.
fn parse_banks(reply: &str) -> Option<Vec<FlashBank>> {
    parse_list(reply)
        .ok()?
        .iter()
        .map(|entry| parse_bank(entry))
        .collect()
}

/// Reads one entry of `flash list`.
fn parse_bank(entry: &str) -> Option<FlashBank> {
    let pairs = parse_dict(entry).ok()?;
    let text = |key| field(&pairs, key).map(str::to_owned);
    let value = |key| field(&pairs, key).and_then(number);

    Some(FlashBank {
        name: text("name")?,
        driver: text("driver")?,
        base: value("base")?,
        size: value("size")?,
        bus_width: u32::try_from(value("bus_width")?).ok()?,
        chip_width: u32::try_from(value("chip_width")?).ok()?,
        target: text("target")?,
    })
}

#[cfg(test)]
mod tests {
    use super::super::testing::{all, assert_sent, block_on, none, scripted};
    use super::*;

    /// Two entries as `jim_flash_list` builds them: decimal numbers, fixed key order.
    const TWO_BANKS: &str = "0 {name stm32f1x.flash driver stm32f1x base 134217728 size 65536 \
                             bus_width 0 chip_width 0 target stm32f1x.cpu} \
                             {name {ext flash} driver cfi base 2415919104 size 0 bus_width 2 \
                             chip_width 2 target stm32f1x.cpu extra new}";

    /// Reads the `flash list` reply of a real target: an Arduino MKR WiFi 1010
    /// (SAMD21G18A) through a CMSIS-DAP adapter, OpenOCD 0.12.0, after `flash probe 0`.
    #[test]
    fn flash_banks_of_a_samd21() {
        let reply = include_str!("fixtures/samd21/flash_list.txt");

        let banks = parse_banks(reply.trim_end()).unwrap();

        assert_eq!(
            banks,
            [FlashBank {
                name: "at91samd.flash".to_owned(),
                driver: "at91samd".to_owned(),
                base: 0,
                size: 256 * 1024,
                bus_width: 1,
                chip_width: 1,
                target: "at91samd.cpu".to_owned(),
            }]
        );
    }

    /// Each key of an entry is read, and an unknown key is ignored.
    #[test]
    fn flash_banks_from_list() {
        let mut client = scripted(None, &[TWO_BANKS, "0 "]);

        let banks = block_on(client.flash_banks()).unwrap();

        assert_eq!(
            banks,
            [
                FlashBank {
                    name: "stm32f1x.flash".to_owned(),
                    driver: "stm32f1x".to_owned(),
                    base: 0x0800_0000,
                    size: 0x1_0000,
                    bus_width: 0,
                    chip_width: 0,
                    target: "stm32f1x.cpu".to_owned(),
                },
                FlashBank {
                    name: "ext flash".to_owned(),
                    driver: "cfi".to_owned(),
                    base: 0x9000_0000,
                    size: 0,
                    bus_width: 2,
                    chip_width: 2,
                    target: "stm32f1x.cpu".to_owned(),
                },
            ]
        );
        assert_eq!(block_on(client.flash_banks()).unwrap(), Vec::new());
        assert_sent(client, &["flash list", "flash list"]);
    }

    /// A base address above `i64::MAX`, which Jim Tcl writes as a negative number.
    #[test]
    fn flash_bank_with_high_base() {
        let mut client = scripted(
            None,
            &["0 {name b driver d base -4294967296 size 0x1000 bus_width 0 chip_width 0 target t}"],
        );

        let banks = block_on(client.flash_banks()).unwrap();

        assert_eq!(banks[0].base, 0xffff_ffff_0000_0000);
        assert_eq!(banks[0].size, 0x1000);
        assert_sent(client, &["flash list"]);
    }

    /// Entries without a key, with a bad number or with a bad shape are refused.
    #[test]
    fn flash_banks_refuses_malformed_replies() {
        for reply in [
            "0 {name b driver d base 0 size 0 bus_width 0 chip_width 0}",
            "0 {name b driver d base x size 0 bus_width 0 chip_width 0 target t}",
            "0 {name b driver d base 0 size 0 bus_width 4294967296 chip_width 0 target t}",
            "0 {name b driver}",
            "0 {name",
            "0 name b driver d base 0 size 0 bus_width 0 chip_width 0 target t",
        ] {
            let mut client = scripted(None, &[reply]);

            assert!(
                matches!(
                    block_on(client.flash_banks()),
                    Err(Error::UnexpectedReply { command, .. }) if command == "flash list"
                ),
                "{reply}"
            );
            assert_sent(client, &["flash list"]);
        }
    }

    /// `program` sends the path as a quoted word and each option as a plain word.
    #[test]
    fn program_commands() {
        let mut client = scripted(all(), &["0 ", "0 ", "1 NONE ** Programming Failed **"]);

        block_on(client.program("fw.elf", &ProgramOptions::default())).unwrap();
        block_on(client.program(
            "/tmp/my build/fw v1;$x[y].bin",
            &ProgramOptions {
                address: Some(0x0800_0000),
                verify: true,
                reset: true,
            },
        ))
        .unwrap();
        assert!(matches!(
            block_on(client.program("fw.elf", &ProgramOptions::default())),
            Err(Error::Command { code: 1, message }) if message == "** Programming Failed **"
        ));

        assert_sent(
            client,
            &[
                "program \"fw.elf\"",
                r#"program "/tmp/my build/fw v1;\$x\[y\].bin" 0x8000000 verify reset"#,
                "program \"fw.elf\"",
            ],
        );
    }

    /// `program` evaluates the path again, thus a path that can leave the braces is
    /// refused and nothing is sent.
    #[test]
    fn program_refuses_paths_that_leave_the_braces() {
        let mut client = scripted(all(), &[]);

        for path in [
            "a} ; shutdown ; {b",
            "{open",
            "close}",
            "trailing\\",
            "C:\\fw.bin",
            "nul\0",
            "end\u{1a}",
        ] {
            assert!(
                matches!(
                    block_on(client.program(path, &ProgramOptions::default())),
                    Err(Error::InvalidArgument { .. })
                ),
                "{path:?}"
            );
        }

        assert_sent(client, &[]);
    }

    /// The image commands quote the path and write the offset in hexadecimal.
    #[test]
    fn image_commands() {
        let mut client = scripted(
            all(),
            &[
                "0 wrote 1024 bytes from file fw.bin in 0.500000s (2.000 KiB/s)\n",
                "0 auto erase enabled\nwrote 8 bytes from file a b.elf in 0.1s (0.078 KiB/s)\n",
                "0 verified 1024 bytes in 0.100000s (10.000 KiB/s)\n",
                "0 ",
            ],
        );

        assert!(
            block_on(client.flash_write_image("fw.bin", Some(0x0800_0000), false))
                .unwrap()
                .starts_with("wrote 1024 bytes")
        );
        assert!(
            block_on(client.flash_write_image("a b.elf", None, true))
                .unwrap()
                .contains("auto erase enabled")
        );
        assert!(
            block_on(client.verify_image("fw.bin", Some(0x0800_0000)))
                .unwrap()
                .starts_with("verified 1024 bytes")
        );
        block_on(client.verify_image("a}b{\\", None)).unwrap();

        assert_sent(
            client,
            &[
                "flash write_image \"fw.bin\" 0x8000000",
                "flash write_image erase \"a b.elf\"",
                "verify_image \"fw.bin\" 0x8000000",
                r#"verify_image "a\}b\{\\""#,
            ],
        );
    }

    /// The erase commands carry plain numbers.
    #[test]
    fn erase_commands() {
        let mut client = scripted(
            all(),
            &[
                "0 erased sectors 0 through 3 on flash bank 0 in 0.100000s\n",
                "0 erased address 0x08000000 (length 4096) in 0.1s (40.000 KiB/s)\n",
            ],
        );

        assert!(
            block_on(client.flash_erase_sector(0, 0, 3))
                .unwrap()
                .starts_with("erased sectors 0 through 3")
        );
        assert!(
            block_on(client.flash_erase_address(0x0800_0000, 4096))
                .unwrap()
                .starts_with("erased address")
        );

        assert_sent(
            client,
            &[
                "flash erase_sector 0 0 3",
                "flash erase_address 0x8000000 4096",
            ],
        );
    }

    /// Without flash bank commands, the destructive methods send nothing.
    #[test]
    fn flash_commands_need_the_capability() {
        let mut client = scripted(none(), &[]);

        assert!(matches!(
            block_on(client.flash_write_image("fw.bin", None, true)),
            Err(Error::Unsupported {
                command: "flash write_image"
            })
        ));
        assert!(matches!(
            block_on(client.program("fw.elf", &ProgramOptions::default())),
            Err(Error::Unsupported { .. })
        ));
        assert!(matches!(
            block_on(client.flash_erase_sector(0, 0, 0)),
            Err(Error::Unsupported { .. })
        ));
        assert!(matches!(
            block_on(client.flash_erase_address(0, 1)),
            Err(Error::Unsupported { .. })
        ));
        assert_sent(client, &[]);
    }

    /// Arguments that OpenOCD refuses are refused before a send.
    #[test]
    fn invalid_flash_arguments() {
        let mut client = scripted(all(), &[]);

        assert!(matches!(
            block_on(client.flash_erase_sector(0, 2, 1)),
            Err(Error::InvalidArgument { .. })
        ));
        assert!(matches!(
            block_on(client.flash_erase_address(0, 0)),
            Err(Error::InvalidArgument { .. })
        ));
        assert!(matches!(
            block_on(client.flash_write_image("a\0", None, false)),
            Err(Error::InvalidArgument { .. })
        ));
        assert!(matches!(
            block_on(client.flash_write_image("unlock", None, true)),
            Err(Error::InvalidArgument { .. })
        ));
        assert_sent(client, &[]);
    }

    /// The observed failure of `verify_image` for an absent file has no text.
    #[test]
    fn verify_image_without_file() {
        let mut client = scripted(None, &["-1202 NONE "]);

        assert!(matches!(
            block_on(client.verify_image("/no such", None)),
            Err(Error::NoDetail { code: -1202 })
        ));
        assert_sent(client, &["verify_image \"/no such\""]);
    }
}
