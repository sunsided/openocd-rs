//! Target control for hardware tests, independent of the backend.
//!
//! [`TargetControl`] is the small set of operations that a hardware test needs from a
//! debug connection to one target: reset, halt, resume, and memory access. A test harness
//! that uses only this trait is not tied to OpenOCD.
//!
//! This module has three backends:
//!
//! - [`OpenOcdTarget`] sends the commands of the typed [`Client`](crate::client::Client).
//! - `ProbeRsTarget` (feature `probe-rs`) controls one core through a
//!   [probe-rs](https://probe.rs) session, without OpenOCD. Its calls block the thread.
//!   CMSIS-DAP v1 (USB HID) adapters need the feature `probe-rs-cmsisdap-v1`.
//! - [`MockTarget`] is a target in memory. Use it to test a harness without hardware.
//!
//! With the feature `process`, the module `harness` adds helpers for tests that start
//! their own OpenOCD: one session for each test, and a wait for a marker line in the log.
//!
//! ```
//! use openocd::control::{MockTarget, TargetControl};
//!
//! /// Reads the initial stack pointer of a Cortex-M image. Works with each backend.
//! async fn initial_stack_pointer<T: TargetControl>(target: &mut T) -> Result<u32, T::Error> {
//!     let mut bytes = [0; 4];
//!
//!     target.reset_halt().await?;
//!     target.read_memory(0x0800_0000, &mut bytes).await?;
//!
//!     Ok(u32::from_le_bytes(bytes))
//! }
//!
//! let mut target = MockTarget::new().with_region(0x0800_0000, vec![0x00, 0xa0, 0x00, 0x20]);
//! let pointer = futures_lite::future::block_on(initial_stack_pointer(&mut target));
//!
//! assert_eq!(pointer, Ok(0x2000_a000));
//! ```
//!
//! # Design decisions
//!
//! ## Asynchronous methods without a runtime
//!
//! Each method returns `impl Future + Send`. The trait needs no runtime, no macro and no
//! allocation for each call. An implementation can write `async fn`.
//!
//! The `Send` bound is part of the trait, because a generic caller cannot add it later.
//! With it, a test that is generic over the backend can run on an executor with more than
//! one thread. The cost: a backend whose futures are not `Send` cannot implement the
//! trait. [`OpenOcdTarget`] thus implements it only for a stream that is `Send`.
//!
//! The trait is **not dyn-compatible**: `dyn TargetControl` does not compile. Use a
//! generic parameter (`T: TargetControl`). The alternative was a signature that returns a
//! boxed future. It permits `dyn`, but it allocates for each call and makes each
//! implementation write the box. A harness knows its backend when it is compiled, thus
//! the generic form was selected. A wrapper with boxed futures can be added on top of
//! this trait, and the opposite direction is not possible.
//!
//! ## Errors
//!
//! [`TargetControl::Error`] is an associated type. Each backend reports its own errors
//! and loses no detail: [`OpenOcdTarget`] gives [`client::Error`](crate::client::Error),
//! `ProbeRsTarget` gives `ProbeRsError`, [`MockTarget`] gives [`MockError`]. One error
//! enum for all backends would have to know each backend, or it would reduce each
//! failure to text. The bound
//! `std::error::Error + Send + Sync + 'static` lets generic code box the error or print it.
//!
//! ## Memory is bytes
//!
//! [`TargetControl::read_memory`] and [`TargetControl::write_memory`] move bytes. The
//! byte at index `i` of the buffer is the byte at `address + i` in the memory of the
//! target. The byte order of the target does not change this. A caller that wants a
//! number converts the bytes (`u32::from_le_bytes` for a little-endian target).
//!
//! The backend selects the access width, because not each backend lets the caller select
//! it. The docs of each backend give its rule. See [`OpenOcdTarget`] for the rule that
//! matters for a memory-mapped register.
//!
//! ## Time limits
//!
//! The methods take no time limit. OpenOCD has a limit for `halt` but none for `reset`,
//! and probe-rs has a limit for `halt` and for the halt after a reset. Thus each backend
//! owns its limits, for example [`OpenOcdTarget::with_halt_timeout`].
//!
//! ## What is not in the trait
//!
//! Flash, registers, breakpoints and RTT are not in the trait. Each backend type gives
//! access to its full interface, for example [`OpenOcdTarget::client`] and
//! `ProbeRsTarget::session`.

#[cfg(feature = "process")]
pub mod harness;
mod mock;
mod openocd;
#[cfg(feature = "probe-rs")]
mod probe_rs;

use std::future::Future;

