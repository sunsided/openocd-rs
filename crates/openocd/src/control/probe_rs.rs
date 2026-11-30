//! The probe-rs backend of target control.

use std::fmt;
use std::future::{Future, ready};
use std::time::Duration;

use probe_rs::config::Registry;
use probe_rs::{Core, MemoryInterface, Session, SessionConfig};

use super::{DEFAULT_HALT_TIMEOUT, TargetControl};

/// The failure of a [`ProbeRsTarget`].
#[derive(Debug)]
#[non_exhaustive]
pub enum ProbeRsError {
    /// The memory range goes past the end of the address space. Nothing was read or
    /// written.
    OutOfRange {
        /// The address of the first byte of the access.
        address: u64,
        /// The number of bytes of the access.
        length: usize,
    },

    /// probe-rs reported an error.
    ProbeRs(probe_rs::Error),
}

impl fmt::Display for ProbeRsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfRange { address, length } => write!(
                f,
                "{length} bytes at {address:#x} go past the end of the address space"
            ),
            Self::ProbeRs(source) => write!(f, "probe-rs failure: {source}"),
        }
    }
}

impl std::error::Error for ProbeRsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::OutOfRange { .. } => None,
            Self::ProbeRs(error) => Some(error),
        }
    }
}

impl From<probe_rs::Error> for ProbeRsError {
    fn from(error: probe_rs::Error) -> Self {
        Self::ProbeRs(error)
    }
}

/// Target control through probe-rs: one core of a [`Session`], without OpenOCD.
///
/// probe-rs talks to the adapter (probe-rs: "probe") over USB itself.
/// [`ProbeRsTarget::session`] gives the session for all that [`TargetControl`] does not
/// have, for example flash.
///
/// # Calls
///
/// | Method | probe-rs call on the core |
/// |---|---|
/// | `reset_run` | `Core::reset` |
/// | `reset_halt` | `Core::reset_and_halt` with the halt timeout |
/// | `halt` | `Core::halt` with the halt timeout |
/// | `resume` | `Core::run` |
/// | `read_memory` | `MemoryInterface::read_mem_32bit` or `read_8` |
/// | `write_memory` | `MemoryInterface::write_mem_32bit` or `write_8` |
///
/// The 32-bit calls suppose a little-endian target. See "Memory access".
///
/// A reset acts on the core that the backend controls. What it does to other cores of
/// the chip is the rule of probe-rs for that chip.
///
/// # Blocking
///
/// The calls of probe-rs block the thread until the adapter replies. Each method of
/// [`TargetControl`] makes its calls when it is called, before it returns the future.
/// The future is then ready. While a call runs, the executor thread does no other
/// work. A hardware test harness accepts this. Do not use this backend on an
/// executor thread that must stay responsive. Move it to a thread of its own, for
/// example with `blocking::unblock`, if that is necessary.
///
/// # Memory access
///
/// The rule is the same as the rule of [`OpenOcdTarget`](super::OpenOcdTarget):
///
/// - If the address and the length are multiples of 4, it uses 32-bit accesses
///   (`read_mem_32bit`, `write_mem_32bit`). Thus a read or a write of an aligned 4-byte
///   register is one 32-bit access.
/// - In each other case it uses 8-bit accesses (`read_8`, `write_8`). It does not split
///   a range into parts with different widths. probe-rs selects the transfers for an
///   8-bit access on the adapter.
///
/// The buffer has the bytes in address order on a little-endian core. probe-rs
/// documents that its 32-bit path supposes a little-endian target. Thus on a
/// big-endian core, an aligned read or write has the 4 bytes of each word in the
/// reverse order. The 8-bit path has no such limit. The backend checks the complete range
/// before the first access and gives [`ProbeRsError::OutOfRange`] when it goes past the
/// end of the address space.
#[derive(Debug)]
pub struct ProbeRsTarget {
    /// The probe-rs session that holds the adapter and the chip.
    session: Session,
    /// The index of the core that the backend controls.
    core: usize,
    /// The time that the core has to halt.
    halt_timeout: Duration,
}

