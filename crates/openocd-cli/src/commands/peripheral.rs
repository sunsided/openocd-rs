//! The command `peripheral`: reads registers by their SVD names and decodes their fields.
//!
//! The command reads the registers with one memory read each. It does not halt the target
//! and does not write. It skips a register with a `readAction` or without read access,
//! unless the user gives `--allow-side-effects`.

use std::io::{self, Write};
use std::path::PathBuf;

use clap::Args;
use openocd::svd::{self, Device, ReadError, ReadPolicy, Register};
use serde::Serialize;

use crate::failure::{Failure, Kind};
use crate::instance::Instance;
use crate::output::{Output, Render};

/// The arguments of `peripheral`.
#[derive(Debug, Args)]
pub struct PeripheralArgs {
    /// The SVD file of the chip
    #[arg(long, value_name = "FILE")]
    pub svd: PathBuf,

    /// A peripheral (PORT), or a register path (DSU.DID, SERCOM0.USART.BAUD)
    #[arg(value_name = "PERIPH[.REG]")]
    pub path: String,

    /// Also read registers whose read changes the target
    ///
    /// These are the registers with a readAction in the SVD file, and the registers
    /// without read access. Many SVD files do not mark all such registers.
    #[arg(long)]
    pub allow_side_effects: bool,
}

/// The result of `peripheral`.
#[derive(Debug, Serialize)]
struct Registers {
    /// The registers in the order of the SVD file.
    registers: Vec<RegisterValue>,
}

/// One register and its value.
#[derive(Debug, Serialize)]
struct RegisterValue {
    /// The path, for example `DSU.DID`.
    path: String,
    /// The absolute address.
    address: u64,
    /// The size in bits.
    size: u32,
    /// The access from the SVD file, for example `read-only`.
    access: &'static str,
    /// The value. `None` for a skipped register.
    value: Option<u64>,
    /// Why the register was not read.
    skipped: Option<String>,
    /// The field values. Empty for a skipped register.
    fields: Vec<FieldValue>,
}

/// The value of one field.
#[derive(Debug, Serialize)]
struct FieldValue {
    /// The name of the field.
    name: String,
    /// The position of the lowest bit.
    offset: u32,
    /// The number of bits.
    width: u32,
    /// The bits of the field, shifted to bit 0.
    value: u64,
    /// The name of the value from the SVD file.
    #[serde(rename = "enum")]
    enumerated: Option<String>,
}

impl Render for Registers {
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        for register in &self.registers {
            register.render(out)?;
        }

        Ok(())
    }
}

impl Render for RegisterValue {
    /// Writes one line for the register, then one line for each field.
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        write!(
            out,
            "{} @ {:#010x} ({} bits, {})",
            self.path, self.address, self.size, self.access
        )?;

        match (&self.value, &self.skipped) {
            (Some(value), _) => writeln!(out, " = {value:#x}")?,
            (None, Some(reason)) => writeln!(out, ": skipped, {reason}")?,
            (None, None) => writeln!(out)?,
        }

        let width = self.fields.iter().map(|field| field.name.len()).max();
        for field in &self.fields {
            field.render(out, width.unwrap_or_default())?;
        }

        Ok(())
    }
}

impl FieldValue {
    /// Writes one line for the field. `width` is the width of the name column.
    fn render(&self, out: &mut dyn Write, width: usize) -> io::Result<()> {
        let high = self.offset.saturating_add(self.width.saturating_sub(1));
        let bits = format!("[{high}:{}]", self.offset);

        write!(out, "  {:width$}  {bits:>7} = {:#x}", self.name, self.value)?;
        match &self.enumerated {
            Some(name) => writeln!(out, " ({name})"),
            None => writeln!(out),
        }
    }
}

/// Reads the registers that `arguments` selects and prints their values.
///
/// # Errors
///
/// A [`Failure`] when the SVD file cannot be read, the path names nothing, the one
/// selected register is refused or a read fails.
pub async fn run(
    instance: &Instance,
    output: &Output,
    arguments: &PeripheralArgs,
) -> Result<(), Failure> {
    let device = Device::load(&arguments.svd).map_err(|error| {
        Failure::new(Kind::Other, format!("{}: {error}", arguments.svd.display()))
    })?;
    let selected = select(&device, &arguments.path)?;
    let policy = if arguments.allow_side_effects {
        ReadPolicy::AllowSideEffects
    } else {
        ReadPolicy::SafeOnly
    };

    let mut client = instance.client().await?;
    let mut registers = Vec::new();

    for register in &selected {
        let value = match svd::read_register(&mut client, register, policy).await {
            Ok(value) => Ok(value),
            Err(ReadError::Client(error)) => return Err(error.into()),
            Err(error) if selected.len() == 1 => return Err(refused(register, &error)),
            Err(error) => Err(error.to_string()),
        };

        registers.push(entry(register, value));
    }

    // A path that selects only refused registers tells the caller nothing.
    if registers.iter().all(|register| register.skipped.is_some())
        && let Some(register) = selected.first()
    {
        return Err(Failure::new(
            Kind::Usage,
            format!(
                "each register of {} was refused (first: {}); use --allow-side-effects to read them",
                arguments.path,
                register.path()
            ),
        ));
    }

    output.emit(&Registers { registers })
}

