//! The parameters of the tools: their JSON schema and the checks of the arguments.
//!
//! One [`Param`] gives both the schema in `tools/list` and the check in `tools/call`, so
//! that the two cannot disagree. The server checks each argument itself: a client does
//! not have to obey the schema.
//!
//! # Numbers
//!
//! An address or a value of 64 bits is a JSON integer, or text with the prefix `0x` and 1
//! to 16 hexadecimal digits. The text form exists because JSON parsers of some clients
//! keep only 53 bits of an integer, and because a person reads addresses in hexadecimal.

use openocd::client::Width;
use serde_json::{Map, Value, json};

use crate::failure::{Failure, Kind};

/// The largest number of characters of one name in a [`Shape::Names`] list.
pub const MAX_NAME_CHARS: usize = 128;

/// The form of the value of a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A number of 64 bits: a JSON integer, or text with `0x` and 1 to 16 hexadecimal
    /// digits.
    Number,

    /// A JSON integer from `min` to `max`, both included.
    Integer {
        /// The smallest permitted value.
        min: u64,
        /// The largest permitted value.
        max: u64,
    },

    /// The width of a memory element in bits: 8, 16, 32 or 64.
    Width,

    /// Text of 1 to `max` characters.
    Text {
        /// The largest number of characters.
        max: usize,
    },

    /// `true` or `false`.
    Flag,

    /// One of these words.
    Choice(&'static [&'static str]),

    /// A list of 1 to `max` numbers, each in the form of [`Shape::Number`].
    Numbers {
        /// The largest number of elements.
        max: usize,
    },

    /// A list of 1 to `max` texts, each of 1 to [`MAX_NAME_CHARS`] characters.
    Names {
        /// The largest number of elements.
        max: usize,
    },
}

/// One parameter of a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Param {
    /// The key in the `arguments` object.
    pub name: &'static str,

    /// The form of the value.
    pub shape: Shape,

    /// `true` when the call must have the argument.
    pub required: bool,

    /// The text for the language model. It gives the default of an optional parameter.
    pub description: &'static str,
}

/// Returns the input schema of a tool with the parameters `params`.
///
/// The schema is an object that permits no other keys.
#[must_use]
pub fn input_schema(params: &[Param]) -> Value {
    let properties: Map<String, Value> = params
        .iter()
        .map(|param| (param.name.to_owned(), property(param)))
        .collect();
    let required: Vec<&str> = params
        .iter()
        .filter(|param| param.required)
        .map(|param| param.name)
        .collect();

    let mut schema = Map::new();
    schema.insert("type".to_owned(), json!("object"));
    schema.insert("properties".to_owned(), Value::Object(properties));
    schema.insert("additionalProperties".to_owned(), json!(false));

    if !required.is_empty() {
        schema.insert("required".to_owned(), json!(required));
    }

    Value::Object(schema)
}

/// Returns the schema of one parameter, with its description.
fn property(param: &Param) -> Value {
    let mut schema = shape_schema(param.shape);

    if let Some(object) = schema.as_object_mut() {
        object.insert("description".to_owned(), json!(param.description));
    }

    schema
}

/// Returns the schema of a value of the form `shape`.
fn shape_schema(shape: Shape) -> Value {
    match shape {
        Shape::Number => number_schema(),
        Shape::Integer { min, max } => {
            json!({ "type": "integer", "minimum": min, "maximum": max })
        }
        Shape::Width => json!({ "type": "integer", "enum": [8, 16, 32, 64] }),
        Shape::Text { max } => json!({ "type": "string", "minLength": 1, "maxLength": max }),
        Shape::Flag => json!({ "type": "boolean" }),
        Shape::Choice(words) => json!({ "type": "string", "enum": words }),
        Shape::Numbers { max } => json!({
            "type": "array",
            "minItems": 1,
            "maxItems": max,
            "items": number_schema(),
        }),
        Shape::Names { max } => json!({
            "type": "array",
            "minItems": 1,
            "maxItems": max,
            "items": { "type": "string", "minLength": 1, "maxLength": MAX_NAME_CHARS },
        }),
    }
}