impl ProbeRsTarget {
    /// Makes the backend for the core with the index `core` of `session`. Does no I/O.
    ///
    /// # Errors
    ///
    /// [`probe_rs::Error::CoreNotFound`] when the session has no core with that index.
    pub fn new(session: Session, core: usize) -> Result<Self, ProbeRsError> {
        if !session.list_cores().iter().any(|(index, _)| *index == core) {
            return Err(probe_rs::Error::CoreNotFound(core).into());
        }

        Ok(Self {
            session,
            core,
            halt_timeout: DEFAULT_HALT_TIMEOUT,
        })
    }

    /// Opens the first adapter that probe-rs finds, attaches to the chip `chip` and
    /// controls its core 0.
    ///
    /// `chip` is a chip name that probe-rs knows. The method looks up the chip before it
    /// opens an adapter. The call blocks until probe-rs attached.
    ///
    /// This crate turns off the default features of probe-rs. Then probe-rs knows only
    /// generic cores, for example `Cortex-M4`. For a name from the chip list of probe-rs,
    /// for example `STM32F303VCTx`, enable the feature `builtin-targets` on a probe-rs
    /// 0.32 dependency of your crate. Cargo then enables it for this crate too.
    ///
    /// Without the feature `probe-rs-cmsisdap-v1` of this crate, probe-rs does not find
    /// CMSIS-DAP v1 adapters. These adapters use USB HID, for example many `DAPLink`
    /// clones. CMSIS-DAP v2, ST-Link and J-Link adapters need no extra feature.
    ///
    /// # Errors
    ///
    /// [`probe_rs::Error::ChipNotFound`] when probe-rs does not know the chip, and the
    /// errors of [`Session::auto_attach`], for example when no adapter is connected.
    pub fn open(chip: &str) -> Result<Self, ProbeRsError> {
        let target = Registry::from_builtin_families()
            .get_target_by_name(chip)
            .map_err(probe_rs::Error::from)?;
        let session = Session::auto_attach(target, SessionConfig::default())?;

        Self::new(session, 0)
    }

    /// Sets the time that the core has to halt, for `halt` and `reset_halt`.
    #[must_use]
    pub fn with_halt_timeout(mut self, timeout: Duration) -> Self {
        self.halt_timeout = timeout;
        self
    }

    /// Returns the probe-rs session, for all that [`TargetControl`] does not have.
    pub fn session(&mut self) -> &mut Session {
        &mut self.session
    }

    /// Returns the probe-rs session and ends the backend.
    #[must_use]
    pub fn into_inner(self) -> Session {
        self.session
    }

    /// Returns the core that the backend controls.
    ///
    /// # Errors
    ///
    /// The errors of [`Session::core`], for example when probe-rs cannot attach to the
    /// core.
    fn core(&mut self) -> Result<Core<'_>, ProbeRsError> {
        Ok(self.session.core(self.core)?)
    }

    /// Resets the core and lets it run, or halts it after the reset if `halt` is `true`.
    ///
    /// # Errors
    ///
    /// The errors of [`Core::reset`] and [`Core::reset_and_halt`].
    fn reset(&mut self, halt: bool) -> Result<(), ProbeRsError> {
        let timeout = self.halt_timeout;
        let mut core = self.core()?;

        if halt {
            core.reset_and_halt(timeout)?;
        } else {
            core.reset()?;
        }

        Ok(())
    }

    /// Halts the core and waits up to the halt timeout.
    ///
    /// # Errors
    ///
    /// The errors of [`Core::halt`], for example a timeout.
    fn halt_core(&mut self) -> Result<(), ProbeRsError> {
        let timeout = self.halt_timeout;
        self.core()?.halt(timeout)?;

        Ok(())
    }

    /// Lets the halted core run.
    ///
    /// # Errors
    ///
    /// The errors of [`Core::run`].
    fn run_core(&mut self) -> Result<(), ProbeRsError> {
        Ok(self.core()?.run()?)
    }

    /// Reads `data.len()` bytes from `address` up. See the rule in the type docs.
    ///
    /// # Errors
    ///
    /// [`ProbeRsError::OutOfRange`], and the errors of the probe-rs read.
    fn read(&mut self, address: u64, data: &mut [u8]) -> Result<(), ProbeRsError> {
        check_span(address, data.len())?;
        if data.is_empty() {
            return Ok(());
        }

        let mut core = self.core()?;
        if is_word_aligned(address, data.len()) {
            core.read_mem_32bit(address, data)?;
        } else {
            core.read_8(address, data)?;
        }

        Ok(())
    }

    /// Writes `data` from `address` up. See the rule in the type docs.
    ///
    /// # Errors
    ///
    /// [`ProbeRsError::OutOfRange`], and the errors of the probe-rs write.
    fn write(&mut self, address: u64, data: &[u8]) -> Result<(), ProbeRsError> {
        check_span(address, data.len())?;
        if data.is_empty() {
            return Ok(());
        }

        let mut core = self.core()?;
        if is_word_aligned(address, data.len()) {
            core.write_mem_32bit(address, data)?;
        } else {
            core.write_8(address, data)?;
        }

        Ok(())
    }
}