/// Reads the registers of `path` that are safe to read and returns the text form.
///
/// The UI uses this function. It skips each register that [`ReadPolicy::SafeOnly`]
/// refuses, and tells the reason in the text.
///
/// # Errors
///
/// A [`Failure`] when the path names nothing, or the connection or a read fails.
#[cfg(feature = "tui")]
pub async fn read_text(
    client: &mut openocd::client::Client<async_net::TcpStream>,
    device: &Device,
    path: &str,
) -> Result<String, Failure> {
    let mut registers = Vec::new();

    for register in select(device, path)? {
        let value = match svd::read_register(client, register, ReadPolicy::SafeOnly).await {
            Ok(value) => Ok(value),
            Err(ReadError::Client(error)) => return Err(error.into()),
            Err(error) => Err(error.to_string()),
        };

        registers.push(entry(register, value));
    }

    let mut text = Vec::new();
    Registers { registers }.render(&mut text)?;

    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// Returns the registers for `path`: one register, or each register of a peripheral.
///
/// # Errors
///
/// A usage [`Failure`] when the device has no such peripheral or register.
fn select<'a>(device: &'a Device, path: &str) -> Result<Vec<&'a Register>, Failure> {
    if let Some(register) = device.register(path) {
        return Ok(vec![register]);
    }

    device
        .peripheral(path)
        .map(|peripheral| peripheral.registers().iter().collect())
        .ok_or_else(|| {
            Failure::new(
                Kind::Usage,
                format!("{} has no peripheral or register {path}", device.name()),
            )
        })
}

/// Makes the failure for a register that cannot be read alone.
///
/// Only a refusal of the read policy gets the hint for `--allow-side-effects`.
fn refused(register: &Register, error: &ReadError) -> Failure {
    let hint = match error {
        ReadError::SideEffects | ReadError::WriteOnly => ". Use --allow-side-effects to read it",
        _ => "",
    };

    Failure::new(Kind::Usage, format!("{}: {error}{hint}", register.path()))
}

/// Makes the result entry for `register` and its value, or the reason for a skip.
fn entry(register: &Register, value: Result<u64, String>) -> RegisterValue {
    let fields = value
        .as_ref()
        .map(|raw| {
            register
                .decode(*raw)
                .iter()
                .map(|field| FieldValue {
                    name: field.field().name().to_owned(),
                    offset: field.field().bit_offset(),
                    width: field.field().bit_width(),
                    value: field.value(),
                    enumerated: field.enumerated().map(|entry| entry.name().to_owned()),
                })
                .collect()
        })
        .unwrap_or_default();

    RegisterValue {
        path: register.path().to_owned(),
        address: register.address(),
        size: register.size(),
        access: register.access().as_str(),
        value: value.as_ref().ok().copied(),
        skipped: value.err(),
        fields,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small SVD file with one readable and one write-only register.
    const SVD: &str = r#"<?xml version="1.0"?>
<device><name>CHIP</name><addressUnitBits>8</addressUnitBits><width>32</width>
<size>32</size><access>read-write</access><peripherals>
<peripheral><name>P</name><baseAddress>0x1000</baseAddress><registers>
<register><name>A</name><addressOffset>0</addressOffset><fields>
<field><name>MODE</name><bitOffset>4</bitOffset><bitWidth>2</bitWidth>
<enumeratedValues><enumeratedValue><name>FAST</name><value>2</value></enumeratedValue>
</enumeratedValues></field>
<field><name>EN</name><bitOffset>0</bitOffset><bitWidth>1</bitWidth></field>
</fields></register>
<register><name>W</name><addressOffset>4</addressOffset><access>write-only</access></register>
</registers></peripheral></peripherals></device>"#;

    /// Renders `value` as text.
    fn text(value: &impl Render) -> String {
        let mut out = Vec::new();
        value.render(&mut out).unwrap();

        String::from_utf8(out).unwrap()
    }

    /// A path selects one register or each register of a peripheral.
    #[test]
    fn select_by_path() {
        let device = Device::parse(SVD).unwrap();

        assert_eq!(select(&device, "P.A").unwrap().len(), 1);
        assert_eq!(select(&device, "P").unwrap().len(), 2);
        assert_eq!(select(&device, "Q").unwrap_err().kind, Kind::Usage);
    }

    /// The text form has a line for the register and a line for each field.
    #[test]
    fn renders_register_and_fields() {
        let device = Device::parse(SVD).unwrap();
        let read = entry(device.register("P.A").unwrap(), Ok(0x21));
        let skipped = entry(
            device.register("P.W").unwrap(),
            Err("the register is write-only".to_owned()),
        );
        let result = Registers {
            registers: vec![read, skipped],
        };

        assert_eq!(
            text(&result),
            "P.A @ 0x00001000 (32 bits, read-write) = 0x21\n\
             \x20 MODE    [5:4] = 0x2 (FAST)\n\
             \x20 EN      [0:0] = 0x1\n\
             P.W @ 0x00001004 (32 bits, write-only): skipped, the register is write-only\n"
        );
    }
}
