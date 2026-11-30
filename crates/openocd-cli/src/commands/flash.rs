//! The flash commands: `flash <IMAGE>` and `flash banks`.
//!
//! OpenOCD does the flash work and reports no progress on the Tcl port. The tool thus
//! shows what it can: one line before the write, the log of OpenOCD when the tool started
//! OpenOCD itself, and the result.

use std::io::{self, Write};

use async_net::TcpStream;
use clap::{Args, Subcommand};
use openocd::client::{Client, FlashBank, ProgramOptions};
use serde::Serialize;

use crate::cli::number;
use crate::failure::{Failure, Kind};
use crate::instance::Instance;
use crate::output::{Output, Render, table};

/// The arguments of `flash`.
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
pub struct FlashArgs {
    /// The other flash commands.
    #[command(subcommand)]
    pub action: Option<FlashCommand>,

    /// The image file to write: ELF, Intel HEX, S-record or raw binary
    ///
    /// OpenOCD reads the file. The path is thus a path on the computer of OpenOCD, and a
    /// relative path starts at the working directory of OpenOCD. Use `./banks` for a
    /// file with the name `banks`.
    #[arg(value_name = "IMAGE", required = true)]
    pub image: Option<String>,

    /// The address at which the image starts
    ///
    /// A raw binary image needs it. For the other image types it is an offset to the
    /// addresses in the file. Decimal, or hexadecimal with the prefix 0x.
    #[arg(long, value_name = "ADDRESS", value_parser = number)]
    pub address: Option<u64>,

    /// Compare the flash contents with the image after the write
    #[arg(long)]
    pub verify: bool,

    /// Reset the targets after the write and let them run
    #[arg(long)]
    pub reset: bool,
}

impl FlashArgs {
    /// Reports if the arguments ask for a write to flash.
    #[must_use]
    pub const fn writes(&self) -> bool {
        self.action.is_none()
    }
}

/// The flash commands that do not write.
#[derive(Debug, Subcommand)]
pub enum FlashCommand {
    /// List the flash banks of OpenOCD. This command does not change the target
    Banks,
}

/// The result of a write to flash.
#[derive(Debug, Serialize)]
struct Written<'a> {
    /// The path of the image file, as it was given.
    image: &'a str,
    /// The address option. `None` when it was not given.
    address: Option<u64>,
    /// `true` when OpenOCD compared the flash contents with the image.
    verified: bool,
    /// `true` when OpenOCD reset the targets after the write.
    reset: bool,
}

impl Render for Written<'_> {
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        write!(out, "{}: written", self.image)?;

        if self.verified {
            write!(out, ", verified")?;
        }

        if self.reset {
            write!(out, ", targets reset")?;
        }

        writeln!(out)
    }
}

/// One flash bank in the output of `flash banks`.
#[derive(Debug, Serialize)]
struct BankRow {
    /// The name of the bank.
    name: String,
    /// The name of the flash driver.
    driver: String,
    /// The address of the first byte.
    base: u64,
    /// The size in bytes. Zero when OpenOCD did not yet probe the bank.
    size: u64,
    /// The bus width in bytes.
    bus_width: u32,
    /// The chip width in bytes.
    chip_width: u32,
    /// The name of the target that the bank belongs to.
    target: String,
}

impl From<FlashBank> for BankRow {
    fn from(bank: FlashBank) -> Self {
        Self {
            name: bank.name,
            driver: bank.driver,
            base: bank.base,
            size: bank.size,
            bus_width: bank.bus_width,
            chip_width: bank.chip_width,
            target: bank.target,
        }
    }
}

/// The result of `flash banks`.
#[derive(Debug, Serialize)]
pub struct BankList {
    /// The flash banks, in the sequence of their bank numbers.
    banks: Vec<BankRow>,
}

impl Render for BankList {
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        if self.banks.is_empty() {
            return writeln!(out, "no flash banks");
        }

        let rows: Vec<Vec<String>> = self
            .banks
            .iter()
            .zip(0_u32..)
            .map(|(bank, number)| {
                vec![
                    number.to_string(),
                    bank.name.clone(),
                    bank.driver.clone(),
                    format!("{:#010x}", bank.base),
                    bank.size.to_string(),
                    bank.target.clone(),
                ]
            })
            .collect();