/// Returns the schema of a number of 64 bits: an integer or hexadecimal text.
fn number_schema() -> Value {
    json!({
        "oneOf": [
            { "type": "integer", "minimum": 0, "maximum": u64::MAX },
            { "type": "string", "pattern": "^0[xX][0-9a-fA-F]{1,16}$" },
        ]
    })
}

/// The arguments of one call, checked against the parameters of the tool.
#[derive(Debug, Clone, Copy)]
pub struct Arguments<'a> {
    /// The `arguments` object of the call. Each key is a parameter, and each value has
    /// the form of its parameter.
    values: &'a Map<String, Value>,
}

impl<'a> Arguments<'a> {
    /// Checks `values` against `params`.
    ///
    /// # Errors
    ///
    /// A usage [`Failure`] for a key that is not a parameter, for an absent required
    /// argument and for a value that does not have the form of its parameter.
    pub fn check(values: &'a Map<String, Value>, params: &[Param]) -> Result<Self, Failure> {
        if let Some(key) = values
            .keys()
            .find(|key| !params.iter().any(|param| param.name == key.as_str()))
        {
            return Err(usage(key, "is not a parameter of this tool"));
        }

        for param in params {
            match values.get(param.name) {
                Some(value) => {
                    check_value(value, param.shape)
                        .map_err(|problem| usage(param.name, problem))?;
                }
                None if param.required => return Err(usage(param.name, "is required")),
                None => {}
            }
        }

        Ok(Self { values })
    }

    /// Returns the number of the parameter `name`. `None` when the call does not have it.
    #[must_use]
    pub fn number(self, name: &str) -> Option<u64> {
        self.values.get(name).and_then(number)
    }

    /// Returns the integer of the parameter `name`. `None` when the call does not have it.
    #[must_use]
    pub fn integer(self, name: &str) -> Option<u64> {
        self.values.get(name).and_then(Value::as_u64)
    }

    /// Returns the width of the parameter `name`. `None` when the call does not have it.
    #[must_use]
    pub fn width(self, name: &str) -> Option<Width> {
        self.integer(name).and_then(width)
    }

    /// Returns the text of the parameter `name`. `None` when the call does not have it.
    #[must_use]
    pub fn text(self, name: &str) -> Option<&'a str> {
        self.values.get(name).and_then(Value::as_str)
    }

    /// Returns the flag of the parameter `name`. `None` when the call does not have it.
    #[must_use]
    pub fn flag(self, name: &str) -> Option<bool> {
        self.values.get(name).and_then(Value::as_bool)
    }

    /// Returns the numbers of the parameter `name`. Empty when the call does not have it.
    #[must_use]
    pub fn numbers(self, name: &str) -> Vec<u64> {
        self.list(name).filter_map(number).collect()
    }

    /// Returns the texts of the parameter `name`. Empty when the call does not have it.
    #[must_use]
    pub fn names(self, name: &str) -> Vec<&'a str> {
        self.list(name).filter_map(Value::as_str).collect()
    }

    /// Returns the elements of the list of the parameter `name`.
    fn list(self, name: &str) -> impl Iterator<Item = &'a Value> {
        self.values
            .get(name)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    }
}

/// Makes the usage failure for the argument `name`.
fn usage(name: &str, problem: &str) -> Failure {
    Failure::new(Kind::Usage, format!("argument `{name}` {problem}"))
}

/// Checks that `value` has the form `shape`.
///
/// # Errors
///
/// A text that completes the sentence "argument `x` ...".
fn check_value(value: &Value, shape: Shape) -> Result<(), &'static str> {
    let valid = match shape {
        Shape::Number => number(value).is_some(),
        Shape::Integer { min, max } => value
            .as_u64()
            .is_some_and(|integer| (min..=max).contains(&integer)),
        Shape::Width => value.as_u64().and_then(width).is_some(),
        Shape::Text { max } => value.as_str().is_some_and(|text| text_fits(text, max)),
        Shape::Flag => value.is_boolean(),
        Shape::Choice(words) => value.as_str().is_some_and(|word| words.contains(&word)),
        Shape::Numbers { max } => list_fits(value, max, |element| number(element).is_some()),
        Shape::Names { max } => list_fits(value, max, |element| {
            element
                .as_str()
                .is_some_and(|text| text_fits(text, MAX_NAME_CHARS))
        }),
    };

    if valid { Ok(()) } else { Err(problem(shape)) }
}

