//! Checks of the input before the parsers that do not bound their resources.
//!
//! [`check_depth`] is not an XML parser. It counts the nesting of tags, so that the
//! recursive parsers after it see only a bounded depth. Input that is not well-formed can
//! give a wrong count here, but `roxmltree` then rejects it.

use super::{Error, MAX_DIM};

/// Checks that the elements of `text` nest no deeper than `limit`.
///
/// The scan skips comments, CDATA sections, processing instructions and declarations
/// (`<!...>`). A `>` in a quoted attribute value does not end a tag.
///
/// # Errors
///
/// [`Error::TooDeep`] when an element is deeper than `limit`.
pub(super) fn check_depth(text: &str, limit: usize) -> Result<(), Error> {
    let mut rest = text;
    let mut depth = 0_usize;

    while let Some((_, markup)) = rest.split_once('<') {
        let Some((step, after)) = next_tag(markup) else {
            return Ok(());
        };

        match step {
            Step::Open => {
                depth = depth.saturating_add(1);
                if depth > limit {
                    return Err(Error::TooDeep { limit });
                }
            }
            Step::Close => depth = depth.saturating_sub(1),
            Step::Other => {}
        }

        rest = after;
    }

    Ok(())
}

/// The change of depth that one piece of markup gives.
enum Step {
    /// A start tag that is not self-closing.
    Open,

    /// An end tag.
    Close,

    /// A self-closing tag, a comment, a CDATA section, a processing instruction or a
    /// declaration.
    Other,
}

/// Reads the markup after a `<` and returns its step and the text after it.
///
/// Returns `None` if the markup does not end.
fn next_tag(markup: &str) -> Option<(Step, &str)> {
    if let Some(body) = markup.strip_prefix("!--") {
        return after(body, "-->").map(|rest| (Step::Other, rest));
    }

    if let Some(body) = markup.strip_prefix("![CDATA[") {
        return after(body, "]]>").map(|rest| (Step::Other, rest));
    }

    if let Some(body) = markup.strip_prefix('?') {
        return after(body, "?>").map(|rest| (Step::Other, rest));
    }

    if markup.starts_with('!') {
        return after(markup, ">").map(|rest| (Step::Other, rest));
    }

    if markup.starts_with('/') {
        return after(markup, ">").map(|rest| (Step::Close, rest));
    }

    start_tag(markup)
}

/// Returns the text after the first `end` in `text`.
fn after<'a>(text: &'a str, end: &str) -> Option<&'a str> {
    text.split_once(end).map(|(_, rest)| rest)
}

/// Reads a start tag up to its `>` outside quotes. A `/` before the `>` makes it
/// self-closing.
fn start_tag(markup: &str) -> Option<(Step, &str)> {
    let mut quote = None;
    let mut previous = ' ';

    for (index, character) in markup.char_indices() {
        match (quote, character) {
            (Some(open), _) if character == open => quote = None,
            (None, '"' | '\'') => quote = Some(character),
            (None, '>') => {
                let step = if previous == '/' {
                    Step::Other
                } else {
                    Step::Open
                };
                let rest = markup.get(index..)?.strip_prefix('>')?;

                return Some((step, rest));
            }
            _ => {}
        }

        previous = character;
    }

    None
}

/// Checks each `dim` and each numeric `dimIndex` range against [`MAX_DIM`].
///
/// `svd-parser` makes a list of all indexes of a `dimIndex` range such as `0-4000000000`.
/// This check runs before it.
///
/// # Errors
///
/// [`Error::DimTooLarge`] for a value above the limit, or a `dim` that is not a number.
pub(super) fn check_dims(document: &roxmltree::Document<'_>) -> Result<(), Error> {
    for node in document.descendants().filter(roxmltree::Node::is_element) {
        let text = node.text().unwrap_or_default().trim();
        let size = match node.tag_name().name() {
            "dim" => number(text),
            "dimIndex" => Some(range_size(text)),
            _ => continue,
        };

        if size.is_none_or(|size| size > u64::from(MAX_DIM)) {
            return Err(Error::DimTooLarge {
                text: text.to_owned(),
                limit: MAX_DIM,
            });
        }
    }

    Ok(())
}

/// Returns the number of indexes of a `dimIndex` text. A list or a letter range is
/// bounded by the text, thus it gives 0.
fn range_size(text: &str) -> u64 {
    let Some((start, end)) = text.split_once('-') else {
        return 0;
    };

    match (start.trim().parse::<u64>(), end.trim().parse::<u64>()) {
        (Ok(start), Ok(end)) => end.saturating_sub(start),
        _ => 0,
    }
}

/// Reads a number as SVD writes it: decimal, `0x` hexadecimal or `#` binary.
fn number(text: &str) -> Option<u64> {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).ok();
    }

    if let Some(binary) = text.strip_prefix('#') {
        return u64::from_str_radix(binary, 2).ok();
    }

    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the depth error for `text` with a limit of 2, or `Ok`.
    fn depth(text: &str) -> Result<(), Error> {
        check_depth(text, 2)
    }

    /// The scan counts nested elements and stops at the limit.
    #[test]
    fn counts_nesting() {
        assert!(depth("<a><b></b></a>").is_ok());
        assert!(matches!(
            depth("<a><b><c></c></b></a>"),
            Err(Error::TooDeep { limit: 2 })
        ));
        assert!(depth("<a><b/><b/><b x='>'/></a>").is_ok());
    }

    /// Comments, CDATA and processing instructions do not count.
    #[test]
    fn skips_other_markup() {
        assert!(depth("<?xml version='1.0'?><a><!-- <b><c><d> --><b></b></a>").is_ok());
        assert!(depth("<a><![CDATA[<b><c><d>]]></a>").is_ok());
        assert!(depth("<a><b x=\"<c>\"></b></a>").is_ok());
    }

    /// A large `dimIndex` range is refused before `svd-parser` lists it.
    #[test]
    fn ranges_and_numbers() {
        assert_eq!(range_size("0-4000000000"), 4_000_000_000);
        assert_eq!(range_size("A,B,C"), 0);
        assert_eq!(range_size("a-z"), 0);
        assert_eq!(number("0x10"), Some(16));
        assert_eq!(number("#101"), Some(5));
        assert_eq!(number("12"), Some(12));
        assert_eq!(number("x"), None);
    }
}
