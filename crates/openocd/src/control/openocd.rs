//! The OpenOCD backend of target control.

use std::time::Duration;

use futures_lite::io::{AsyncRead, AsyncWrite};

use super::TargetControl;
use crate::client::{Client, Endian, Error, MAX_MEMORY_ELEMENTS, ProgramOptions, ResetMode, Width};

/// The time that a backend gives a target to halt, unless the caller sets another.
///
/// [`OpenOcdTarget`] and, with the feature `probe-rs`, `ProbeRsTarget` use it.
pub const DEFAULT_HALT_TIMEOUT: Duration = Duration::from_secs(5);

/// Target control through one command connection to an OpenOCD instance.
///
/// The operations act on the current target of the connection. See
/// [`Client`] for what that means. [`OpenOcdTarget::client`] gives
/// the typed client for all that [`TargetControl`] does not have.
///
/// # Commands
///
/// | Method | Command |
/// |---|---|
/// | `reset_run` | `reset run` |
/// | `reset_halt` | `reset halt` |
/// | `halt` | `halt <milliseconds>` |
/// | `resume` | `resume` |
/// | `read_memory` | `read_memory`, or `md…` on an OpenOCD without it |
/// | `write_memory` | `write_memory`, or `mw…` on an OpenOCD without it |
///
/// `reset` of OpenOCD resets each target of the instance, not only the current target.
///
/// # Memory access
///
/// OpenOCD reads and writes elements of a width. This backend selects the width:
///
/// - If the address and the length are multiples of 4, it uses 32-bit elements. Thus a
///   read or a write of an aligned 4-byte register is one 32-bit access.
/// - In each other case it uses 8-bit elements. It does not split a range into parts
///   with different widths.
///
/// OpenOCD gives a 32-bit element as a number. The backend changes it into bytes with
/// the byte order of the target, thus the buffer always has the bytes in address order.
/// It asks OpenOCD for the byte order before the first 32-bit access (`target current`,
/// then `<name> cget -type` and `<name> cget -endian` in one request) and keeps the
/// result. [`OpenOcdTarget::client`] drops the result, because the caller can select
/// another target through the client.
///
/// One request carries at most [`MAX_MEMORY_ELEMENTS`] elements. The backend splits a
/// longer range into more than one request, in address order. It checks the complete
/// range before the first request. When a request fails, the requests before it stay in
/// effect: a write can be partial.
#[derive(Debug)]
pub struct OpenOcdTarget<S> {
    /// The typed client on the command connection.
    client: Client<S>,
    /// The byte order of the current target. `None` until a 32-bit access needs it.
    endian: Option<Endian>,
    /// The time that the target has to halt.
    halt_timeout: Duration,
}

impl<S> OpenOcdTarget<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Makes the backend for a typed client. Sends nothing.
    #[must_use]
    pub fn new(client: Client<S>) -> Self {
        Self {
            client,
            endian: None,
            halt_timeout: DEFAULT_HALT_TIMEOUT,
        }
    }

    /// Sets the time that the target has to halt. See [`Client::halt`].
    #[must_use]
    pub fn with_halt_timeout(mut self, timeout: Duration) -> Self {
        self.halt_timeout = timeout;
        self
    }

    /// Returns the typed client, for all that [`TargetControl`] does not have.
    ///
    /// The call drops the byte order that the backend keeps, because the caller can
    /// select another target. The next 32-bit memory access asks OpenOCD again.
    pub fn client(&mut self) -> &mut Client<S> {
        self.endian = None;

        &mut self.client
    }

    /// Returns the typed client and ends the backend.
    #[must_use]
    pub fn into_inner(self) -> Client<S> {
        self.client
    }

    /// Writes an image file to flash, verifies it, then resets the targets and lets
    /// them run.
    ///
    /// This is a destructive operation. Sends `program <image> verify` and then
    /// `reset run`. See [`Client::program`] for what the first command does and for the
    /// paths that it refuses. OpenOCD reads the file, thus the path is a path on the
    /// host of the OpenOCD instance.
    ///
    /// # Errors
    ///
    /// The errors of [`Client::program`] and [`Client::reset`]. When the write or the
    /// verification fails, the method sends no reset: the targets stay halted.
    pub async fn flash_and_run(&mut self, image: &str) -> Result<(), Error> {
        let options = ProgramOptions {
            verify: true,
            ..ProgramOptions::default()
        };

        self.client.program(image, &options).await?;
        self.client.reset(ResetMode::Run).await
    }

    /// Returns the byte order to use for elements of `width`.
    ///
    /// One byte has no byte order, thus an 8-bit access sends nothing.
    ///
    /// # Errors
    ///
    /// [`Error::UnexpectedReply`] when the connection has no current target, and the
    /// errors of [`Client::current_target`] and [`Client::target_properties`].
    async fn endian_for(&mut self, width: Width) -> Result<Endian, Error> {
        if width == Width::Bits8 {
            return Ok(Endian::Little);
        }

        if let Some(endian) = self.endian {
            return Ok(endian);
        }

        let name = self
            .client
            .current_target()
            .await?
            .ok_or_else(|| Error::unexpected("target current", ""))?;
        let endian = self.client.target_properties(&name).await?.endian;
        self.endian = Some(endian);

        Ok(endian)
    }
}