/// Returns the rule of `shape` as the end of a sentence.
const fn problem(shape: Shape) -> &'static str {
    match shape {
        Shape::Number => {
            "must be an integer from 0 to 2^64-1, or text with 0x and 1 to 16 hexadecimal digits"
        }
        Shape::Integer { .. } => "must be an integer in the range of the schema",
        Shape::Width => "must be 8, 16, 32 or 64",
        Shape::Text { .. } => "must be text with a length in the range of the schema",
        Shape::Flag => "must be true or false",
        Shape::Choice(_) => "must be one of the words of the schema",
        Shape::Numbers { .. } => {
            "must be a list of numbers with a length in the range of the schema"
        }
        Shape::Names { .. } => "must be a list of names with a length in the range of the schema",
    }
}

/// Reports if `text` has 1 to `max` characters.
fn text_fits(text: &str, max: usize) -> bool {
    !text.is_empty() && text.chars().count() <= max
}

/// Reports if `value` is a list of 1 to `max` elements and each element is `valid`.
fn list_fits(value: &Value, max: usize, valid: impl Fn(&Value) -> bool) -> bool {
    value.as_array().is_some_and(|elements| {
        !elements.is_empty() && elements.len() <= max && elements.iter().all(valid)
    })
}

/// Reads a number of 64 bits: an integer, or text with `0x` and 1 to 16 hexadecimal
/// digits. `None` for each other value.
fn number(value: &Value) -> Option<u64> {
    if let Some(integer) = value.as_u64() {
        return Some(integer);
    }

    let text = value.as_str()?;
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))?;

    if digits.is_empty() || digits.len() > 16 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }

    u64::from_str_radix(digits, 16).ok()
}

/// Returns the width of `bits`, or `None` for a size that is not a width.
const fn width(bits: u64) -> Option<Width> {
    match bits {
        8 => Some(Width::Bits8),
        16 => Some(Width::Bits16),
        32 => Some(Width::Bits32),
        64 => Some(Width::Bits64),
        _ => None,
    }
}

