//! The tools of the scope `inspect`. They change nothing in OpenOCD or on the targets.

use async_net::TcpStream;
use openocd::client::{Capabilities, Client, Width};
use openocd::config::ConfigKind;
use serde_json::{Value, json};

use super::{Action, select, to_json, wrong_action};
use crate::cli::Options;
use crate::commands::{discovery, flash, run_control};
use crate::failure::{Failure, Kind};
use crate::mcp::params::{Arguments, hex};

/// The largest number of config scripts in the result of `configs`.
const MAX_CONFIGS: usize = 200;

/// Runs the work of the inspect tool `action` on `client`.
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
        Action::Version => version(client).await,
        Action::Status => status(client).await,
        Action::Targets => targets(client).await,
        Action::TargetState => target_state(client, arguments).await,
        Action::ReadMemory => read_memory(client, arguments).await,
        Action::ReadRegisters => read_registers(client, arguments).await,
        Action::FlashBanks => flash_banks(client).await,
        Action::Adapters => adapters(client).await,
        Action::Transports => transports(client).await,
        Action::Capabilities => capabilities(client).await,
        _ => Err(wrong_action(action)),
    }
}

/// Returns the version line of OpenOCD.
///
/// # Errors
///
/// The [`Failure`] of the command.
async fn version(client: &mut Client<TcpStream>) -> Result<Value, Failure> {
    let version = client.version().await?;

    Ok(json!({ "version": version.trim() }))
}

/// Returns the version, the adapter, the transport and the targets.
///
/// # Errors
///
/// The [`Failure`] of a command.
async fn status(client: &mut Client<TcpStream>) -> Result<Value, Failure> {
    to_json(&run_control::read_status(client).await?)
}

/// Returns the targets with their states.
///
/// # Errors
///
/// The [`Failure`] of a command.
async fn targets(client: &mut Client<TcpStream>) -> Result<Value, Failure> {
    to_json(&run_control::read_targets(client).await?)
}

/// Returns the state of the target of the argument `target`.
///
/// # Errors
///
/// The [`Failure`] of the command.
async fn target_state(
    client: &mut Client<TcpStream>,
    arguments: Arguments<'_>,
) -> Result<Value, Failure> {
    let name = arguments.text("target").unwrap_or_default();
    let state = client.target_state(name).await?;

    Ok(json!({ "target": name, "state": state.name() }))
}

/// Reads target memory. The values are hexadecimal text.
///
/// # Errors
///
/// The [`Failure`] of a command.
async fn read_memory(
    client: &mut Client<TcpStream>,
    arguments: Arguments<'_>,
) -> Result<Value, Failure> {
    let address = arguments.number("address").unwrap_or_default();
    let width = arguments.width("width").unwrap_or(Width::Bits32);
    let count = arguments.integer("count").unwrap_or_default();
    let count = usize::try_from(count).unwrap_or(usize::MAX);

    select(client, arguments.text("target")).await?;
    let values = client.read_memory(address, width, count).await?;

    Ok(json!({
        "address": hex(address, Width::Bits64),
        "width": width.bits(),
        "values": values.iter().map(|value| hex(*value, width)).collect::<Vec<_>>(),
    }))
}

/// Reads registers by name. The values are hexadecimal text.
///
/// # Errors
///
/// The [`Failure`] of a command.
async fn read_registers(
    client: &mut Client<TcpStream>,
    arguments: Arguments<'_>,
) -> Result<Value, Failure> {
    let names = arguments.names("names");

    select(client, arguments.text("target")).await?;
    let registers = client.read_registers(&names, false).await?;
    let registers: Vec<Value> = registers
        .iter()
        .map(|register| json!({ "name": register.name, "value": format!("0x{}", register.value) }))
        .collect();

    Ok(json!({ "registers": registers }))
}

/// Returns the flash banks.
///
/// # Errors
///
/// The [`Failure`] of the command.
async fn flash_banks(client: &mut Client<TcpStream>) -> Result<Value, Failure> {
    to_json(&flash::read_banks(client).await?)
}

/// Returns the adapter drivers of the OpenOCD build.
///
/// # Errors
///
/// The [`Failure`] of the command.
async fn adapters(client: &mut Client<TcpStream>) -> Result<Value, Failure> {
    Ok(json!({ "adapters": client.adapter_drivers().await? }))
}

/// Returns the transports of the OpenOCD build.
///
/// # Errors
///
/// The [`Failure`] of the command.
async fn transports(client: &mut Client<TcpStream>) -> Result<Value, Failure> {
    Ok(json!({ "transports": client.transports().await? }))
}

/// Returns the capabilities of the OpenOCD instance.
///
/// # Errors
///
/// The [`Failure`] of the probe.
async fn capabilities(client: &mut Client<TcpStream>) -> Result<Value, Failure> {
    Ok(capabilities_json(client.capabilities().await?))
}

/// Returns the JSON object of `capabilities`, with one key for each probed command.
fn capabilities_json(capabilities: Capabilities) -> Value {
    json!({
        "read_memory": capabilities.read_memory,
        "write_memory": capabilities.write_memory,
        "get_reg": capabilities.get_reg,
        "set_reg": capabilities.set_reg,
        "rtt_setup": capabilities.rtt_setup,
        "rtt_server": capabilities.rtt_server,
        "flash_write_image": capabilities.flash_write_image,
        "services": capabilities.services,
    })
}

/// Lists the config scripts in the search path of the command line. Needs no OpenOCD.
///
/// The result has at most [`MAX_CONFIGS`] scripts. `truncated` is `true` when the search
/// found more.
///
/// # Errors
///
/// A [`Failure`] when a search directory cannot be read.
pub fn configs(arguments: Arguments<'_>, options: &Options) -> Result<Value, Failure> {
    let kind = match arguments.text("kind") {
        Some("interface") => Some(ConfigKind::Interface),
        Some("board") => Some(ConfigKind::Board),
        Some("target") => Some(ConfigKind::Target),
        Some("other") => Some(ConfigKind::Other),
        Some("all") | None => None,
        Some(other) => {
            return Err(Failure::new(
                Kind::Usage,
                format!("unknown config kind: {other}"),
            ));
        }
    };
    let query = arguments.text("query").unwrap_or_default();

    let mut list = to_json(&discovery::read_configs(kind, query, options)?)?;

    if let Some(object) = list.as_object_mut() {
        let truncated = object
            .get_mut("configs")
            .and_then(Value::as_array_mut)
            .is_some_and(|configs| truncate(configs, MAX_CONFIGS));
        object.insert("truncated".to_owned(), json!(truncated));
    }

    Ok(list)
}

/// Keeps the first `limit` elements of `values`. Returns `true` when it removed some.
fn truncate(values: &mut Vec<Value>, limit: usize) -> bool {
    let longer = values.len() > limit;
    values.truncate(limit);

    longer
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list longer than the limit is cut and reported.
    #[test]
    fn long_lists_are_cut() {
        let mut values = vec![json!(1), json!(2), json!(3)];

        assert!(!truncate(&mut values, 3), "a list at the limit is not cut");
        assert!(truncate(&mut values, 2), "a long list is not reported");
        assert_eq!(values, [json!(1), json!(2)]);
    }
}
