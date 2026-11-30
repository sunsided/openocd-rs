//! Small parsers that more than one command group uses.

/// Reads an unsigned number in the forms that OpenOCD writes.
///
/// The forms are decimal (`4096`), hexadecimal with the prefix `0x` (`0x1000`) and
/// negative decimal (`-1`). OpenOCD writes a number above `i64::MAX` as a negative
/// number when it uses a signed Jim Tcl integer, thus a negative number gives its
/// 64-bit two's complement. Space around the number is ignored.
///
/// Returns `None` for all other text.
pub(crate) fn number(text: &str) -> Option<u64> {
    let text = text.trim();

    if let Some(digits) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return hex(digits);
    }

    if text.starts_with('-') {
        let signed = text.parse::<i64>().ok()?;

        return Some(u64::from_ne_bytes(signed.to_ne_bytes()));
    }

    if text.starts_with('+') {
        return None;
    }

    text.parse().ok()
}

/// Reads hexadecimal digits without a prefix and without a sign.
///
/// Returns `None` for an empty text, for other characters and for more than 64 bits.
pub(crate) fn hex(digits: &str) -> Option<u64> {
    if !is_hex(digits) {
        return None;
    }

    u64::from_str_radix(digits, 16).ok()
}

/// Reports if `text` is one or more hexadecimal digits.
pub(crate) fn is_hex(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Returns the value of the last pair with the key `key`.
///
/// Tcl uses the last value when a key occurs more than one time.
pub(crate) fn field<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .rev()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decimal, hexadecimal and negative numbers are read.
    #[test]
    fn number_forms() {
        assert_eq!(number("0"), Some(0));
        assert_eq!(number(" 4096\n"), Some(4096));
        assert_eq!(number("0x1000"), Some(0x1000));
        assert_eq!(number("0XfF"), Some(255));
        assert_eq!(number("18446744073709551615"), Some(u64::MAX));
        assert_eq!(number("-1"), Some(u64::MAX));
        assert_eq!(number("-9223372036854775808"), Some(1 << 63));
    }

    /// Text that is not a number gives `None`.
    #[test]
    fn number_refuses_other_text() {
        for text in [
            "",
            "0x",
            "0x-1",
            "0x+1",
            "+1",
            "1 2",
            "abc",
            "0x10000000000000000",
            "18446744073709551616",
            "-9223372036854775809",
        ] {
            assert_eq!(number(text), None, "{text:?}");
        }
    }

    /// Hexadecimal digits without a prefix are read, a sign is refused.
    #[test]
    fn hex_forms() {
        assert_eq!(hex("deadBEEF"), Some(0xdead_beef));
        assert_eq!(hex("+1"), None);
        assert_eq!(hex(""), None);
        assert!(is_hex("0123456789abcdefABCDEF"));
        assert!(!is_hex("0x1"));
    }

    /// The last pair with the key gives the value.
    #[test]
    fn field_uses_last_pair() {
        let pairs = [
            ("a".to_owned(), "1".to_owned()),
            ("b".to_owned(), "2".to_owned()),
            ("a".to_owned(), "3".to_owned()),
        ];

        assert_eq!(field(&pairs, "a"), Some("3"));
        assert_eq!(field(&pairs, "b"), Some("2"));
        assert_eq!(field(&pairs, "c"), None);
    }
}
