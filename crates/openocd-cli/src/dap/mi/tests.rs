//! Unit tests of the GDB/MI parser with lines that GDB 17.1 wrote.
//!
//! The lines are from `gdb -i=mi3 -q -nx` on Ubuntu, connected with
//! `-target-select extended-remote` to `gdbserver` (observed on 2026-11-30).

use super::*;

/// The stop after the connection. It has no `reason`.
const CONNECT_STOP: &str = r#"*stopped,frame={addr="0x00007ffff7fe32c0",func="_start",args=[],from="target:/lib64/ld-linux-x86-64.so.2",arch="i386:x86-64"},thread-id="1",stopped-threads="all",core="17""#;

/// The stop after `-exec-interrupt`, shortened to two arguments.
const INTERRUPT_STOP: &str = r#"*stopped,reason="signal-received",signal-name="SIGINT",signal-meaning="Interrupt",frame={addr="0x00007ffff7aa02ee",func="__internal_syscall_cancel",args=[{name="a1",value="0"},{name="a1@entry",value="0"}],file="./nptl/cancellation.c",fullname="./nptl/./nptl/cancellation.c",line="44",arch="i386:x86-64"},thread-id="1",stopped-threads="all",core="17""#;

/// The answer to `-thread-info`, shortened.
const THREAD_INFO: &str = r#"3^done,threads=[{id="1",target-id="Thread 2456000.2456000",name="sleep",frame={level="0",addr="0x00007ffff7fe32c0",func="_start",args=[],from="target:/lib64/ld-linux-x86-64.so.2",arch="i386:x86-64"},state="stopped",core="17"}],current-thread-id="1""#;

/// The answer to `-stack-list-frames`, shortened to two frames.
const STACK: &str = r#"4^done,stack=[frame={level="0",addr="0x00007ffff7fe32c0",func="_start",from="target:/lib64/ld-linux-x86-64.so.2",arch="i386:x86-64"},frame={level="1",addr="0x0000000000000002",func="??",arch="i386:x86-64"}]"#;

/// Returns the results of a record that must be an async or a result record.
fn results(record: &Record) -> &Tuple {
    match record {
        Record::Result { results, .. } | Record::Async { results, .. } => results,
        other => panic!("no results in {other:?}"),
    }
}

/// The short records of the start and of each command.
#[test]
fn short_records() {
    assert_eq!(parse("(gdb)"), Ok(Record::Prompt));
    assert_eq!(parse("(gdb) \r\n"), Ok(Record::Prompt));
    assert_eq!(
        parse("2^connected"),
        Ok(Record::Result {
            token: Some(2),
            class: ResultClass::Connected,
            results: Tuple::default(),
        })
    );
    assert_eq!(
        parse(r#"*running,thread-id="all""#),
        Ok(Record::Async {
            token: None,
            kind: AsyncKind::Exec,
            class: "running".to_owned(),
            results: Tuple(vec![(
                "thread-id".to_owned(),
                Value::Const("all".to_owned())
            )]),
        })
    );
    assert_eq!(
        parse(r#"=thread-group-added,id="i1""#).map(|record| results(&record).clone()),
        Ok(Tuple(vec![(
            "id".to_owned(),
            Value::Const("i1".to_owned())
        )]))
    );
}

/// Stream records decode the escapes, octal escapes included.
#[test]
fn stream_records() {
    assert_eq!(
        parse(r#"~"GNU gdb (Ubuntu 17.1-2ubuntu1) 17.1\n""#),
        Ok(Record::Stream {
            kind: StreamKind::Console,
            text: "GNU gdb (Ubuntu 17.1-2ubuntu1) 17.1\n".to_owned(),
        })
    );
    assert_eq!(
        parse(r#"&"\342\232\240\357\270\217 warning: Missing\n""#),
        Ok(Record::Stream {
            kind: StreamKind::Log,
            text: "\u{26a0}\u{fe0f} warning: Missing\n".to_owned(),
        })
    );
    assert_eq!(
        parse(r#"@"say \"hi\"\t\\""#),
        Ok(Record::Stream {
            kind: StreamKind::Target,
            text: "say \"hi\"\t\\".to_owned(),
        })
    );
}

/// The stops have their reason, their thread and the frame as a tuple.
#[test]
fn stop_records() {
    let connect = parse(CONNECT_STOP).unwrap();
    let interrupt = parse(INTERRUPT_STOP).unwrap();
    let frame = results(&interrupt)
        .get("frame")
        .unwrap()
        .as_tuple()
        .unwrap();

    assert_eq!(results(&connect).text("reason"), None);
    assert_eq!(results(&connect).text("thread-id"), Some("1"));
    assert_eq!(results(&interrupt).text("signal-name"), Some("SIGINT"));
    assert_eq!(frame.text("line"), Some("44"));
    assert_eq!(frame.get("args").unwrap().as_list().unwrap().len(), 2);
}

/// A list of named values keeps the values in sequence.
#[test]
fn lists_of_results() {
    let threads = parse(THREAD_INFO).unwrap();
    let stack = parse(STACK).unwrap();
    let thread = results(&threads).get("threads").unwrap().as_list().unwrap();
    let frames = results(&stack).get("stack").unwrap().as_list().unwrap();

    assert_eq!(thread[0].as_tuple().unwrap().text("id"), Some("1"));
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[1].as_tuple().unwrap().text("func"), Some("??"));
}

/// An error record has the message.
#[test]
fn error_record() {
    let record = parse(r#"3^error,msg="could not connect: Connection timed out.""#).unwrap();

    assert_eq!(
        results(&record).text("msg"),
        Some("could not connect: Connection timed out.")
    );
}

/// Malformed lines give an error with an offset in the line.
#[test]
fn malformed_lines() {
    for line in [
        "",
        "text that GDB did not write",
        "1^unknown",
        "^done,",
        "^done,x",
        "^done,x=",
        "^done,x=\"open",
        "^done,x={a=\"1\"",
        "^done,x=[\"1\"",
        "~\"bad \\q escape\"",
        "~\"\\400\"",
        "1~\"a token on a stream\"",
        "*",
        "^done trailing",
        "99999999999999999999^done",
    ] {
        let error = parse(line).unwrap_err();

        assert!(error.offset <= line.len(), "{line:?}: {error}");
    }
}

/// Nesting up to the limit is accepted, and one level more is refused.
#[test]
fn nesting_limit() {
    let nested = |depth: usize| format!("^done,x={}{}", "[".repeat(depth), "]".repeat(depth));

    assert!(parse(&nested(MAX_DEPTH)).is_ok(), "the limit is refused");
    assert!(
        parse(&nested(MAX_DEPTH + 1)).is_err(),
        "the limit is ignored"
    );
    assert!(parse(&nested(100_000)).is_err(), "deep nesting is accepted");
}

/// `quote` gives a C string that the parser decodes to the same text.
#[test]
fn quote_round_trip() {
    let text = "a \"path\" with \\ and\nnewline\u{1}";

    assert_eq!(quote("plain"), "\"plain\"");
    assert_eq!(
        parse(&format!("~{}", quote(text))),
        Ok(Record::Stream {
            kind: StreamKind::Console,
            text: text.to_owned(),
        })
    );
}

/// Each recorded line gives the same record after a round trip through the text.
#[test]
fn recorded_lines_round_trip() {
    for line in [CONNECT_STOP, INTERRUPT_STOP, THREAD_INFO, STACK] {
        let record = parse(line).unwrap();

        assert_eq!(parse(&record.to_string()), Ok(record), "{line}");
    }
}
