//! The version text of an OpenOCD binary.

use std::fmt;

/// The product name with which each OpenOCD variant starts its version text.
const PRODUCT: &str = "Open On-Chip Debugger";

/// The numbers of an OpenOCD version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VersionNumber {
    /// The first number.
    pub major: u32,
    /// The second number.
    pub minor: u32,
    /// The third number. `None` when the text has only two numbers.
    pub patch: Option<u32>,
}

impl fmt::Display for VersionNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)?;

        match self.patch {
            Some(patch) => write!(f, ".{patch}"),
            None => Ok(()),
        }
    }
}

/// What an OpenOCD binary says about its version.
///
/// The value holds only what the text shows. It does not name the variant: a vendor fork
/// can print the same text as an upstream release. Ask the OpenOCD instance for its
/// capabilities when the difference is important.
///
/// These are examples of the first line that `openocd --version` writes:
///
/// | Line | Number | Prefix | Suffix | Build text |
/// |---|---|---|---|---|
/// | `Open On-Chip Debugger 0.12.0` | 0.12.0 | | | |
/// | `Open On-Chip Debugger 0.12.0+dev-01557-gdd1758272 (2024-04-02-07:27)` | 0.12.0 | | `+dev-01557-gdd1758272` | `2024-04-02-07:27` |
/// | `xPack Open On-Chip Debugger 0.12.0+dev-01557-gdd1758272 (2024-04-02-07:27)` | 0.12.0 | `xPack` | `+dev-01557-gdd1758272` | `2024-04-02-07:27` |
/// | `Open On-Chip Debugger v0.12.0-esp32-20240318 (2024-03-18-18:25)` | 0.12.0 | | `-esp32-20240318` | `2024-03-18-18:25` |
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// The complete line without changes, except that the space at both ends is removed.
    raw: String,
    /// The version numbers. `None` when no number follows the product name.
    number: Option<VersionNumber>,
    /// The text in front of the product name. `None` when there is none.
    prefix: Option<String>,
    /// The text that follows the numbers without a space. `None` when there is none.
    suffix: Option<String>,
    /// The text after the version word, without one pair of parentheses around it.
    build: Option<String>,
}

impl Version {
    /// Reads the version from one line of text.
    ///
    /// Returns `None` when the line does not contain the product name
    /// `Open On-Chip Debugger`.
    #[must_use]
    pub fn parse(line: &str) -> Option<Self> {
        let raw = line.trim();
        let (prefix, rest) = raw.split_once(PRODUCT)?;
        let rest = rest.trim_start();

        let (word, build) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let digits = word.strip_prefix('v').unwrap_or(word);
        let (number, suffix) = match parse_number(digits) {
            Some((number, suffix)) => (Some(number), suffix),
            None => (None, word),
        };

        Some(Self {
            raw: raw.to_owned(),
            number,
            prefix: non_empty(prefix),
            suffix: non_empty(suffix),
            build: non_empty(strip_parentheses(build.trim())),
        })
    }

    /// Finds the version in the output of `openocd --version`.
    ///
    /// The result comes from the first line that contains the product name.
    pub(super) fn find(output: &str) -> Option<Self> {
        output.lines().find_map(Self::parse)
    }

    /// Returns the line that the binary wrote.
    #[must_use]
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// Returns the version numbers, when the text has them.
    #[must_use]
    pub fn number(&self) -> Option<VersionNumber> {
        self.number
    }

    /// Returns the text in front of the product name, for example a vendor name.
    #[must_use]
    pub fn prefix(&self) -> Option<&str> {
        self.prefix.as_deref()
    }

    /// Returns the text that follows the numbers without a space, for example
    /// `+dev-01557-gdd1758272` or `-esp32-20240318`.
    #[must_use]
    pub fn suffix(&self) -> Option<&str> {
        self.suffix.as_deref()
    }

    /// Returns the text after the version word. This is usually the build date.
    #[must_use]
    pub fn build(&self) -> Option<&str> {
        self.build.as_deref()
    }

    /// Reports if the text has the form of an upstream release.
    ///
    /// This is the case when the text has version numbers, no prefix and no suffix. The
    /// result `false` shows a development build or a vendor fork. The result `true` is
    /// not a proof of an upstream build, because a variant can print the same text.
    #[must_use]
    pub fn is_plain_release(&self) -> bool {
        self.number.is_some() && self.prefix.is_none() && self.suffix.is_none()
    }
}

impl fmt::Display for Version {
    /// Writes the line that the binary wrote.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

/// Reads `major.minor` or `major.minor.patch` from the start of `text`.
///
/// Returns the numbers and the text that follows them.
fn parse_number(text: &str) -> Option<(VersionNumber, &str)> {
    let (major, rest) = leading_number(text)?;
    let (minor, rest) = leading_number(rest.strip_prefix('.')?)?;

    let patch = rest.strip_prefix('.').and_then(leading_number);
    let (patch, rest) = match patch {
        Some((patch, rest)) => (Some(patch), rest),
        None => (None, rest),
    };

    Some((
        VersionNumber {
            major,
            minor,
            patch,
        },
        rest,
    ))
}

/// Reads the decimal number at the start of `text` and returns it with the remaining text.
///
/// Returns `None` when `text` does not start with a digit or the number does not fit.
fn leading_number(text: &str) -> Option<(u32, &str)> {
    let end = text
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(text.len());
    let (digits, rest) = text.split_at_checked(end)?;

    Some((digits.parse().ok()?, rest))
}

/// Removes one pair of parentheses around `text`, when there is one.
fn strip_parentheses(text: &str) -> &str {
    text.strip_prefix('(')
        .and_then(|inner| inner.strip_suffix(')'))
        .unwrap_or(text)
}

/// Returns the text without the space at both ends, or `None` when nothing remains.
fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();

    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds the number of a version with three parts.
    fn number(major: u32, minor: u32, patch: u32) -> VersionNumber {
        VersionNumber {
            major,
            minor,
            patch: Some(patch),
        }
    }

