//! Base64 with the standard alphabet and padding (RFC 4648, section 4).
//!
//! DAP carries memory contents in this form, in `readMemory` and `writeMemory`. The
//! encoder writes padding. The decoder accepts the text with or without padding, and
//! refuses each other character, also white space.

use std::fmt;

/// The 64 characters of the standard alphabet, in the sequence of their values.
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// A text that is not base64, or that decodes to more bytes than permitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A character outside the alphabet, or padding at a wrong position.
    Character(usize),
    /// A length that no encoding has: one character after the last full group of four.
    Length,
    /// The text decodes to more bytes than the limit. The value is the byte count.
    TooLarge(usize),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Character(offset) => write!(f, "not base64 at character {offset}"),
            Self::Length => f.write_str("base64 text with an impossible length"),
            Self::TooLarge(count) => write!(f, "the data has {count} bytes, more than permitted"),
        }
    }
}

impl std::error::Error for Error {}

/// Encodes `bytes` as base64 with padding.
#[must_use]
pub fn encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3).saturating_mul(4));

    for group in bytes.chunks(3) {
        let (first, second, third) = match *group {
            [first, second, third] => (first, Some(second), Some(third)),
            [first, second] => (first, Some(second), None),
            [first] => (first, None, None),
            _ => continue,
        };
        let middle = second.unwrap_or(0);
        let last = third.unwrap_or(0);

        text.push(symbol(first >> 2));
        text.push(symbol(((first & 0x03) << 4) | (middle >> 4)));
        text.push(second.map_or('=', |_| symbol(((middle & 0x0f) << 2) | (last >> 6))));
        text.push(third.map_or('=', |_| symbol(last & 0x3f)));
    }

    text
}

/// Decodes the base64 text `text` into at most `max` bytes.
///
/// # Errors
///
/// An [`Error`] for a character outside the alphabet, an impossible length, or more
/// than `max` bytes. The check of the size comes before the allocation.
pub fn decode(text: &str, max: usize) -> Result<Vec<u8>, Error> {
    let symbols = text.trim_end_matches('=').as_bytes();
    let padding = text.len().saturating_sub(symbols.len());

    if padding > 2 || (padding > 0 && !text.len().is_multiple_of(4)) {
        return Err(Error::Character(symbols.len()));
    }

    let size = decoded_size(symbols.len())?;

    if size > max {
        return Err(Error::TooLarge(size));
    }

    let mut bytes = Vec::with_capacity(size);

    for (index, group) in symbols.chunks(4).enumerate() {
        let start = index.saturating_mul(4);
        let values = group_values(group, start)?;
        push_group(&mut bytes, values, group.len());
    }

    Ok(bytes)
}

/// Returns the number of bytes that `count` symbols without padding decode to.
///
/// # Errors
///
/// [`Error::Length`] when `count` leaves one symbol after the last group of four.
fn decoded_size(count: usize) -> Result<usize, Error> {
    let tail = match count % 4 {
        0 => 0,
        1 => return Err(Error::Length),
        rest => rest.saturating_sub(1),
    };

    Ok((count / 4).saturating_mul(3).saturating_add(tail))
}

/// Returns the values of the symbols of one group. Absent symbols are 0.
///
/// # Errors
///
/// [`Error::Character`] with the offset of the first symbol outside the alphabet.
/// `start` is the offset of the group in the text.
fn group_values(group: &[u8], start: usize) -> Result<[u8; 4], Error> {
    let mut values = [0_u8; 4];

    for ((offset, symbol), slot) in group.iter().enumerate().zip(values.iter_mut()) {
        *slot = value(*symbol).ok_or(Error::Character(start.saturating_add(offset)))?;
    }

    Ok(values)
}

/// Appends the bytes of one group of `count` symbols to `bytes`.
fn push_group(bytes: &mut Vec<u8>, values: [u8; 4], count: usize) {
    let [first, second, third, fourth] = values;

    bytes.push((first << 2) | (second >> 4));

    if count > 2 {
        bytes.push(((second & 0x0f) << 4) | (third >> 2));
    }

    if count > 3 {
        bytes.push(((third & 0x03) << 6) | fourth);
    }
}

/// Returns the character for the 6-bit value `value`. Only the low 6 bits count.
fn symbol(value: u8) -> char {
    ALPHABET
        .get(usize::from(value & 0x3f))
        .map_or('A', |&byte| char::from(byte))
}

/// Returns the 6-bit value of the symbol `byte`, or `None` outside the alphabet.
fn value(byte: u8) -> Option<u8> {
    let position = ALPHABET.iter().position(|&candidate| candidate == byte)?;

    u8::try_from(position).ok()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// The test vectors of RFC 4648, section 10: the prefixes of `foobar`.
    #[test]
    fn rfc_vectors() {
        let encodings = [
            "", "Zg==", "Zm8=", "Zm9v", "Zm9vYg==", "Zm9vYmE=", "Zm9vYmFy",
        ];

        for (length, encoded) in encodings.into_iter().enumerate() {
            let plain = &b"foobar"[..length];

            assert_eq!(encode(plain), encoded, "{length}");
            assert_eq!(decode(encoded, 6).unwrap(), plain, "{encoded}");
        }
    }

    /// Padding is optional, and all byte values pass.
    #[test]
    fn unpadded_text_and_all_bytes() {
        let bytes: Vec<u8> = (0..=255).collect();
        let text = encode(&bytes);

        assert_eq!(decode("Zm8", 2).unwrap(), &b"foobar"[..2]);
        assert_eq!(decode(&text, 256).unwrap(), bytes);
        assert!(text.contains('+') && text.contains('/'), "{text}");
    }

    /// Characters outside the alphabet, wrong padding and wrong lengths are refused.
    #[test]
    fn bad_text_is_refused() {
        assert_eq!(decode("Zm9v!A==", 8), Err(Error::Character(4)));
        assert_eq!(decode("Zm 9", 8), Err(Error::Character(2)));
        assert_eq!(decode("Zg===", 8), Err(Error::Character(2)));
        assert_eq!(decode("Zm=A", 8), Err(Error::Character(2)));
        assert_eq!(decode("Zg=", 8), Err(Error::Character(2)));
        assert_eq!(decode("Zm9vY", 8), Err(Error::Length));
    }

    /// The limit applies before the decode.
    #[test]
    fn the_limit_is_checked() {
        assert_eq!(decode("Zm9vYmFy", 5), Err(Error::TooLarge(6)));
        assert_eq!(decode("Zm9vYmFy", 6).unwrap(), b"foobar");
    }

    proptest! {
        /// The decode of an encode gives the bytes back.
        #[test]
        fn round_trip(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
            let text = encode(&bytes);

            prop_assert_eq!(text.len() % 4, 0);
            prop_assert_eq!(decode(&text, bytes.len()).unwrap(), bytes);
        }

        /// The decoder never panics.
        #[test]
        fn decode_never_panics(text in "[A-Za-z0-9+/=!]{0,40}") {
            drop(decode(&text, 64));
        }
    }
}
