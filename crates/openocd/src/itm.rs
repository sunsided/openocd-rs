//! A decoder for the ITM packet stream of a Cortex-M target, as SWO carries it.
//!
//! The Instrumentation Trace Macrocell (ITM) of a Cortex-M3, M4 or M7 sends the writes of
//! the firmware to its stimulus ports as packets. With SWO in UART mode, the TPIU sends
//! these packets without a frame, and OpenOCD gives them to a notification connection
//! with trace data (`Notification::Trace`, after `<tpiu> configure -output -`; see
//! [`Client::swo_start`](crate::client::Client::swo_start)).
//!
//! [`ItmDecoder`] takes the bytes in pieces of each size and gives the stimulus port
//! writes. It needs no clock and no configuration. It skips the packets that are not
//! stimulus port writes and counts them.
//!
//! ```
//! use openocd::itm::ItmDecoder;
//!
//! let mut decoder = ItmDecoder::new();
//! let mut writes = Vec::new();
//!
//! // One byte `h` and then the two bytes `i\n` on stimulus port 0, split across reads.
//! decoder.push(&[0x01, b'h', 0x02, b'i'], &mut writes);
//! decoder.push(&[b'\n'], &mut writes);
//!
//! let text: Vec<u8> = writes.iter().flat_map(|write| write.data().to_vec()).collect();
//! assert_eq!(text, b"hi\n");
//! assert!(writes.iter().all(|write| write.port() == 0));
//! ```
//!
//! # Packet format
//!
//! From the ARMv7-M Architecture Reference Manual (ARM DDI 0403E), appendix D4 "Debug ITM
//! and DWT Packet Protocol". Each packet starts with a header byte:
//!
//! | Header bits | Packet | Payload |
//! |---|---|---|
//! | `0000_0000` | Synchronization (at least 47 zero bits, then a one bit: `00 00 00 00 00 80`) | none |
//! | `0111_0000` | Overflow: the ITM lost packets | none |
//! | `11cc_0000` | Local timestamp, format 1 | 1 to 4 bytes, bit 7 set means more |
//! | `0ttt_0000` (`ttt` not `000`, not `111`) | Local timestamp, format 2 | none |
//! | `1001_0100` | Global timestamp 1 | 1 to 4 bytes, bit 7 set means more |
//! | `1011_0100` | Global timestamp 2 | 1 to 6 bytes, bit 7 set means more |
//! | `cxxx_1s00` | Extension | when `c` is 1: 1 to 4 bytes, bit 7 set means more |
//! | `aaaa_a0ss` (`ss` not `00`) | Instrumentation: a write to stimulus port `aaaaa` | `ss`: `01` 1 byte, `10` 2 bytes, `11` 4 bytes |
//! | `aaaa_a1ss` (`ss` not `00`) | Hardware source (DWT) | as above |
//!
//! The payload of an instrumentation packet is little-endian: the first byte is the
//! lowest byte of the value that the firmware wrote. A firmware that writes text one byte
//! at a time makes packets with one byte each.
//!
//! Other headers are reserved. The decoder skips them as one byte, and so it skips the
//! zero bytes and the `0x80` of a synchronization packet.
//!
//! # Limits
//!
//! - The TPIU formatter frames of the synchronous trace port are not decoded. SWO in UART
//!   or Manchester mode sends no frames (OpenOCD turns the formatter off for them).
//! - The first bytes after the start of a capture can be the middle of a packet. The
//!   decoder reads them as headers and can give a wrong write until it meets a real
//!   header. A synchronization packet or a gap in the output of the firmware ends that.
//! - Timestamps and hardware source packets are skipped, not decoded.

#[cfg(test)]
mod proptests;

/// The largest number of stimulus ports: the port number has 5 bits.
pub const PORTS: u8 = 32;

/// One write of the firmware to a stimulus port: 1, 2 or 4 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StimulusWrite {
    /// The stimulus port, 0 to 31.
    port: u8,
    /// The number of valid bytes in `bytes`: 1, 2 or 4.
    length: u8,
    /// The payload, the first byte first. The bytes after `length` are zero.
    bytes: [u8; 4],
}