        table(
            out,
            &["BANK", "NAME", "DRIVER", "BASE", "SIZE", "TARGET"],
            &rows,
        )
    }
}

/// Runs `flash`: the write of an image, or one of the other flash commands.
///
/// # Errors
///
/// The [`Failure`] of the connection or of a command. A usage failure when clap took the
/// command name `banks` as the image, which occurs when an option of the write is before
/// it. Nothing is sent then.
pub async fn run(
    instance: &Instance,
    output: &Output,
    arguments: &FlashArgs,
) -> Result<(), Failure> {
    match (&arguments.action, arguments.image.as_deref()) {
        (Some(FlashCommand::Banks), _) => banks(instance, output).await,
        (None, Some("banks")) => Err(Failure::new(
            Kind::Usage,
            "`flash banks` takes no options of the write; for a file with this name, use ./banks",
        )),
        (None, Some(image)) => write_image(instance, output, image, arguments).await,
        (None, None) => Err(Failure::new(Kind::Usage, "flash needs an image file")),
    }
}

/// Writes the image file `image` to flash with the `program` procedure of OpenOCD.
///
/// # Errors
///
/// The unsupported [`Failure`] when OpenOCD has no flash bank, a usage failure for a path
/// that `program` cannot take, and the failure of the connection or of the command.
async fn write_image(
    instance: &Instance,
    output: &Output,
    image: &str,
    arguments: &FlashArgs,
) -> Result<(), Failure> {
    let options = ProgramOptions {
        address: arguments.address,
        verify: arguments.verify,
        reset: arguments.reset,
    };
    let mut client = instance.client().await?;

    output.note(&format!(
        "flash: OpenOCD resets and halts the targets, erases the sectors of {image} and writes it"
    ));
    client.program(image, &options).await?;

    output.emit(&Written {
        image,
        address: arguments.address,
        verified: arguments.verify,
        reset: arguments.reset,
    })
}

/// Lists the flash banks.
///
/// # Errors
///
/// The [`Failure`] of the connection or of the command.
async fn banks(instance: &Instance, output: &Output) -> Result<(), Failure> {
    let mut client = instance.client().await?;

    output.emit(&read_banks(&mut client).await?)
}

/// Asks OpenOCD for the flash banks.
///
/// # Errors
///
/// The [`Failure`] of the command.
pub async fn read_banks(client: &mut Client<TcpStream>) -> Result<BankList, Failure> {
    let banks = client.flash_banks().await?;

    Ok(BankList {
        banks: banks.into_iter().map(BankRow::from).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Renders a value as text.
    fn text(value: &impl Render) -> String {
        let mut out = Vec::new();
        value.render(&mut out).unwrap();

        String::from_utf8(out).unwrap()
    }

    /// The result line names each step that OpenOCD did.
    #[test]
    fn written_names_the_steps() {
        let mut written = Written {
            image: "fw.elf",
            address: None,
            verified: false,
            reset: false,
        };
        assert_eq!(text(&written), "fw.elf: written\n");

        written.verified = true;
        written.reset = true;
        assert_eq!(text(&written), "fw.elf: written, verified, targets reset\n");
    }

    /// The bank table has the bank number, and the base address is hexadecimal.
    #[test]
    fn banks_are_a_table() {
        let list = BankList {
            banks: vec![BankRow {
                name: "stm32f1x.flash".to_owned(),
                driver: "stm32f1x".to_owned(),
                base: 0x0800_0000,
                size: 65536,
                bus_width: 0,
                chip_width: 0,
                target: "stm32f1x.cpu".to_owned(),
            }],
        };

        assert_eq!(
            text(&list),
            "BANK  NAME            DRIVER    BASE        SIZE   TARGET\n\
             0     stm32f1x.flash  stm32f1x  0x08000000  65536  stm32f1x.cpu\n"
        );
        assert_eq!(text(&BankList { banks: vec![] }), "no flash banks\n");
    }
}
