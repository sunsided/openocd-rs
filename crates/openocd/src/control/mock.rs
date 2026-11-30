//! A backend of target control that is a target in memory.

use std::fmt;
use std::future::{Future, Ready, ready};

use super::TargetControl;

/// The run state of a [`MockTarget`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MockState {
    /// The target runs.
    Running,

    /// The target is halted.
    Halted,
}

/// One call of a [`TargetControl`] method on a [`MockTarget`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Operation {
    /// A call of `reset_run`.
    ResetRun,

    /// A call of `reset_halt`.
    ResetHalt,

    /// A call of `halt`.
    Halt,

    /// A call of `resume`.
    Resume,

    /// A call of `read_memory`.
    Read {
        /// The address of the first byte.
        address: u64,
        /// The number of bytes.
        length: usize,
    },

    /// A call of `write_memory`.
    Write {
        /// The address of the first byte.
        address: u64,
        /// The bytes that the caller gave.
        data: Vec<u8>,
    },
}

/// The failure of a memory access on a [`MockTarget`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MockError {
    /// No single memory region holds the complete range. Nothing was read or written.
    Unmapped {
        /// The address of the first byte of the access.
        address: u64,
        /// The number of bytes of the access.
        length: usize,
    },
}

impl fmt::Display for MockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unmapped { address, length } => {
                write!(f, "no memory region holds {length} bytes at {address:#x}")
            }
        }
    }
}

impl std::error::Error for MockError {}

/// One memory region of a [`MockTarget`].
#[derive(Debug, Clone)]
struct Region {
    /// The address of the first byte.
    base: u64,
    /// The contents. The length is the size of the region.
    bytes: Vec<u8>,
}

impl Region {
    /// Returns the index range of `length` bytes at `address`, if the region holds all
    /// of them.
    fn range(&self, address: u64, length: usize) -> Option<std::ops::Range<usize>> {
        let start = usize::try_from(address.checked_sub(self.base)?).ok()?;
        let end = start.checked_add(length)?;

        (end <= self.bytes.len()).then_some(start..end)
    }
}

/// A target in memory, for tests of a harness without hardware and without OpenOCD.
///
/// The target has memory regions, a run state and a record of each call. It runs no
/// code: memory changes only through [`TargetControl::write_memory`].
///
/// - A new target runs. `reset_run` and `resume` make it run, `reset_halt` and `halt`
///   make it halted. Each of them succeeds in each state.
/// - A reset does not change the memory.
/// - A memory access works in each state. It must be inside one region. An access that
///   no single region holds gives [`MockError::Unmapped`] and changes nothing. When two
///   regions hold the range, the region that was added first is used.
/// - An access of zero bytes succeeds at each address.
/// - Each call is recorded, also a call that fails. The record grows with each call and
///   has no limit.
/// - A method does its work when it is called. The future that it returns is ready.
#[derive(Debug, Clone)]
pub struct MockTarget {
    /// The memory regions, in the sequence in which they were added.
    regions: Vec<Region>,
    /// The run state.
    state: MockState,
    /// Each call so far, the oldest first.
    operations: Vec<Operation>,
}

impl MockTarget {
    /// Makes a target that runs and has no memory.
    #[must_use]
    pub fn new() -> Self {
        Self {
            regions: Vec::new(),
            state: MockState::Running,
            operations: Vec::new(),
        }
    }

    /// Adds a memory region that starts at `base` and has the contents `bytes`.
    #[must_use]
    pub fn with_region(mut self, base: u64, bytes: Vec<u8>) -> Self {
        self.regions.push(Region { base, bytes });
        self
    }

    /// Returns the run state.
    #[must_use]
    pub fn state(&self) -> MockState {
        self.state
    }

    /// Returns each call so far, the oldest first.
    #[must_use]
    pub fn operations(&self) -> &[Operation] {
        &self.operations
    }

    /// Returns the bytes of the first region that holds the complete range.
    ///
    /// # Errors
    ///
    /// [`MockError::Unmapped`] when no region holds the range.
    fn bytes_mut(&mut self, address: u64, length: usize) -> Result<&mut [u8], MockError> {
        self.regions
            .iter_mut()
            .find_map(|region| {
                let range = region.range(address, length)?;

                region.bytes.get_mut(range)
            })
            .ok_or(MockError::Unmapped { address, length })
    }

    /// Records `operation`, sets the run state and returns the ready result.
    fn run_control(
        &mut self,
        operation: Operation,
        state: MockState,
    ) -> Ready<Result<(), MockError>> {
        self.operations.push(operation);
        self.state = state;

        ready(Ok(()))
    }

    /// Records the call and copies the bytes at `address` into `data`.
    ///
    /// # Errors
    ///
    /// [`MockError::Unmapped`] when no region holds the range.
    fn read(&mut self, address: u64, data: &mut [u8]) -> Result<(), MockError> {
        let length = data.len();
        self.operations.push(Operation::Read { address, length });

        if data.is_empty() {
            return Ok(());
        }

        data.copy_from_slice(self.bytes_mut(address, length)?);

        Ok(())
    }