#[cfg(feature = "probe-rs")]
pub use self::probe_rs::{ProbeRsError, ProbeRsTarget};
pub use mock::{MockError, MockState, MockTarget, Operation};
pub use openocd::{DEFAULT_HALT_TIMEOUT, OpenOcdTarget};

/// A debug connection to one target, with the operations that a hardware test needs.
///
/// See the [module docs](self) for the design decisions: the form of the asynchronous
/// methods, the error type, the byte semantics of memory and the time limits.
///
/// The trait is not dyn-compatible. Use it as a generic bound.
pub trait TargetControl {
    /// The error of this backend.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Resets the target and lets it run.
    ///
    /// # Errors
    ///
    /// The backend error when the reset fails.
    fn reset_run(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Resets the target and halts it before it runs its first instruction.
    ///
    /// # Errors
    ///
    /// The backend error when the reset fails or the target does not halt.
    fn reset_halt(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Halts the target. Returns when the target is halted.
    ///
    /// A target that is halted already stays halted, and this is not an error.
    ///
    /// # Errors
    ///
    /// The backend error when the target does not halt in the time limit of the backend.
    fn halt(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Lets a halted target run again from its current program counter.
    ///
    /// The method does not wait until the target runs.
    ///
    /// # Errors
    ///
    /// The backend error when the request fails.
    fn resume(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Reads `data.len()` bytes from the memory of the target, from `address` up.
    ///
    /// The byte at index `i` of `data` is the byte at `address + i`. An empty `data` does
    /// nothing. After an error, the contents of `data` are not specified.
    ///
    /// # Errors
    ///
    /// The backend error when the range goes past the end of the address space, or the
    /// target refuses the access.
    fn read_memory(
        &mut self,
        address: u64,
        data: &mut [u8],
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Writes `data` to the memory of the target, from `address` up.
    ///
    /// This is a destructive operation. The byte at index `i` of `data` goes to
    /// `address + i`. An empty `data` does nothing. After an error, a part of `data` can
    /// be written.
    ///
    /// # Errors
    ///
    /// The backend error when the range goes past the end of the address space, or the
    /// target refuses the access.
    fn write_memory(
        &mut self,
        address: u64,
        data: &[u8],
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

#[cfg(test)]
mod tests {
    use std::future::Future;

    use super::*;
    use crate::client::testing::{all, assert_sent, block_on, scripted};

    /// Returns `future` as it is. Compiles only when the future is `Send`.
    fn assert_send<F: Future + Send>(future: F) -> F {
        future
    }

    /// A harness step that knows only the trait: halt, patch four bytes, read them, run.
    async fn patch_and_run<T: TargetControl>(target: &mut T) -> Result<[u8; 4], T::Error> {
        let mut read = [0; 4];

        target.reset_halt().await?;
        target.write_memory(0x2000_0001, &[1, 2, 3]).await?;
        target.read_memory(0x2000_0000, &mut read).await?;
        target.halt().await?;
        target.resume().await?;
        target.reset_run().await?;

        Ok(read)
    }

    /// The same generic code drives the OpenOCD backend and gives a `Send` future.
    #[test]
    fn generic_code_drives_openocd() {
        let client = scripted(
            all(),
            &[
                "0 ",
                "0 ",
                "0 t.cpu",
                "0 cortex_m little",
                "0 0x03020100",
                "0 ",
                "0 ",
                "0 ",
            ],
        );
        let mut target = OpenOcdTarget::new(client);

        let read = block_on(assert_send(patch_and_run(&mut target))).unwrap();

        assert_eq!(read, [0, 1, 2, 3]);
        assert_sent(
            target.into_inner(),
            &[
                "reset halt",
                "write_memory 0x20000001 8 {0x1 0x2 0x3}",
                "target current",
                r#"list ["t.cpu" cget -type] ["t.cpu" cget -endian]"#,
                "read_memory 0x20000000 32 1",
                "halt 5000",
                "resume",
                "reset run",
            ],
        );
    }

    /// The same generic code drives the mock and gives a `Send` future.
    #[test]
    fn generic_code_drives_the_mock() {
        let mut target = MockTarget::new().with_region(0x2000_0000, vec![9; 8]);

        let read = block_on(assert_send(patch_and_run(&mut target))).unwrap();

        assert_eq!(read, [9, 1, 2, 3]);
        assert_eq!(target.state(), MockState::Running);
        assert_eq!(
            target.operations(),
            [
                Operation::ResetHalt,
                Operation::Write {
                    address: 0x2000_0001,
                    data: vec![1, 2, 3]
                },
                Operation::Read {
                    address: 0x2000_0000,
                    length: 4
                },
                Operation::Halt,
                Operation::Resume,
                Operation::ResetRun,
            ]
        );
    }
}
