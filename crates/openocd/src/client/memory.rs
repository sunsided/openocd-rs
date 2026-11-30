//! Memory access on the current target.

use futures_lite::io::{AsyncRead, AsyncWrite};

use super::parse::{hex, number};
use super::{Client, Error};
use crate::tcl::parse_list;

/// The largest number of elements in one memory request.
///
/// `read_memory` and `write_memory` of OpenOCD 0.12.0 refuse more than 65536 elements
/// (`target_jim_read_memory` in `src/target/target.c`). The client checks the limit before
/// it sends a request. At this limit, the longest request is below
/// [`MAX_REQUEST`](crate::tcl::MAX_REQUEST) and the longest reply is below 2 MiB. Split a
/// larger range into more than one call.
pub const MAX_MEMORY_ELEMENTS: usize = 65_536;

/// The size of one memory element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Width {
    /// 8 bits: one byte.
    Bits8,

    /// 16 bits.
    Bits16,

    /// 32 bits.
    Bits32,

    /// 64 bits.
    Bits64,
}

impl Width {
    /// Returns the number of bits in one element.
    #[must_use]
    pub const fn bits(self) -> u32 {
        match self {
            Self::Bits8 => 8,
            Self::Bits16 => 16,
            Self::Bits32 => 32,
            Self::Bits64 => 64,
        }
    }

    /// Returns the number of bytes in one element.
    #[must_use]
    pub const fn bytes(self) -> u64 {
        match self {
            Self::Bits8 => 1,
            Self::Bits16 => 2,
            Self::Bits32 => 4,
            Self::Bits64 => 8,
        }
    }

    /// Returns the largest value that fits in one element.
    #[must_use]
    pub const fn max_value(self) -> u64 {
        match self {
            Self::Bits8 => 0xff,
            Self::Bits16 => 0xffff,
            Self::Bits32 => 0xffff_ffff,
            Self::Bits64 => u64::MAX,
        }
    }

    /// Returns the letter that the `md` and `mw` commands use for this size.
    const fn letter(self) -> char {
        match self {
            Self::Bits8 => 'b',
            Self::Bits16 => 'h',
            Self::Bits32 => 'w',
            Self::Bits64 => 'd',
        }
    }
}

impl<S> Client<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Reads `count` elements of `width` from the memory of the current target.
    ///
    /// The values are in the byte order of the host: OpenOCD converts them from the byte
    /// order of the target. A `count` of zero sends nothing.
    ///
    /// With the capability `read_memory`, sends `read_memory <address> <bits> <count>`.
    /// The reply is a Tcl list of numbers with the prefix `0x`, for example
    /// `0x20001000 0x8000131`. From the source of OpenOCD 0.12.0
    /// (`target_jim_read_memory` in `src/target/target.c`), not observed with content.
    ///
    /// Without it, sends `mdb`, `mdh`, `mdw` or `mdd` with `<address> <count>`. That reply
    /// is text for persons: lines of an address, a colon and hexadecimal values without a
    /// prefix, for example `0x20000000: 20001000 08000131`. From the source of OpenOCD
    /// 0.12.0 (`target_handle_md_output`), not observed. The format of versions before
    /// 0.12.0 was not examined.
    ///
    /// # Errors
    ///
    /// - [`Error::InvalidArgument`] when `count` is above [`MAX_MEMORY_ELEMENTS`] or the
    ///   range goes past the end of the address space. Nothing is sent.
    /// - [`Error::UnexpectedReply`] when the reply does not have exactly `count` values
    ///   that fit in `width`.
    /// - [`Error::Command`] with the text `read_memory: failed to read memory` when the
    ///   target refuses the access (OpenOCD 0.12.0; upstream master and the Espressif fork
    ///   give the text `failed to read memory` and the code `-4`). Observed. The `md`
    ///   commands give [`Error::NoDetail`].
    /// - See [`Error`] for the other errors.
    pub async fn read_memory(
        &mut self,
        address: u64,
        width: Width,
        count: usize,
    ) -> Result<Vec<u64>, Error> {
        check_range(address, width, count)?;
        if count == 0 {
            return Ok(Vec::new());
        }

        let modern = self.capabilities().await?.read_memory;
        let command = if modern {
            format!("read_memory {address:#x} {} {count}", width.bits())
        } else {
            format!("md{} {address:#x} {count}", width.letter())
        };

        let reply = self.run(&command).await?;
        let values = if modern {
            parse_value_list(&reply)
        } else {
            parse_dump(&reply)
        };

        values
            .filter(|values| values.len() == count)
            .filter(|values| values.iter().all(|value| *value <= width.max_value()))
            .ok_or_else(|| Error::unexpected(&command, &reply))
    }

    /// Writes `values` as elements of `width` to the memory of the current target.
    ///
    /// This is a destructive operation. An empty `values` sends nothing.
    ///
    /// With the capability `write_memory`, sends `write_memory <address> <bits> {<values>}`
    /// with each value in hexadecimal, for example `write_memory 0x20000000 32 {0x1 0x2}`.
    /// From the source of OpenOCD 0.12.0 (`target_jim_write_memory`), not observed with
    /// content: the reply is empty.
    ///
    /// Without it, sends one request with one `mwb`, `mwh`, `mww` or `mwd` command for
    /// each value: `mww 0x20000000 0x1; mww 0x20000004 0x2`. The first command that fails
    /// stops the request, and the values before it stay written.
    ///
    /// # Errors
    ///
    /// - [`Error::InvalidArgument`] when a value does not fit in `width`, when `values` is
    ///   longer than [`MAX_MEMORY_ELEMENTS`], or when the range goes past the end of the
    ///   address space. Nothing is sent.
    /// - [`Error::Command`] with the text `write_memory: failed to write memory` when the
    ///   target refuses the access. Observed.
    /// - See [`Error`] for the other errors.
    pub async fn write_memory(
        &mut self,
        address: u64,
        width: Width,
        values: &[u64],
    ) -> Result<(), Error> {
        check_range(address, width, values.len())?;
        if values.iter().any(|value| *value > width.max_value()) {
            return Err(Error::InvalidArgument {
                reason: "a value does not fit in the element width",
            });
        }

        if values.is_empty() {
            return Ok(());
        }

        let command = if self.capabilities().await?.write_memory {
            write_command(address, width, values)
        } else {
            fallback_write_command(address, width, values)?
        };
        self.run(&command).await?;

        Ok(())
    }
}