impl<S> TargetControl for OpenOcdTarget<S>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    type Error = Error;

    async fn reset_run(&mut self) -> Result<(), Error> {
        self.client.reset(ResetMode::Run).await
    }

    async fn reset_halt(&mut self) -> Result<(), Error> {
        self.client.reset(ResetMode::Halt).await
    }

    async fn halt(&mut self) -> Result<(), Error> {
        self.client.halt(self.halt_timeout).await
    }

    async fn resume(&mut self) -> Result<(), Error> {
        self.client.resume().await
    }

    async fn read_memory(&mut self, address: u64, data: &mut [u8]) -> Result<(), Error> {
        check_span(address, data.len())?;
        if data.is_empty() {
            return Ok(());
        }

        let width = access_width(address, data.len());
        let endian = self.endian_for(width).await?;
        let size = element_bytes(width);
        let mut chunk_address = address;

        for chunk in data.chunks_mut(MAX_MEMORY_ELEMENTS.saturating_mul(size)) {
            let count = chunk.chunks_exact(size).len();
            let values = self.client.read_memory(chunk_address, width, count).await?;

            for (bytes, value) in chunk.chunks_exact_mut(size).zip(values) {
                store(bytes, value, endian);
            }

            chunk_address = advance(chunk_address, chunk.len());
        }

        Ok(())
    }

    async fn write_memory(&mut self, address: u64, data: &[u8]) -> Result<(), Error> {
        check_span(address, data.len())?;
        if data.is_empty() {
            return Ok(());
        }

        let width = access_width(address, data.len());
        let endian = self.endian_for(width).await?;
        let size = element_bytes(width);
        let mut chunk_address = address;

        for chunk in data.chunks(MAX_MEMORY_ELEMENTS.saturating_mul(size)) {
            let values: Vec<u64> = chunk
                .chunks_exact(size)
                .map(|bytes| load(bytes, endian))
                .collect();
            self.client
                .write_memory(chunk_address, width, &values)
                .await?;

            chunk_address = advance(chunk_address, chunk.len());
        }

        Ok(())
    }
}

/// Makes sure that `length` bytes from `address` up are in the address space.
///
/// # Errors
///
/// [`Error::InvalidArgument`] when the last byte is above `u64::MAX`.
fn check_span(address: u64, length: usize) -> Result<(), Error> {
    let last = u64::try_from(length)
        .ok()
        .and_then(|length| address.checked_add(length.saturating_sub(1)));

    match last {
        Some(_) => Ok(()),
        None => Err(Error::InvalidArgument {
            reason: "the memory range goes past the end of the address space",
        }),
    }
}

/// Selects the element width for a range: 32 bits if the address and the length are
/// multiples of 4, and 8 bits in each other case.
fn access_width(address: u64, length: usize) -> Width {
    if address.trailing_zeros() >= 2 && length.trailing_zeros() >= 2 {
        Width::Bits32
    } else {
        Width::Bits8
    }
}

/// Returns the number of bytes in one element of a width that [`access_width`] selects.
fn element_bytes(width: Width) -> usize {
    match width {
        Width::Bits32 => 4,
        _ => 1,
    }
}

/// Returns the address `bytes` above `address`.
///
/// [`check_span`] checked the range. Thus only the address after the last chunk can be
/// above `u64::MAX`. That address saturates, and no request uses it.
fn advance(address: u64, bytes: usize) -> u64 {
    u64::try_from(bytes).map_or(u64::MAX, |bytes| address.saturating_add(bytes))
}

/// Writes the low `bytes.len()` bytes of `value` to `bytes`, in the byte order `endian`.
fn store(bytes: &mut [u8], value: u64, endian: Endian) {
    match endian {
        Endian::Little => {
            for (target, source) in bytes.iter_mut().zip(value.to_le_bytes()) {
                *target = source;
            }
        }
        Endian::Big => {
            let low_first = value.to_be_bytes().into_iter().rev();

            for (target, source) in bytes.iter_mut().rev().zip(low_first) {
                *target = source;
            }
        }
    }
}