    /// Records the call and copies `data` to the bytes at `address`.
    ///
    /// # Errors
    ///
    /// [`MockError::Unmapped`] when no region holds the range.
    fn write(&mut self, address: u64, data: &[u8]) -> Result<(), MockError> {
        self.operations.push(Operation::Write {
            address,
            data: data.to_vec(),
        });

        if data.is_empty() {
            return Ok(());
        }

        self.bytes_mut(address, data.len())?.copy_from_slice(data);

        Ok(())
    }
}

impl Default for MockTarget {
    fn default() -> Self {
        Self::new()
    }
}

impl TargetControl for MockTarget {
    type Error = MockError;

    fn reset_run(&mut self) -> impl Future<Output = Result<(), MockError>> + Send {
        self.run_control(Operation::ResetRun, MockState::Running)
    }

    fn reset_halt(&mut self) -> impl Future<Output = Result<(), MockError>> + Send {
        self.run_control(Operation::ResetHalt, MockState::Halted)
    }

    fn halt(&mut self) -> impl Future<Output = Result<(), MockError>> + Send {
        self.run_control(Operation::Halt, MockState::Halted)
    }

    fn resume(&mut self) -> impl Future<Output = Result<(), MockError>> + Send {
        self.run_control(Operation::Resume, MockState::Running)
    }

    fn read_memory(
        &mut self,
        address: u64,
        data: &mut [u8],
    ) -> impl Future<Output = Result<(), MockError>> + Send {
        ready(self.read(address, data))
    }

    fn write_memory(
        &mut self,
        address: u64,
        data: &[u8],
    ) -> impl Future<Output = Result<(), MockError>> + Send {
        ready(self.write(address, data))
    }
}

#[cfg(test)]
mod tests {
    use futures_lite::future::block_on;

    use super::*;

    /// The run control methods set the state and are recorded in order.
    #[test]
    fn run_control_sets_the_state() {
        let mut target = MockTarget::default();
        assert_eq!(target.state(), MockState::Running);

        block_on(target.halt()).unwrap();
        assert_eq!(target.state(), MockState::Halted);

        block_on(target.resume()).unwrap();
        assert_eq!(target.state(), MockState::Running);

        block_on(target.reset_halt()).unwrap();
        assert_eq!(target.state(), MockState::Halted);

        block_on(target.reset_run()).unwrap();
        assert_eq!(target.state(), MockState::Running);

        assert_eq!(
            target.operations(),
            [
                Operation::Halt,
                Operation::Resume,
                Operation::ResetHalt,
                Operation::ResetRun
            ]
        );
    }

    /// A write is visible to a later read, in each region, and a reset keeps the memory.
    #[test]
    fn memory_round_trip() {
        let mut target = MockTarget::new()
            .with_region(0x0800_0000, vec![0xff; 4])
            .with_region(0x2000_0000, vec![0; 8]);
        let mut ram = [0; 8];
        let mut flash = [0; 2];

        block_on(target.write_memory(0x2000_0006, &[0xaa, 0xbb])).unwrap();
        block_on(target.reset_halt()).unwrap();
        block_on(target.read_memory(0x2000_0000, &mut ram)).unwrap();
        block_on(target.read_memory(0x0800_0002, &mut flash)).unwrap();

        assert_eq!(ram, [0, 0, 0, 0, 0, 0, 0xaa, 0xbb]);
        assert_eq!(flash, [0xff, 0xff]);
    }

    /// An access outside the regions, or across the end of one, fails and changes
    /// nothing. The failed calls are recorded too.
    #[test]
    fn unmapped_access_fails() {
        let mut target = MockTarget::new().with_region(0x1000, vec![7; 4]);
        let mut data = [0; 4];

        for (address, length) in [(0x0fff, 4), (0x1001, 4), (0x2000, 1), (u64::MAX, 2)] {
            let expected = Err(MockError::Unmapped { address, length });

            assert_eq!(
                block_on(target.read_memory(address, &mut data[..length])),
                expected
            );
            assert_eq!(
                block_on(target.write_memory(address, &data[..length])),
                expected
            );
        }

        block_on(target.read_memory(0x1000, &mut data)).unwrap();
        assert_eq!(data, [7; 4]);
        assert_eq!(target.operations().len(), 9);
        assert_eq!(
            MockError::Unmapped {
                address: 0x2000,
                length: 1
            }
            .to_string(),
            "no memory region holds 1 bytes at 0x2000"
        );
    }

    /// An access of zero bytes succeeds at an address without memory.
    #[test]
    fn empty_access_succeeds() {
        let mut target = MockTarget::new();

        block_on(target.read_memory(0x4000, &mut [])).unwrap();
        block_on(target.write_memory(0x4000, &[])).unwrap();

        assert_eq!(target.operations().len(), 2);
    }
}
