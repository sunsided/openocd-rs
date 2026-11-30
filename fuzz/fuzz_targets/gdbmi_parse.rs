//! Fuzz target for the GDB/MI parser of `ocdctl dap`.
//!
//! Input: one line of GDB/MI output. Input that is not UTF-8 is skipped, because the
//! parser takes a `&str`.
//!
//! `openocd-cli` is a binary crate without a library target. The parser is one file that
//! uses only `std`, and this target includes that file with `#[path]`. The parser thus
//! gets no public API. The target checks these properties:
//!
//! - the offset of an error is in the line;
//! - a record gives a text that the parser reads back to the same record;
//! - the accessors and `quote` agree with the parsed data.

#![no_main]

#[path = "../../crates/openocd-cli/src/dap/mi.rs"]
mod mi;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(line) = std::str::from_utf8(data) {
        check(line);
    }
});

/// Parses `line` and checks the properties of the result.
fn check(line: &str) {
    match mi::parse(line) {
        Ok(record) => {
            let text = record.to_string();

            assert_eq!(mi::parse(&text).as_ref(), Ok(&record), "{text:?}");
            visit_record(&record);
        }
        Err(error) => {
            assert!(error.offset <= line.len(), "{error} for {line:?}");
        }
    }
}

/// Checks the accessors on each value of `record`.
fn visit_record(record: &mi::Record) {
    match record {
        mi::Record::Result { class, results, .. } => {
            assert!(!class.word().is_empty(), "a result class has no word");
            visit_tuple(results, 0);
        }
        mi::Record::Async { kind, results, .. } => {
            assert!(kind.marker() != ' ', "an async kind has no marker");
            visit_tuple(results, 0);
        }
        mi::Record::Stream { kind, text } => {
            let quoted = format!("{}{}", kind.marker(), mi::quote(text));

            assert_eq!(mi::parse(&quoted).as_ref(), Ok(record), "{quoted:?}");
        }
        mi::Record::Prompt => {}
    }
}

/// Checks that each name of `tuple` finds a value, down to [`mi::MAX_DEPTH`] levels.
fn visit_tuple(tuple: &mi::Tuple, depth: usize) {
    for (name, value) in &tuple.0 {
        let text = tuple.get(name).and_then(mi::Value::as_str);

        assert_eq!(
            tuple.text(name),
            text,
            "`text` and `get` disagree for {name}"
        );
        visit_value(value, depth);
    }
}

/// Checks the accessors of `value` and of its elements.
fn visit_value(value: &mi::Value, depth: usize) {
    assert!(
        depth < mi::MAX_DEPTH,
        "the nesting is deeper than the limit"
    );

    let next = depth.saturating_add(1);

    if let Some(tuple) = value.as_tuple() {
        visit_tuple(tuple, next);
    }

    for element in value.as_list().unwrap_or_default() {
        visit_value(element, next);
    }
}