impl StimulusWrite {
    /// Makes a write of `data` to `port`. Returns `None` when `port` is 32 or more, or
    /// when `data` does not have 1, 2 or 4 bytes.
    #[must_use]
    pub fn new(port: u8, data: &[u8]) -> Option<Self> {
        let length = u8::try_from(data.len()).ok()?;

        if port >= PORTS || !matches!(length, 1 | 2 | 4) {
            return None;
        }

        let mut bytes = [0; 4];
        bytes.get_mut(..data.len())?.copy_from_slice(data);

        Some(Self {
            port,
            length,
            bytes,
        })
    }

    /// Returns the stimulus port, 0 to 31.
    #[must_use]
    pub fn port(&self) -> u8 {
        self.port
    }

    /// Returns the bytes of the write, the first byte first: 1, 2 or 4 bytes.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        self.bytes
            .get(..usize::from(self.length))
            .unwrap_or_default()
    }

    /// Returns the packet of this write: the header and the payload.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let size = match self.length {
            1 => 0b01,
            2 => 0b10,
            _ => 0b11,
        };
        let mut packet = vec![(self.port << 3) | size];
        packet.extend_from_slice(self.data());

        packet
    }
}

/// What the decoder expects as the next byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// A header byte.
    Header,
    /// The payload of a stimulus port write.
    Stimulus {
        /// The stimulus port.
        port: u8,
        /// The number of payload bytes: 1, 2 or 4.
        length: u8,
        /// The number of payload bytes read so far.
        read: u8,
        /// The payload bytes read so far.
        bytes: [u8; 4],
    },
    /// The payload of a hardware source packet: bytes to skip.
    Skip {
        /// The number of bytes left.
        left: u8,
    },
    /// The payload of a timestamp or extension packet: bytes with bit 7 as the
    /// continuation bit.
    Continuation {
        /// The largest number of bytes left.
        left: u8,
    },
}

/// A push decoder for the ITM packet stream. See the [module docs](self).
///
/// The decoder keeps an incomplete packet at the end of a call for the next call. Thus a
/// stream gives the same writes in pieces of each size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItmDecoder {
    /// What the next byte is.
    state: State,
    /// The number of overflow packets.
    overflows: u64,
    /// The number of bytes that were not part of a stimulus port write.
    skipped: u64,
}

