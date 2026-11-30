//! Fuzz target for the dict parser.
//!
//! Input: the text of a dict. Input that is not UTF-8 is skipped, because the parser takes
//! a `&str`. The target compares the dict with the list of the same text.

#![no_main]

use libfuzzer_sys::fuzz_target;
use openocd::tcl::{ListError, parse_dict, parse_list};

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        check(text);
    }
});

/// Parses `text` as a dict and as a list and makes sure that the two results agree.
///
/// The pairs are the elements of the list, two at a time. A list with an odd number of
/// elements is a dict with a key that has no value. Each other error is the same.
fn check(text: &str) {
    match (parse_list(text), parse_dict(text)) {
        (Ok(elements), Ok(pairs)) => {
            let flat: Vec<String> = pairs
                .into_iter()
                .flat_map(|(key, value)| [key, value])
                .collect();

            assert_eq!(flat, elements, "the pairs are the elements of {text:?}");
        }
        (Ok(elements), Err(ListError::MissingValue { offset })) => {
            assert!(elements.len() % 2 == 1, "a value is missing in {text:?}");
            assert!(offset < text.len(), "the offset is in {text:?}");
        }
        (list, dict) => {
            assert_eq!(list.err(), dict.err(), "the errors are equal for {text:?}");
        }
    }
}
