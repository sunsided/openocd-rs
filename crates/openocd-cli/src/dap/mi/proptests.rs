//! Property tests for the GDB/MI parser.

use proptest::collection::vec;
use proptest::prelude::*;

use super::*;

/// Makes a name that the grammar permits for a variable or a class.
fn name() -> impl Strategy<Value = String> {
    "[a-z][a-z0-9_-]{0,10}"
}

/// Makes a value with at most four levels of nesting.
fn value() -> impl Strategy<Value = Value> {
    let leaf = any::<String>().prop_map(Value::Const);

    leaf.prop_recursive(4, 32, 4, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..4).prop_map(Value::List),
            vec((name(), inner), 0..4).prop_map(|results| Value::Tuple(Tuple(results))),
        ]
    })
}

/// Makes the results of a record.
fn results() -> impl Strategy<Value = Tuple> {
    vec((name(), value()), 0..4).prop_map(Tuple)
}

/// Makes a record of each type.
fn record() -> impl Strategy<Value = Record> {
    let class = prop_oneof![
        Just(ResultClass::Done),
        Just(ResultClass::Running),
        Just(ResultClass::Connected),
        Just(ResultClass::Error),
        Just(ResultClass::Exit),
    ];
    let async_kind = prop_oneof![
        Just(AsyncKind::Exec),
        Just(AsyncKind::Status),
        Just(AsyncKind::Notify),
    ];
    let stream_kind = prop_oneof![
        Just(StreamKind::Console),
        Just(StreamKind::Target),
        Just(StreamKind::Log),
    ];

    prop_oneof![
        (any::<Option<u64>>(), class, results()).prop_map(|(token, class, results)| {
            Record::Result {
                token,
                class,
                results,
            }
        }),
        (any::<Option<u64>>(), async_kind, name(), results()).prop_map(
            |(token, kind, class, results)| Record::Async {
                token,
                kind,
                class,
                results,
            }
        ),
        (stream_kind, any::<String>()).prop_map(|(kind, text)| Record::Stream { kind, text }),
        Just(Record::Prompt),
    ]
}

proptest! {
    /// Each record gives its own text, and the parser reads the text back to the record.
    #[test]
    fn display_then_parse_is_identity(record in record()) {
        let text = record.to_string();

        prop_assert_eq!(parse(&text), Ok(record), "{}", text);
    }

    /// Each text gives a record or an error with an offset in the text. Nothing panics.
    #[test]
    fn parse_accepts_each_text(text in any::<String>()) {
        if let Err(error) = parse(&text) {
            prop_assert!(error.offset <= text.len(), "{} for {:?}", error, text);
        }
    }

    /// Text in the alphabet of the grammar gives the same result as above, and a record
    /// survives a round trip.
    #[test]
    fn parse_of_grammar_text_round_trips(text in r#"[0-9]{0,3}[\^*+=~@&][a-z=,{}\[\]"\\]{0,40}"#) {
        if let Ok(record) = parse(&text) {
            prop_assert_eq!(parse(&record.to_string()), Ok(record));
        }
    }
}