/// Writes `value` as hexadecimal text with `0x` and two digits for each byte of `width`.
#[must_use]
pub fn hex(value: u64, width: Width) -> String {
    match width {
        Width::Bits8 => format!("{value:#04x}"),
        Width::Bits16 => format!("{value:#06x}"),
        Width::Bits32 => format!("{value:#010x}"),
        Width::Bits64 => format!("{value:#018x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parameters of the tests: one of each shape.
    const PARAMS: &[Param] = &[
        Param {
            name: "address",
            shape: Shape::Number,
            required: true,
            description: "an address",
        },
        Param {
            name: "count",
            shape: Shape::Integer { min: 1, max: 4 },
            required: false,
            description: "a count",
        },
        Param {
            name: "width",
            shape: Shape::Width,
            required: false,
            description: "a width",
        },
        Param {
            name: "target",
            shape: Shape::Text { max: 3 },
            required: false,
            description: "a name",
        },
        Param {
            name: "verify",
            shape: Shape::Flag,
            required: false,
            description: "a flag",
        },
        Param {
            name: "mode",
            shape: Shape::Choice(&["run", "halt"]),
            required: false,
            description: "a mode",
        },
        Param {
            name: "values",
            shape: Shape::Numbers { max: 2 },
            required: false,
            description: "numbers",
        },
        Param {
            name: "names",
            shape: Shape::Names { max: 2 },
            required: false,
            description: "names",
        },
    ];

    /// Checks the arguments `values` against [`PARAMS`].
    fn check(values: &Value) -> Result<(), Failure> {
        Arguments::check(values.as_object().unwrap(), PARAMS).map(|_| ())
    }

    /// Returns the message of the failure of `values`.
    fn refusal(values: &Value) -> String {
        let failure = check(values).unwrap_err();
        assert_eq!(failure.kind, Kind::Usage, "{failure:?}");

        failure.message
    }

    /// Numbers are integers or `0x` text, and the getters read both forms.
    #[test]
    fn numbers_have_two_forms() {
        let values = json!({ "address": "0x0800_0000" });
        assert!(
            refusal(&values).contains("`address`"),
            "an underscore passes"
        );

        let values = json!({ "address": "0X2000000A", "values": [1, "0xff"] });
        let arguments = Arguments::check(values.as_object().unwrap(), PARAMS).unwrap();

        assert_eq!(arguments.number("address"), Some(0x2000_000a));
        assert_eq!(arguments.numbers("values"), [1, 255]);
        assert_eq!(number(&json!(u64::MAX)), Some(u64::MAX));
        assert_eq!(number(&json!("0xffffffffffffffff")), Some(u64::MAX));
        assert_eq!(number(&json!("0x10000000000000000")), None);
        assert_eq!(number(&json!("0x")), None);
        assert_eq!(number(&json!("16")), None);
        assert_eq!(number(&json!(-1)), None);
        assert_eq!(number(&json!(1.5)), None);
    }

    /// A value out of its bounds is refused, with the name of the argument.
    #[test]
    fn bounds_are_checked() {
        for values in [
            json!({ "address": 0, "count": 0 }),
            json!({ "address": 0, "count": 5 }),
            json!({ "address": 0, "width": 12 }),
            json!({ "address": 0, "target": "" }),
            json!({ "address": 0, "target": "four" }),
            json!({ "address": 0, "verify": "yes" }),
            json!({ "address": 0, "mode": "init" }),
            json!({ "address": 0, "values": [] }),
            json!({ "address": 0, "values": [1, 2, 3] }),
            json!({ "address": 0, "names": ["pc", ""] }),
            json!({ "address": 0, "names": "pc" }),
            json!({ "address": null }),
        ] {
            let message = refusal(&values);
            let name = values
                .as_object()
                .unwrap()
                .keys()
                .next_back()
                .unwrap()
                .clone();

            assert!(
                message.contains(&format!("`{name}`")),
                "{values}: {message}"
            );
        }
    }

    /// An unknown key and an absent required argument are refused.
    #[test]
    fn keys_are_checked() {
        assert!(refusal(&json!({ "address": 0, "extra": 1 })).contains("`extra`"));
        assert!(refusal(&json!({ "count": 1 })).contains("`address` is required"));
        assert!(
            check(&json!({ "address": 0 })).is_ok(),
            "the minimum passes"
        );
    }

    /// The width text gives the width and the multi-byte text counts characters.
    #[test]
    fn widths_and_texts() {
        let values = json!({ "address": 0, "width": 16, "target": "äöü" });
        let arguments = Arguments::check(values.as_object().unwrap(), PARAMS).unwrap();

        assert_eq!(arguments.width("width"), Some(Width::Bits16));
        assert_eq!(arguments.text("target"), Some("äöü"));
        assert_eq!(arguments.flag("verify"), None);
        assert!(
            arguments.names("names").is_empty(),
            "an absent list is empty"
        );
    }

    /// The schema has each parameter, its bounds, the required list and no other keys.
    #[test]
    fn schema_follows_the_params() {
        let schema = input_schema(PARAMS);

        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["required"], json!(["address"]));
        assert_eq!(schema["properties"]["count"]["maximum"], 4);
        assert_eq!(schema["properties"]["target"]["maxLength"], 3);
        assert_eq!(schema["properties"]["values"]["maxItems"], 2);
        assert_eq!(schema["properties"]["mode"]["enum"], json!(["run", "halt"]));
        assert_eq!(schema["properties"]["width"]["description"], "a width");
        assert!(
            schema["properties"]["address"]["oneOf"].is_array(),
            "{schema}"
        );
        assert!(
            input_schema(&[]).get("required").is_none(),
            "an empty required list"
        );
    }

    /// Hexadecimal text has two digits for each byte of the width.
    #[test]
    fn hex_has_the_width() {
        assert_eq!(hex(0xa, Width::Bits8), "0x0a");
        assert_eq!(hex(0xa, Width::Bits32), "0x0000000a");
        assert_eq!(hex(u64::MAX, Width::Bits64), "0xffffffffffffffff");
    }
}
