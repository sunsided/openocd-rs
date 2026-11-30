//! Property tests for the list parser.

use proptest::collection::vec;
use proptest::prelude::*;

use super::*;

/// Returns `true` when the braces of `element` are balanced and close in order.
fn has_balanced_braces(element: &str) -> bool {
    let mut depth: usize = 0;

    for character in element.chars() {
        match character {
            '{' => depth = depth.saturating_add(1),
            '}' if depth == 0 => return false,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }

    depth == 0
}

/// Returns the text that stands for `character` in a bare element.
///
/// Each separator, backslash, quote and brace gets a backslash. A control character with a
/// letter escape uses the letter, because a backslash before a line feed gives a space.
fn backslash_quote(character: char) -> String {
    match character {
        '\n' => "\\n".to_owned(),
        '\t' => "\\t".to_owned(),
        '\r' => "\\r".to_owned(),
        '\u{b}' => "\\v".to_owned(),
        '\u{c}' => "\\f".to_owned(),
        ' ' | '\\' | '"' | '{' | '}' => format!("\\{character}"),
        other => other.to_string(),
    }
}

/// Returns list text that stands for `element`.
///
/// Braces are possible only for an element without a backslash and with balanced braces.
/// The function uses them when `braces` is `true`. The empty element always has braces.
fn quote(element: &str, braces: bool) -> String {
    let can_brace = !element.contains('\\') && has_balanced_braces(element);

    if element.is_empty() || (braces && can_brace) {
        format!("{{{element}}}")
    } else {
        element.chars().map(backslash_quote).collect()
    }
}

/// Makes text with many characters that have a function in the list syntax.
fn syntax_soup() -> impl Strategy<Value = String> {
    r#"[{}\\" \n\t\r\x0b\x0c$\[\];aux0-9é]{0,24}"#
}

/// Makes list elements. A part of them has many characters with a function in a list.
fn element() -> impl Strategy<Value = String> {
    prop_oneof![any::<String>(), syntax_soup()]
}

/// Makes a list and one of its string forms: the elements and the text.
///
/// Whitespace of each type separates the elements. The text can start with whitespace.
fn list() -> impl Strategy<Value = (Vec<String>, String)> {
    let item = (element(), any::<bool>(), r"[ \t\n\r\x0b\x0c]{1,3}");

    (vec(item, 0..8), r"[ \t\n\r\x0b\x0c]{0,2}").prop_map(|(items, lead)| {
        let mut text = lead;
        let mut elements = Vec::new();

        for (element, braces, separator) in items {
            text.push_str(&quote(&element, braces));
            text.push_str(&separator);
            elements.push(element);
        }

        (elements, text)
    })
}

/// Makes text for the parser: each text, text with much syntax, and valid lists.
fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        syntax_soup(),
        list().prop_map(|(_, text)| text),
    ]
}

proptest! {
    /// The parser returns for each text. The elements are not longer than the text.
    #[test]
    fn parse_list_accepts_each_text(text in text()) {
        match parse_list(&text) {
            Ok(elements) => {
                let total: usize = elements.iter().map(String::len).sum();

                prop_assert!(total <= text.len());
            }
            Err(error) => prop_assert!(error.offset() < text.len(), "{error}"),
        }
    }

    /// A list that a correct writer makes gives its elements again.
    #[test]
    fn written_list_round_trips((elements, text) in list()) {
        prop_assert_eq!(parse_list(&text), Ok(elements));
    }

    /// A dict is the pairs of the list. An odd number of elements has a key without a value.
    #[test]
    fn parse_dict_agrees_with_parse_list(text in text()) {
        match (parse_list(&text), parse_dict(&text)) {
            (Ok(elements), Ok(pairs)) => {
                let flat: Vec<String> = pairs
                    .into_iter()
                    .flat_map(|(key, value)| [key, value])
                    .collect();

                prop_assert_eq!(flat, elements);
            }
            (Ok(elements), Err(ListError::MissingValue { offset })) => {
                prop_assert!(elements.len() % 2 == 1);
                prop_assert!(offset < text.len());
            }
            (list, dict) => prop_assert_eq!(list.err(), dict.err()),
        }
    }
}
