//! Read of a register through OpenOCD.

use futures_lite::{AsyncRead, AsyncWrite};

use super::{ReadError, Register};
use crate::client::{Client, Width};

/// Which registers [`read_register`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ReadPolicy {
    /// Refuse a register with a `readAction` and a write-only register.
    #[default]
    SafeOnly,

    /// Read each register. A read can change the state of the target.
    AllowSideEffects,
}

/// Reads the value of `register` with one memory read of its size.
///
/// The read does not halt the target. With [`ReadPolicy::SafeOnly`], this function sends
/// nothing for a refused register. The SVD file can omit a `readAction`; see the
/// [module docs](super#read-and-write).
///
/// # Errors
///
/// - [`ReadError::SideEffects`]: the register or a field has a `readAction`, and the
///   policy is [`ReadPolicy::SafeOnly`].
/// - [`ReadError::WriteOnly`]: the register is not readable, and the policy is
///   [`ReadPolicy::SafeOnly`].
/// - [`ReadError::Size`]: the size is not 8, 16, 32 or 64 bits.
/// - [`ReadError::Client`]: the errors of [`Client::read_memory`].
/// - [`ReadError::NoValue`]: OpenOCD gave no value.
pub async fn read_register<S>(
    client: &mut Client<S>,
    register: &Register,
    policy: ReadPolicy,
) -> Result<u64, ReadError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    check(register, policy)?;
    let width = width(register.size).ok_or(ReadError::Size(register.size))?;
    let values = client.read_memory(register.address, width, 1).await?;

    values.first().copied().ok_or(ReadError::NoValue)
}

/// Applies `policy` to `register`.
///
/// # Errors
///
/// [`ReadError::SideEffects`] or [`ReadError::WriteOnly`] for a refused register.
pub(super) fn check(register: &Register, policy: ReadPolicy) -> Result<(), ReadError> {
    if policy == ReadPolicy::AllowSideEffects {
        return Ok(());
    }

    if register.has_read_side_effects() {
        return Err(ReadError::SideEffects);
    }

    if !register.access.is_readable() {
        return Err(ReadError::WriteOnly);
    }

    Ok(())
}

/// Returns the memory width for a register size in bits.
const fn width(bits: u32) -> Option<Width> {
    match bits {
        8 => Some(Width::Bits8),
        16 => Some(Width::Bits16),
        32 => Some(Width::Bits32),
        64 => Some(Width::Bits64),
        _ => None,
    }
}