impl TargetControl for ProbeRsTarget {
    type Error = ProbeRsError;

    fn reset_run(&mut self) -> impl Future<Output = Result<(), ProbeRsError>> + Send {
        ready(self.reset(false))
    }

    fn reset_halt(&mut self) -> impl Future<Output = Result<(), ProbeRsError>> + Send {
        ready(self.reset(true))
    }

    fn halt(&mut self) -> impl Future<Output = Result<(), ProbeRsError>> + Send {
        ready(self.halt_core())
    }

    fn resume(&mut self) -> impl Future<Output = Result<(), ProbeRsError>> + Send {
        ready(self.run_core())
    }

    fn read_memory(
        &mut self,
        address: u64,
        data: &mut [u8],
    ) -> impl Future<Output = Result<(), ProbeRsError>> + Send {
        ready(self.read(address, data))
    }

    fn write_memory(
        &mut self,
        address: u64,
        data: &[u8],
    ) -> impl Future<Output = Result<(), ProbeRsError>> + Send {
        ready(self.write(address, data))
    }
}

/// Makes sure that `length` bytes from `address` up are in the address space.
///
/// # Errors
///
/// [`ProbeRsError::OutOfRange`] when the last byte is above `u64::MAX`.
fn check_span(address: u64, length: usize) -> Result<(), ProbeRsError> {
    let last = u64::try_from(length)
        .ok()
        .and_then(|length| address.checked_add(length.saturating_sub(1)));

    match last {
        Some(_) => Ok(()),
        None => Err(ProbeRsError::OutOfRange { address, length }),
    }
}