impl Default for ItmDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl ItmDecoder {
    /// Makes a decoder that expects a header byte.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: State::Header,
            overflows: 0,
            skipped: 0,
        }
    }

    /// Decodes `bytes` and adds each complete stimulus port write to `writes`, in the
    /// sequence of the stream.
    pub fn push(&mut self, bytes: &[u8], writes: &mut Vec<StimulusWrite>) {
        for &byte in bytes {
            if let Some(write) = self.byte(byte) {
                writes.push(write);
            }
        }
    }

    /// Returns the number of overflow packets: each one means that the ITM lost packets.
    #[must_use]
    pub fn overflows(&self) -> u64 {
        self.overflows
    }

    /// Returns the number of bytes that were not part of a stimulus port write: the
    /// synchronization, timestamp, extension, hardware source and reserved packets.
    #[must_use]
    pub fn skipped(&self) -> u64 {
        self.skipped
    }

    /// Reports if the decoder is between two packets.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.state == State::Header
    }

    /// Decodes one byte. Returns the write that it completes.
    fn byte(&mut self, byte: u8) -> Option<StimulusWrite> {
        match self.state {
            State::Header => {
                self.header(byte);
                None
            }
            State::Stimulus {
                port,
                length,
                read,
                mut bytes,
            } => {
                if let Some(slot) = bytes.get_mut(usize::from(read)) {
                    *slot = byte;
                }

                let read = read.saturating_add(1);

                if read < length {
                    self.state = State::Stimulus {
                        port,
                        length,
                        read,
                        bytes,
                    };
                    return None;
                }

                self.state = State::Header;
                Some(StimulusWrite {
                    port,
                    length,
                    bytes,
                })
            }
            State::Skip { left } => {
                self.count_skipped();
                self.state = match left.saturating_sub(1) {
                    0 => State::Header,
                    left => State::Skip { left },
                };
                None
            }
            State::Continuation { left } => {
                self.count_skipped();
                let left = left.saturating_sub(1);
                self.state = if byte & 0x80 == 0 || left == 0 {
                    State::Header
                } else {
                    State::Continuation { left }
                };
                None
            }
        }
    }

    /// Reads a header byte and selects the state for the payload.
    fn header(&mut self, byte: u8) {
        let size = byte & 0b11;

        if size != 0 {
            let length = if size == 0b11 { 4 } else { size };

            self.state = if byte & 0b100 == 0 {
                State::Stimulus {
                    port: byte >> 3,
                    length,
                    read: 0,
                    bytes: [0; 4],
                }
            } else {
                self.count_skipped();
                State::Skip { left: length }
            };
            return;
        }

        self.count_skipped();

        self.state = match byte {
            0x70 => {
                self.overflows = self.overflows.saturating_add(1);
                State::Header
            }
            // Local timestamp format 1, global timestamps 1 and 2.
            0xC0 | 0xD0 | 0xE0 | 0xF0 | 0x94 => State::Continuation { left: 4 },
            0xB4 => State::Continuation { left: 6 },
            // Extension with the continuation bit.
            _ if byte & 0b1000_1000 == 0b1000_1000 => State::Continuation { left: 4 },
            // Synchronization, its end after zero bytes, local timestamp format 2, an
            // extension without payload and reserved headers: one byte.
            _ => State::Header,
        };
    }

    /// Counts one byte that is not part of a stimulus port write.
    fn count_skipped(&mut self) {
        self.skipped = self.skipped.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decodes `bytes` in one piece.
    fn decode(bytes: &[u8]) -> (Vec<StimulusWrite>, ItmDecoder) {
        let mut decoder = ItmDecoder::new();
        let mut writes = Vec::new();
        decoder.push(bytes, &mut writes);

        (writes, decoder)
    }

    /// Returns the bytes of the writes to `port`.
    fn text(writes: &[StimulusWrite], port: u8) -> Vec<u8> {
        writes
            .iter()
            .filter(|write| write.port() == port)
            .flat_map(|write| write.data().to_vec())
            .collect()
    }

    /// Writes of each size and port; the payload is little-endian in the stream.
    #[test]
    fn stimulus_writes() {
        let (writes, decoder) = decode(&[
            0x01, b'a', // port 0, 1 byte
            0x0A, b'b', b'c', // port 1, 2 bytes
            0xFB, 1, 2, 3, 4, // port 31, 4 bytes
        ]);

        assert_eq!(
            writes,
            [
                StimulusWrite::new(0, b"a").unwrap(),
                StimulusWrite::new(1, b"bc").unwrap(),
                StimulusWrite::new(31, &[1, 2, 3, 4]).unwrap(),
            ]
        );
        assert_eq!(decoder.skipped(), 0);
        assert!(decoder.is_idle(), "a packet is pending");
    }

    /// Synchronization, overflow, timestamps, extensions and hardware packets are
    /// skipped; the writes around them stay.
    #[test]
    fn other_packets_are_skipped() {
        let (writes, decoder) = decode(&[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x80, // synchronization
            0x01, b'x', //
            0x70, // overflow
            0xC0, 0x81, 0x01, // local timestamp format 1, 2 payload bytes
            0x30, // local timestamp format 2
            0x94, 0x80, 0x80, 0x00, // global timestamp 1
            0xB4, 0x80, 0x80, 0x80, 0x80, 0x80, 0x00, // global timestamp 2, 6 bytes
            0x08, // extension without payload
            0x88, 0x81, 0x00, // extension with 2 payload bytes
            0x05, 0x11, // hardware source, 1 byte
            0x47, 1, 2, 3, 4, // hardware source, 4 bytes
            0x01, b'y',
        ]);

        assert_eq!(text(&writes, 0), b"xy");
        assert_eq!(writes.len(), 2);
        assert_eq!(decoder.overflows(), 1);
        assert_eq!(decoder.skipped(), 33);
    }

    /// A continuation payload ends at its limit even when bit 7 stays set.
    #[test]
    fn continuation_has_a_limit() {
        let (writes, _) = decode(&[0xC0, 0x80, 0x80, 0x80, 0x80, 0x01, b'z']);

        assert_eq!(text(&writes, 0), b"z");
    }

    /// A packet split across two pushes gives the same write.
    #[test]
    fn packets_span_pushes() {
        let mut decoder = ItmDecoder::new();
        let mut writes = Vec::new();

        decoder.push(&[0xFB, 1], &mut writes);
        assert!(writes.is_empty(), "{writes:?}");
        assert!(!decoder.is_idle(), "the packet is not pending");

        decoder.push(&[2, 3], &mut writes);
        decoder.push(&[4], &mut writes);
        assert_eq!(writes, [StimulusWrite::new(31, &[1, 2, 3, 4]).unwrap()]);
    }

    /// The constructor refuses ports and sizes that a packet cannot carry.
    #[test]
    fn write_constructor_checks() {
        assert!(StimulusWrite::new(32, b"a").is_none(), "port 32");
        assert!(StimulusWrite::new(0, b"").is_none(), "no byte");
        assert!(StimulusWrite::new(0, b"abc").is_none(), "3 bytes");
        assert!(StimulusWrite::new(0, b"abcde").is_none(), "5 bytes");
        assert_eq!(
            StimulusWrite::new(3, b"ab").unwrap().encode(),
            [0x1A, b'a', b'b']
        );
    }

    /// The packets that the test firmware makes for a line (synthetic): one packet for
    /// each byte of the text, after a synchronization packet.
    #[test]
    fn firmware_line() {
        let mut stream = vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x80];

        for byte in b"loop 3 value 9\n" {
            stream.extend_from_slice(&[0x01, *byte]);
        }

        let (writes, _) = decode(&stream);

        assert_eq!(text(&writes, 0), b"loop 3 value 9\n");
    }

    /// The first 96 bytes of a real capture: SWO of the test firmware on an STM32F3
    /// Discovery through an STLINK-V3 and OpenOCD 0.12.0 at 2 MHz, as `target_trace`
    /// notifications gave it.
    #[test]
    fn observed_capture() {
        let capture = [
            0x01, 0x6c, 0x01, 0x6f, 0x01, 0x6f, 0x01, 0x70, 0x01, 0x20, 0x01, 0x34, 0x01, 0x20,
            0x01, 0x76, 0x01, 0x61, 0x01, 0x6c, 0x01, 0x75, 0x01, 0x65, 0x01, 0x20, 0x01, 0x31,
            0x01, 0x36, 0x01, 0x0a, 0x01, 0x6c, 0x01, 0x6f, 0x01, 0x6f, 0x01, 0x70, 0x01, 0x20,
            0x01, 0x35, 0x01, 0x20, 0x01, 0x76, 0x01, 0x61, 0x01, 0x6c, 0x01, 0x75, 0x01, 0x65,
            0x01, 0x20, 0x01, 0x32, 0x01, 0x35, 0x01, 0x0a, 0x01, 0x6c, 0x01, 0x6f, 0x01, 0x6f,
            0x01, 0x70, 0x01, 0x20, 0x01, 0x36, 0x01, 0x20, 0x01, 0x76, 0x01, 0x61, 0x01, 0x6c,
            0x01, 0x75, 0x01, 0x65, 0x01, 0x20, 0x01, 0x33, 0x01, 0x36, 0x01, 0x0a,
        ];

        let (writes, decoder) = decode(&capture);

        assert_eq!(
            text(&writes, 0),
            b"loop 4 value 16\nloop 5 value 25\nloop 6 value 36\n"
        );
        assert_eq!(decoder.skipped(), 0);
        assert!(decoder.is_idle(), "a packet is pending");
    }
}