    /// The text of an upstream release has numbers and nothing more.
    #[test]
    fn plain_release() {
        let version = Version::parse("Open On-Chip Debugger 0.12.0\n").unwrap();

        assert_eq!(version.raw(), "Open On-Chip Debugger 0.12.0");
        assert_eq!(version.number(), Some(number(0, 12, 0)));
        assert_eq!(version.prefix(), None);
        assert_eq!(version.suffix(), None);
        assert_eq!(version.build(), None);
        assert!(version.is_plain_release());
        assert_eq!(version.to_string(), "Open On-Chip Debugger 0.12.0");
    }

    /// A build date after the numbers does not make a release a fork.
    #[test]
    fn release_with_build_date() {
        let version = Version::parse("Open On-Chip Debugger 0.11.0 (2021-03-07-12:52)").unwrap();

        assert_eq!(version.number(), Some(number(0, 11, 0)));
        assert_eq!(version.build(), Some("2021-03-07-12:52"));
        assert!(version.is_plain_release());
    }

    /// A development build keeps its suffix.
    #[test]
    fn development_build() {
        let line = "Open On-Chip Debugger 0.12.0+dev-01557-gdd1758272-dirty (2024-04-02-07:27)";
        let version = Version::parse(line).unwrap();

        assert_eq!(version.number(), Some(number(0, 12, 0)));
        assert_eq!(version.suffix(), Some("+dev-01557-gdd1758272-dirty"));
        assert!(!version.is_plain_release());
    }

    /// Vendor text in front of the product name and a `v` in front of the numbers are kept
    /// apart from the numbers.
    #[test]
    fn vendor_forks() {
        let xpack = Version::parse("xPack Open On-Chip Debugger 0.12.0+dev-01557 (date)").unwrap();
        assert_eq!(xpack.prefix(), Some("xPack"));
        assert_eq!(xpack.number(), Some(number(0, 12, 0)));
        assert!(!xpack.is_plain_release());

        let esp = "Open On-Chip Debugger v0.12.0-esp32-20240318 (2024-03-18-18:25)";
        let esp = Version::parse(esp).unwrap();
        assert_eq!(esp.number(), Some(number(0, 12, 0)));
        assert_eq!(esp.suffix(), Some("-esp32-20240318"));
        assert_eq!(esp.build(), Some("2024-03-18-18:25"));
    }

    /// The `version` replies of upstream master and of the Espressif fork, as observed.
    /// `openocd --version` writes the same line.
    #[test]
    fn observed_variants() {
        let master = include_str!("../client/fixtures/master/version.txt");
        let master = Version::parse(master).unwrap();
        assert_eq!(master.number(), Some(number(0, 12, 0)));
        assert_eq!(master.suffix(), Some("+dev-02836-gdc0165277"));
        assert!(!master.is_plain_release());

        let esp = Version::parse(include_str!("../client/fixtures/esp32/version.txt")).unwrap();
        assert_eq!(esp.number(), Some(number(0, 12, 0)));
        assert_eq!(esp.suffix(), Some("-esp32-20260831"));
        assert_eq!(esp.build(), Some("2026-08-31-22:04"));
    }

    /// Two numbers are sufficient. Text without numbers stays in the suffix.
    #[test]
    fn unusual_numbers() {
        let short = Version::parse("Open On-Chip Debugger 1.0").unwrap();
        assert_eq!(
            short.number(),
            Some(VersionNumber {
                major: 1,
                minor: 0,
                patch: None
            })
        );
        assert_eq!(short.number().unwrap().to_string(), "1.0");
        assert_eq!(number(0, 12, 0).to_string(), "0.12.0");

        let odd = Version::parse("Open On-Chip Debugger custom-build").unwrap();
        assert_eq!(odd.number(), None);
        assert_eq!(odd.suffix(), Some("custom-build"));
        assert!(!odd.is_plain_release());

        let bare = Version::parse("Open On-Chip Debugger").unwrap();
        assert_eq!(bare.number(), None);
        assert_eq!(bare.suffix(), None);
    }

    /// A line without the product name is not a version. The search skips such lines.
    #[test]
    fn other_text() {
        assert_eq!(Version::parse("Licensed under GNU GPL v2"), None);

        let output = "warning: something\nOpen On-Chip Debugger 0.12.0\nLicensed under GNU GPL v2";
        assert_eq!(
            Version::find(output).unwrap().number(),
            Some(number(0, 12, 0))
        );
        assert_eq!(Version::find("no version here"), None);
    }
}
