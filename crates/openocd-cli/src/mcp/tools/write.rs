//! The tools that change memory, registers or flash, and the tool `rpc`.
//!
//! These are the tools of the scopes `memory-write`, `flash` and `raw-command`.

use async_net::TcpStream;
use openocd::client::{Client, ProgramOptions, Width};
use serde_json::{Value, json};

use super::{Action, select, wrong_action};
use crate::failure::{Failure, Kind};
use crate::mcp::params::{Arguments, hex};

/// Runs the work of the tool `action` on `client`.
///
/// # Errors
///
/// The [`Failure`] of a command.
pub async fn run(
    action: Action,
    client: &mut Client<TcpStream>,
    arguments: Arguments<'_>,
) -> Result<Value, Failure> {
    match action {
        Action::WriteMemory => write_memory(client, arguments).await,
        Action::WriteRegister => write_register(client, arguments).await,
        Action::Program => program(client, arguments).await,
        Action::Rpc => rpc(client, arguments).await,
        _ => Err(wrong_action(action)),
    }
}

/// Writes values to target memory.
///
/// # Errors
///
/// A usage [`Failure`] when a value does not fit in the width. The [`Failure`] of a
/// command.
async fn write_memory(
    client: &mut Client<TcpStream>,
    arguments: Arguments<'_>,
) -> Result<Value, Failure> {
    let address = arguments.number("address").unwrap_or_default();
    let width = arguments.width("width").unwrap_or(Width::Bits32);
    let values = arguments.numbers("values");

    select(client, arguments.text("target")).await?;
    client.write_memory(address, width, &values).await?;

    Ok(json!({
        "action": "write_memory",
        "address": hex(address, Width::Bits64),
        "width": width.bits(),
        "count": values.len(),
    }))
}

/// Writes a value to a register.
///
/// # Errors
///
/// The [`Failure`] of a command.
async fn write_register(
    client: &mut Client<TcpStream>,
    arguments: Arguments<'_>,
) -> Result<Value, Failure> {
    let name = arguments.text("name").unwrap_or_default();
    let value = arguments.number("value").unwrap_or_default();

    select(client, arguments.text("target")).await?;
    client.write_register(name, value).await?;

    Ok(json!({
        "action": "write_register",
        "name": name,
        "value": hex(value, Width::Bits64),
    }))
}

/// Writes an image file to flash with the `program` procedure of OpenOCD.
///
/// # Errors
///
/// A usage [`Failure`] for a path that `program` cannot take, the unsupported failure
/// when OpenOCD has no flash bank, and the failure of the command.
async fn program(
    client: &mut Client<TcpStream>,
    arguments: Arguments<'_>,
) -> Result<Value, Failure> {
    let image = arguments.text("image").unwrap_or_default();

    // OpenOCD resets and halts the targets before it opens the file, so refuse here.
    if image.is_empty() {
        return Err(Failure::new(Kind::Usage, "the image path is empty"));
    }

    let options = ProgramOptions {
        address: arguments.number("address"),
        verify: arguments.flag("verify").unwrap_or(true),
        reset: arguments.flag("reset").unwrap_or(false),
    };

    client.program(image, &options).await?;

    Ok(json!({
        "image": image,
        "address": options.address.map(|address| hex(address, Width::Bits64)),
        "verified": options.verify,
        "reset": options.reset,
    }))
}

/// Runs the Tcl command of the argument `tcl` and returns its result text.
///
/// # Errors
///
/// The [`Failure`] of the command, with the error text of OpenOCD.
async fn rpc(client: &mut Client<TcpStream>, arguments: Arguments<'_>) -> Result<Value, Failure> {
    let tcl = arguments.text("tcl").unwrap_or_default();
    let reply = client.tcl().execute(tcl).await?;

    Ok(json!({ "reply": reply }))
}