/// Makes sure that the count is in the limit and that the range does not wrap.
///
/// # Errors
///
/// [`Error::InvalidArgument`] for more than [`MAX_MEMORY_ELEMENTS`] elements and for a
/// range whose last byte is above `u64::MAX`.
fn check_range(address: u64, width: Width, count: usize) -> Result<(), Error> {
    if count > MAX_MEMORY_ELEMENTS {
        return Err(Error::InvalidArgument {
            reason: "the element count is above MAX_MEMORY_ELEMENTS",
        });
    }

    let last_offset = u64::try_from(count)
        .ok()
        .and_then(|count| count.checked_mul(width.bytes()))
        .map(|length| length.saturating_sub(1));

    match last_offset.and_then(|offset| address.checked_add(offset)) {
        Some(_) => Ok(()),
        None => Err(Error::InvalidArgument {
            reason: "the memory range goes past the end of the address space",
        }),
    }
}

/// Builds the `write_memory` command. The values are numbers, thus the braces are safe.
fn write_command(address: u64, width: Width, values: &[u64]) -> String {
    let list: Vec<String> = values.iter().map(|value| format!("{value:#x}")).collect();

    format!(
        "write_memory {address:#x} {} {{{}}}",
        width.bits(),
        list.join(" ")
    )
}

/// Builds one `mw` command for each value, with `; ` between the commands.
///
/// # Errors
///
/// [`Error::InvalidArgument`] when an element address is above `u64::MAX`.
/// [`check_range`] prevents this for a checked range.
fn fallback_write_command(address: u64, width: Width, values: &[u64]) -> Result<String, Error> {
    let mut commands = Vec::with_capacity(values.len());
    let mut element_address = Some(address);

    for value in values {
        let Some(current) = element_address else {
            return Err(Error::InvalidArgument {
                reason: "the memory range goes past the end of the address space",
            });
        };

        commands.push(format!("mw{} {current:#x} {value:#x}", width.letter()));
        element_address = current.checked_add(width.bytes());
    }

    Ok(commands.join("; "))
}

/// Reads the reply of `read_memory`: a Tcl list of numbers.
fn parse_value_list(reply: &str) -> Option<Vec<u64>> {
    parse_list(reply)
        .ok()?
        .iter()
        .map(|element| number(element))
        .collect()
}