/// Returns `true` if the address and the length are multiples of 4.
fn is_word_aligned(address: u64, length: usize) -> bool {
    address.trailing_zeros() >= 2 && length.trailing_zeros() >= 2
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use probe_rs::Permissions;
    use probe_rs::probe::fake_probe::FakeProbe;

    use super::*;
    use crate::client::testing::block_on;

    /// Returns `future` as it is. Compiles only when the future is `Send`.
    fn assert_send<F: Future + Send>(future: F) -> F {
        future
    }

    /// Makes a backend on the `FakeProbe` of probe-rs with a mocked Cortex-M core.
    ///
    /// The generic chip `Cortex-M4` needs no chip list, thus the test works without the
    /// probe-rs feature `builtin-targets`.
    ///
    /// The mocked core halts and runs, and each memory read gives zeros. It has no
    /// memory write: `write_8` of `FakeProbe` panics. Thus no test writes through it.
    fn fake_target() -> ProbeRsTarget {
        let session = FakeProbe::with_mocked_core()
            .into_probe()
            .attach("Cortex-M4", Permissions::default())
            .unwrap();

        ProbeRsTarget::new(session, 0).unwrap()
    }

    /// A harness step that knows only the trait and does not write: `FakeProbe` has
    /// no memory write.
    async fn read_step<T: TargetControl>(target: &mut T) -> Result<[u8; 4], T::Error> {
        let mut read = [0xff; 4];

        target.halt().await?;
        target.read_memory(0x2000_0000, &mut read).await?;
        target.resume().await?;
        target.reset_run().await?;

        Ok(read)
    }

    /// Generic code drives the backend and gives a `Send` future. This needs a
    /// `ProbeRsTarget` that is `Send`, because the future holds the borrow.
    #[test]
    fn generic_code_drives_probe_rs() {
        let mut target = fake_target();

        let read = block_on(assert_send(read_step(&mut target))).unwrap();

        assert_eq!(read, [0; 4]);
    }

    /// Run control goes through probe-rs, and each future is `Send`.
    #[test]
    fn run_control_on_the_mocked_core() {
        let mut target = fake_target();

        block_on(assert_send(target.halt())).unwrap();
        block_on(assert_send(target.resume())).unwrap();
        block_on(assert_send(target.reset_run())).unwrap();
    }

    /// Aligned and unaligned reads fill the buffer with what the core gives. Each
    /// future is `Send`.
    #[test]
    fn reads_fill_the_buffer() {
        let mut target = fake_target();
        let mut aligned = [0xff; 8];
        let mut unaligned = [0xff; 3];

        block_on(assert_send(target.read_memory(0x2000_0000, &mut aligned))).unwrap();
        block_on(assert_send(target.read_memory(0x2000_0001, &mut unaligned))).unwrap();

        assert_eq!(aligned, [0; 8]);
        assert_eq!(unaligned, [0; 3]);
    }

    /// The range check comes before probe-rs. An empty buffer does nothing.
    #[test]
    fn range_limits() {
        let mut target = fake_target();
        let mut two = [0; 2];

        assert!(matches!(
            block_on(target.read_memory(u64::MAX, &mut two)),
            Err(ProbeRsError::OutOfRange {
                address: u64::MAX,
                length: 2
            })
        ));
        assert!(matches!(
            block_on(assert_send(target.write_memory(u64::MAX - 2, &[0; 4]))),
            Err(ProbeRsError::OutOfRange { length: 4, .. })
        ));
        block_on(target.read_memory(0x2000_0000, &mut [])).unwrap();
        block_on(target.write_memory(0x2000_0000, &[])).unwrap();
    }

    /// A probe-rs error keeps its message and is the source.
    #[test]
    fn probe_rs_errors_are_kept() {
        let error = ProbeRsError::from(probe_rs::Error::Timeout);

        assert!(matches!(
            error,
            ProbeRsError::ProbeRs(probe_rs::Error::Timeout)
        ));
        assert_eq!(
            error.to_string(),
            format!("probe-rs failure: {}", probe_rs::Error::Timeout)
        );
        assert!(error.source().is_some(), "{error:?}");
    }

    /// A range error names the range and has no source.
    #[test]
    fn range_error_message() {
        let error = ProbeRsError::OutOfRange {
            address: 0xffff_fffe,
            length: 4,
        };

        assert_eq!(
            error.to_string(),
            "4 bytes at 0xfffffffe go past the end of the address space"
        );
        assert!(error.source().is_none());
    }

    /// A core index that the session does not have is refused before any I/O.
    #[test]
    fn unknown_core_is_refused() {
        let session = fake_target().into_inner();

        assert!(matches!(
            ProbeRsTarget::new(session, 1),
            Err(ProbeRsError::ProbeRs(probe_rs::Error::CoreNotFound(1)))
        ));
    }

    /// An unknown chip name is refused before an adapter is opened, thus this test does
    /// not depend on the adapters that are connected.
    #[test]
    fn unknown_chip_is_refused() {
        assert!(matches!(
            ProbeRsTarget::open("no-such-chip"),
            Err(ProbeRsError::ProbeRs(probe_rs::Error::ChipNotFound(_)))
        ));
    }

    /// The range check accepts the last byte of the address space and nothing above it.
    #[test]
    fn span_check() {
        assert!(check_span(u64::MAX, 1).is_ok());
        assert!(check_span(u64::MAX, 0).is_ok());
        assert!(check_span(u64::MAX - 1, 2).is_ok());
        assert!(check_span(u64::MAX - 1, 3).is_err());
    }

    /// Only an address and a length that are both multiples of 4 select 32-bit accesses.
    #[test]
    fn word_alignment() {
        assert!(is_word_aligned(0x2000_0000, 8));
        assert!(!is_word_aligned(0x2000_0002, 8));
        assert!(!is_word_aligned(0x2000_0000, 6));
    }
}