/// Reads the element that `bytes` holds in the byte order `endian`. At most 8 bytes count.
fn load(bytes: &[u8], endian: Endian) -> u64 {
    let mut buffer = [0_u8; 8];

    match endian {
        Endian::Little => {
            for (target, source) in buffer.iter_mut().zip(bytes) {
                *target = *source;
            }

            u64::from_le_bytes(buffer)
        }
        Endian::Big => {
            for (target, source) in buffer.iter_mut().rev().zip(bytes.iter().rev()) {
                *target = *source;
            }

            u64::from_be_bytes(buffer)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::testing::{all, assert_sent, block_on, scripted};
    use crate::tcl::script::ScriptedStream;

    /// The reply to `target current` in the tests.
    const CURRENT: &str = "0 t.cpu";

    /// The command that asks for the type and the byte order of the target `t.cpu`.
    const PROPERTIES: &str = r#"list ["t.cpu" cget -type] ["t.cpu" cget -endian]"#;

    /// Makes a backend that gets `replies` in order and does not probe capabilities.
    fn target(replies: &[&str]) -> OpenOcdTarget<ScriptedStream> {
        OpenOcdTarget::new(scripted(all(), replies))
    }

    /// Each run control method sends its one command, and `halt` carries the time limit.
    #[test]
    fn run_control_commands() {
        let mut target =
            target(&["0 ", "0 ", "0 ", "0 "]).with_halt_timeout(Duration::from_millis(250));

        block_on(target.reset_run()).unwrap();
        block_on(target.reset_halt()).unwrap();
        block_on(target.halt()).unwrap();
        block_on(target.resume()).unwrap();

        assert_sent(
            target.into_inner(),
            &["reset run", "reset halt", "halt 250", "resume"],
        );
    }

    /// A range that is not aligned uses 8-bit elements and asks for no byte order.
    #[test]
    fn unaligned_range_uses_bytes() {
        let mut target = target(&["0 0x12 0x34 0x56", "0 0xaa 0xbb 0xcc 0xdd", "0 ", "0 "]);
        let mut three = [0; 3];
        let mut four = [0; 4];

        block_on(target.read_memory(0x2000_0000, &mut three)).unwrap();
        block_on(target.read_memory(0x2000_0002, &mut four)).unwrap();
        block_on(target.write_memory(0x2000_0000, &[1, 2])).unwrap();
        block_on(target.write_memory(0x2000_0001, &[1, 2, 3, 4])).unwrap();

        assert_eq!(three, [0x12, 0x34, 0x56]);
        assert_eq!(four, [0xaa, 0xbb, 0xcc, 0xdd]);
        assert_sent(
            target.into_inner(),
            &[
                "read_memory 0x20000000 8 3",
                "read_memory 0x20000002 8 4",
                "write_memory 0x20000000 8 {0x1 0x2}",
                "write_memory 0x20000001 8 {0x1 0x2 0x3 0x4}",
            ],
        );
    }

    /// Target bytes `12 34 56 78` come as `0x78563412` from a little-endian target. The
    /// buffer has them in address order, and the write is the exact inverse. The byte
    /// order is asked for one time.
    #[test]
    fn aligned_range_on_a_little_endian_target() {
        let mut target = target(&[
            CURRENT,
            "0 cortex_m little",
            "0 0x78563412 0xefcdab90",
            "0 ",
        ]);
        let mut data = [0; 8];

        block_on(target.read_memory(0x0800_0000, &mut data)).unwrap();
        block_on(target.write_memory(0x2000_0000, &data)).unwrap();

        assert_eq!(data, [0x12, 0x34, 0x56, 0x78, 0x90, 0xab, 0xcd, 0xef]);
        assert_sent(
            target.into_inner(),
            &[
                "target current",
                PROPERTIES,
                "read_memory 0x8000000 32 2",
                "write_memory 0x20000000 32 {0x78563412 0xefcdab90}",
            ],
        );
    }

    /// The same target bytes come as `0x12345678` from a big-endian target and give the
    /// same buffer. The write is the exact inverse.
    #[test]
    fn aligned_range_on_a_big_endian_target() {
        let mut target = target(&[CURRENT, "0 arm946e big", "0 0x12345678 0x90abcdef", "0 "]);
        let mut data = [0; 8];

        block_on(target.read_memory(0x0800_0000, &mut data)).unwrap();
        block_on(target.write_memory(0x2000_0000, &data)).unwrap();

        assert_eq!(data, [0x12, 0x34, 0x56, 0x78, 0x90, 0xab, 0xcd, 0xef]);
        assert_sent(
            target.into_inner(),
            &[
                "target current",
                PROPERTIES,
                "read_memory 0x8000000 32 2",
                "write_memory 0x20000000 32 {0x12345678 0x90abcdef}",
            ],
        );
    }

    /// The kept byte order does not outlive a use of the inner client, because the
    /// caller can select another target there.
    #[test]
    fn inner_client_drops_the_byte_order() {
        let mut target = target(&[
            CURRENT,
            "0 cortex_m little",
            "0 0x1",
            "0 ",
            "0 other.cpu",
            "0 arm946e big",
            "0 0x1",
        ]);
        let mut data = [0; 4];

        block_on(target.read_memory(0, &mut data)).unwrap();
        assert_eq!(data, [1, 0, 0, 0]);

        block_on(target.client().select_target("other.cpu")).unwrap();
        block_on(target.read_memory(0, &mut data)).unwrap();
        assert_eq!(data, [0, 0, 0, 1]);

        assert_sent(
            target.into_inner(),
            &[
                "target current",
                PROPERTIES,
                "read_memory 0x0 32 1",
                r#"targets "other.cpu""#,
                "target current",
                r#"list ["other.cpu" cget -type] ["other.cpu" cget -endian]"#,
                "read_memory 0x0 32 1",
            ],
        );
    }

    /// Without a current target, a 32-bit access fails before it touches memory.
    #[test]
    fn no_current_target_is_an_error() {
        let mut target = target(&["0 "]);

        assert!(matches!(
            block_on(target.write_memory(0, &[0; 4])),
            Err(Error::UnexpectedReply { command, reply })
                if command == "target current" && reply.is_empty()
        ));
        assert_sent(target.into_inner(), &["target current"]);
    }

    /// Builds the reply to a read of `count` elements that all have the value `value`.
    fn reply_of(value: &str, count: usize) -> String {
        format!("0 {}", vec![value; count].join(" "))
    }

    /// 65537 bytes at 8 bits go in two requests: 65536 elements, then one element at
    /// the address `0x10000` above.
    #[test]
    fn byte_range_is_split_at_the_element_limit() {
        let full = reply_of("0x5a", MAX_MEMORY_ELEMENTS);
        let mut target = target(&[&full, "0 0xa5", "0 ", "0 "]);
        let mut data = vec![0; MAX_MEMORY_ELEMENTS + 1];

        block_on(target.read_memory(0x2000_0000, &mut data)).unwrap();

        assert!(data[..MAX_MEMORY_ELEMENTS].iter().all(|byte| *byte == 0x5a));
        assert_eq!(data[MAX_MEMORY_ELEMENTS], 0xa5);

        block_on(target.write_memory(0x2000_0000, &data)).unwrap();

        let first_write = format!(
            "write_memory 0x20000000 8 {{{}}}",
            vec!["0x5a"; MAX_MEMORY_ELEMENTS].join(" ")
        );
        assert_sent(
            target.into_inner(),
            &[
                "read_memory 0x20000000 8 65536",
                "read_memory 0x20010000 8 1",
                &first_write,
                "write_memory 0x20010000 8 {0xa5}",
            ],
        );
    }

    /// A 32-bit range is split after 65536 elements, which are `0x40000` bytes.
    #[test]
    fn word_range_is_split_at_the_element_limit() {
        let full = reply_of("0x04030201", MAX_MEMORY_ELEMENTS);
        let mut target = target(&[CURRENT, "0 cortex_m little", &full, "0 0x08070605"]);
        let mut data = vec![0; MAX_MEMORY_ELEMENTS * 4 + 4];

        block_on(target.read_memory(0x2000_0000, &mut data)).unwrap();

        assert_eq!(data[..4], [1, 2, 3, 4]);
        assert_eq!(data[MAX_MEMORY_ELEMENTS * 4 - 4..][..4], [1, 2, 3, 4]);
        assert_eq!(data[MAX_MEMORY_ELEMENTS * 4..], [5, 6, 7, 8]);
        assert_sent(
            target.into_inner(),
            &[
                "target current",
                PROPERTIES,
                "read_memory 0x20000000 32 65536",
                "read_memory 0x20040000 32 1",
            ],
        );
    }

    /// The complete range is checked before the first request. The last byte of the
    /// address space is a valid range, and an empty buffer sends nothing.
    #[test]
    fn range_limits() {
        let mut target = target(&["0 0x7f", "0 "]);
        let mut long = vec![0; MAX_MEMORY_ELEMENTS + 2];
        let mut one = [0; 1];

        assert!(matches!(
            block_on(target.read_memory(u64::MAX - 0x1_0000, &mut long)),
            Err(Error::InvalidArgument { .. })
        ));
        assert!(matches!(
            block_on(target.write_memory(u64::MAX, &[1, 2])),
            Err(Error::InvalidArgument { .. })
        ));
        block_on(target.read_memory(0x2000_0000, &mut [])).unwrap();
        block_on(target.write_memory(0x2000_0000, &[])).unwrap();

        block_on(target.read_memory(u64::MAX, &mut one)).unwrap();
        block_on(target.write_memory(u64::MAX, &one)).unwrap();

        assert_eq!(one, [0x7f]);
        assert_sent(
            target.into_inner(),
            &[
                "read_memory 0xffffffffffffffff 8 1",
                "write_memory 0xffffffffffffffff 8 {0x7f}",
            ],
        );
    }

    /// A failure in the second request of a write leaves the first request in effect
    /// and sends no third one.
    #[test]
    fn write_stops_at_the_first_failure() {
        let mut target = target(&["0 ", "1 NONE write_memory: failed to write memory"]);
        let data = vec![0; MAX_MEMORY_ELEMENTS * 2 + 1];

        assert!(matches!(
            block_on(target.write_memory(0x2000_0000, &data)),
            Err(Error::Command { code: 1, .. })
        ));

        let chunk = vec!["0x0"; MAX_MEMORY_ELEMENTS].join(" ");
        assert_sent(
            target.into_inner(),
            &[
                &format!("write_memory 0x20000000 8 {{{chunk}}}"),
                &format!("write_memory 0x20010000 8 {{{chunk}}}"),
            ],
        );
    }

    /// The errors of OpenOCD arrive as the typed client classifies them.
    #[test]
    fn errors_are_the_errors_of_the_client() {
        let mut target = target(&[
            "-304 NONE ",
            "-4 NONE ",
            "1 NONE read_memory: failed to read memory",
            "0 0x1 0x2",
        ]);
        let mut one = [0; 1];

        assert!(matches!(
            block_on(target.resume()),
            Err(Error::TargetNotHalted { .. })
        ));
        assert!(matches!(
            block_on(target.halt()),
            Err(Error::NoDetail { code: -4 })
        ));
        assert!(matches!(
            block_on(target.read_memory(0x1, &mut one)),
            Err(Error::Command { code: 1, message }) if message == "read_memory: failed to read memory"
        ));
        assert!(matches!(
            block_on(target.read_memory(0x1, &mut one)),
            Err(Error::UnexpectedReply { .. })
        ));
        assert!(matches!(
            block_on(target.reset_run()),
            Err(Error::Tcl(crate::tcl::Error::Disconnected))
        ));
    }

    /// Flash-then-run sends `program` with `verify` and then `reset run`.
    #[test]
    fn flash_and_run_programs_then_resets() {
        let mut target = target(&["0 ", "0 "]);

        block_on(target.flash_and_run("build/fw.elf")).unwrap();

        assert_sent(
            target.into_inner(),
            &[r#"program "build/fw.elf" verify"#, "reset run"],
        );
    }

    /// A failed verification sends no reset, and a refused path sends nothing.
    #[test]
    fn flash_and_run_stops_at_a_failure() {
        let mut target = target(&["1 NONE ** Verify Failed **"]);

        assert!(matches!(
            block_on(target.flash_and_run("fw.elf")),
            Err(Error::Command { code: 1, message }) if message == "** Verify Failed **"
        ));
        assert!(matches!(
            block_on(target.flash_and_run("C:\\fw.elf")),
            Err(Error::InvalidArgument { .. })
        ));
        assert_sent(target.into_inner(), &[r#"program "fw.elf" verify"#]);
    }

    /// The byte helpers are exact inverses for each byte order.
    #[test]
    fn store_and_load_are_inverses() {
        for endian in [Endian::Little, Endian::Big] {
            let mut bytes = [0; 4];

            store(&mut bytes, 0x1234_5678, endian);

            assert_eq!(load(&bytes, endian), 0x1234_5678, "{endian:?}");
        }

        assert_eq!(load(&[0x12, 0x34, 0x56, 0x78], Endian::Big), 0x1234_5678);
        assert_eq!(load(&[0x12, 0x34, 0x56, 0x78], Endian::Little), 0x7856_3412);
    }
}