/// Reads the reply of an `md` command.
///
/// Each line is an address, a colon and values in hexadecimal without a prefix. The
/// address is not checked. Empty lines are ignored.
fn parse_dump(reply: &str) -> Option<Vec<u64>> {
    let mut values = Vec::new();

    for line in reply.lines().filter(|line| !line.trim().is_empty()) {
        let (_, words) = line.split_once(':')?;

        for word in words.split_whitespace() {
            values.push(hex(word)?);
        }
    }

    Some(values)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{PROBE, all, assert_sent, block_on, none, scripted};
    use super::*;

    /// A `read_memory` reply as the source builds it: `0x%llx` values in a Tcl list.
    #[test]
    fn read_with_read_memory() {
        let mut client = scripted(all(), &["0 0x20001000 0x8000131 0x0", "0 0xff 0x0\n"]);

        assert_eq!(
            block_on(client.read_memory(0x0800_0000, Width::Bits32, 3)).unwrap(),
            [0x2000_1000, 0x0800_0131, 0]
        );
        assert_eq!(
            block_on(client.read_memory(u64::MAX - 1, Width::Bits8, 2)).unwrap(),
            [0xff, 0]
        );
        assert_sent(
            client,
            &[
                "read_memory 0x8000000 32 3",
                "read_memory 0xfffffffffffffffe 8 2",
            ],
        );
    }

    /// Each width sends its bit count, and a 64-bit value passes complete.
    #[test]
    fn read_widths() {
        let mut client = scripted(all(), &["0 0x1", "0 0x1", "0 0x1", "0 0xffffffffffffffff"]);

        for width in [Width::Bits8, Width::Bits16, Width::Bits32] {
            assert_eq!(block_on(client.read_memory(0, width, 1)).unwrap(), [1]);
        }

        assert_eq!(
            block_on(client.read_memory(0, Width::Bits64, 1)).unwrap(),
            [u64::MAX]
        );
        assert_sent(
            client,
            &[
                "read_memory 0x0 8 1",
                "read_memory 0x0 16 1",
                "read_memory 0x0 32 1",
                "read_memory 0x0 64 1",
            ],
        );
    }

    /// Replies with a wrong count, a wrong value or a value above the width are refused.
    #[test]
    fn read_refuses_malformed_replies() {
        for reply in [
            "0 ",
            "0 0x1",
            "0 0x1 0x2 0x3",
            "0 0x1 zz",
            "0 0x1 {0x2",
            "0 0x1 0x100",
        ] {
            let mut client = scripted(all(), &[reply]);

            assert!(
                matches!(
                    block_on(client.read_memory(0, Width::Bits8, 2)),
                    Err(Error::UnexpectedReply { command, .. }) if command == "read_memory 0x0 8 2"
                ),
                "{reply}"
            );
            assert_sent(client, &["read_memory 0x0 8 2"]);
        }
    }

    /// The observed failure text of `read_memory` stays as it is.
    #[test]
    fn read_failure_keeps_the_text() {
        let mut client = scripted(all(), &["1 NONE read_memory: failed to read memory"]);

        assert!(matches!(
            block_on(client.read_memory(0, Width::Bits32, 1)),
            Err(Error::Command { code: 1, message }) if message == "read_memory: failed to read memory"
        ));
        assert_sent(client, &["read_memory 0x0 32 1"]);
    }

    /// Without `read_memory`, the `md` command is sent and its lines are read. The
    /// fixture follows `target_handle_md_output`: 32 bytes for each line.
    #[test]
    fn read_with_fallback() {
        let words = "0 0x20000000: 20001000 08000131 00000000 00000001 00000002 00000003 00000004 00000005 \n\
                     0x20000020: ffffffff \n";
        let bytes = "0 0x00000000: 7f 45 \n";
        let mut client = scripted(
            none(),
            &[
                words,
                bytes,
                "0 0x00000000: 0001 \n",
                "0 0x00000000: 0000000000000001 \n",
            ],
        );

        assert_eq!(
            block_on(client.read_memory(0x2000_0000, Width::Bits32, 9)).unwrap(),
            [0x2000_1000, 0x0800_0131, 0, 1, 2, 3, 4, 5, 0xffff_ffff]
        );
        assert_eq!(
            block_on(client.read_memory(0, Width::Bits8, 2)).unwrap(),
            [0x7f, 0x45]
        );
        assert_eq!(
            block_on(client.read_memory(0, Width::Bits16, 1)).unwrap(),
            [1]
        );
        assert_eq!(
            block_on(client.read_memory(0, Width::Bits64, 1)).unwrap(),
            [1]
        );

        assert_sent(
            client,
            &["mdw 0x20000000 9", "mdb 0x0 2", "mdh 0x0 1", "mdd 0x0 1"],
        );
    }

    /// Fallback replies without a colon, with other text or with a wrong count are
    /// refused. The observed failure without text gives `NoDetail`.
    #[test]
    fn fallback_refuses_malformed_replies() {
        for reply in ["0 ", "0 20001000", "0 0x0: 0x1", "0 0x0: zz", "0 0x0: 1 2"] {
            let mut client = scripted(none(), &[reply]);

            assert!(
                matches!(
                    block_on(client.read_memory(0, Width::Bits32, 1)),
                    Err(Error::UnexpectedReply { .. })
                ),
                "{reply}"
            );
            assert_sent(client, &["mdw 0x0 1"]);
        }

        let mut client = scripted(none(), &["-4 NONE "]);
        assert!(matches!(
            block_on(client.read_memory(0, Width::Bits32, 2)),
            Err(Error::NoDetail { code: -4 })
        ));
        assert_sent(client, &["mdw 0x0 2"]);
    }

    /// The probe runs one time before the first memory request.
    #[test]
    fn read_probes_first() {
        let mut client = scripted(None, &["0 1 1 0 0 0 0 0 0", "0 0x1", "0 0x2"]);

        assert_eq!(
            block_on(client.read_memory(0, Width::Bits8, 1)).unwrap(),
            [1]
        );
        assert_eq!(
            block_on(client.read_memory(1, Width::Bits8, 1)).unwrap(),
            [2]
        );

        assert_sent(
            client,
            &[PROBE, "read_memory 0x0 8 1", "read_memory 0x1 8 1"],
        );
    }

    /// The write command carries each value in hexadecimal in one braced list.
    #[test]
    fn write_with_write_memory() {
        let mut client = scripted(all(), &["0 ", "0 "]);

        block_on(client.write_memory(0x2000_0000, Width::Bits32, &[1, 0xdead_beef])).unwrap();
        block_on(client.write_memory(0, Width::Bits64, &[u64::MAX])).unwrap();

        assert_sent(
            client,
            &[
                "write_memory 0x20000000 32 {0x1 0xdeadbeef}",
                "write_memory 0x0 64 {0xffffffffffffffff}",
            ],
        );
    }

    /// Without `write_memory`, one `mw` command for each value goes in one request.
    #[test]
    fn write_with_fallback() {
        let mut client = scripted(none(), &["0 ", "0 ", "-4 NONE "]);

        block_on(client.write_memory(0x2000_0000, Width::Bits32, &[1, 2])).unwrap();
        block_on(client.write_memory(0x10, Width::Bits8, &[0xff])).unwrap();
        assert!(matches!(
            block_on(client.write_memory(0, Width::Bits16, &[1, 2])),
            Err(Error::NoDetail { code: -4 })
        ));

        assert_sent(
            client,
            &[
                "mww 0x20000000 0x1; mww 0x20000004 0x2",
                "mwb 0x10 0xff",
                "mwh 0x0 0x1; mwh 0x2 0x2",
            ],
        );
    }

    /// The observed failure text of the write path is kept.
    #[test]
    fn write_failure_keeps_the_text() {
        let mut client = scripted(all(), &["1 NONE write_memory: failed to write memory"]);

        assert!(matches!(
            block_on(client.write_memory(0, Width::Bits8, &[1])),
            Err(Error::Command { code: 1, .. })
        ));
        assert_sent(client, &["write_memory 0x0 8 {0x1}"]);
    }

    /// Arguments that OpenOCD would refuse or cut are refused before a send.
    #[test]
    fn invalid_arguments_send_nothing() {
        let mut client = scripted(all(), &[]);
        let too_many = vec![0_u64; MAX_MEMORY_ELEMENTS + 1];

        for result in [
            block_on(client.read_memory(0, Width::Bits8, MAX_MEMORY_ELEMENTS + 1)).map(|_| ()),
            block_on(client.read_memory(u64::MAX, Width::Bits8, 2)).map(|_| ()),
            block_on(client.read_memory(u64::MAX - 6, Width::Bits64, 1)).map(|_| ()),
            block_on(client.write_memory(0, Width::Bits8, &too_many)),
            block_on(client.write_memory(0, Width::Bits8, &[0x100])),
            block_on(client.write_memory(0, Width::Bits16, &[0x1_0000])),
            block_on(client.write_memory(0, Width::Bits32, &[0x1_0000_0000])),
            block_on(client.write_memory(u64::MAX, Width::Bits16, &[1])),
        ] {
            assert!(matches!(result, Err(Error::InvalidArgument { .. })));
        }

        assert_eq!(
            block_on(client.read_memory(0, Width::Bits8, 0)).unwrap(),
            Vec::new()
        );
        block_on(client.write_memory(0, Width::Bits8, &[])).unwrap();
        assert_sent(client, &[]);
    }

    /// The last address of the address space is a valid range.
    #[test]
    fn range_check_limits() {
        assert!(check_range(u64::MAX, Width::Bits8, 1).is_ok());
        assert!(check_range(u64::MAX - 7, Width::Bits64, 1).is_ok());
        assert!(check_range(u64::MAX, Width::Bits8, 0).is_ok());
        assert!(check_range(0, Width::Bits64, MAX_MEMORY_ELEMENTS).is_ok());
    }

    /// The longest fallback write request stays below the request limit of OpenOCD.
    #[test]
    fn longest_fallback_request_fits() {
        let values = vec![u64::MAX; MAX_MEMORY_ELEMENTS];
        let command = fallback_write_command(u64::MAX - 0x8_0000, Width::Bits64, &values).unwrap();

        assert!(
            command.len() + 256 < crate::tcl::MAX_REQUEST,
            "{}",
            command.len()
        );
    }
}
