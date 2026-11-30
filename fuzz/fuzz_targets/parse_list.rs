//! Fuzz target for the list parser.
//!
//! Input: the text of a list. Input that is not UTF-8 is skipped, because the parser takes
//! a `&str`. The target also parses each element again, as a caller does for a nested list.

#![no_main]

use libfuzzer_sys::fuzz_target;
use openocd::tcl::parse_list;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        for element in check(text) {
            check(&element);
        }
    }
});

/// Parses `text` and makes sure that the result is in the documented bounds.
///
/// The elements are together not longer than the text. The offset of an error is in the
/// text. Returns the elements, or no elements after an error.
fn check(text: &str) -> Vec<String> {
    match parse_list(text) {
        Ok(elements) => {
            let total = elements
                .iter()
                .fold(0_usize, |sum, element| sum.saturating_add(element.len()));

            assert!(total <= text.len(), "the elements are longer than {text:?}");

            elements
        }
        Err(error) => {
            assert!(error.offset() < text.len(), "{error} for {text:?}");

            Vec::new()
        }
    }
}
