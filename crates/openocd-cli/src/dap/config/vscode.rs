//! A check of the VS Code extension in `editors/vscode` against the debug configuration.
//!
//! The extension declares the fields of `launch` and `attach` in its `package.json`, so
//! that VS Code can complete and check them in `launch.json`. The debug adapter ignores
//! unknown fields, thus a wrong name in `package.json` does not cause an error at run
//! time. These tests compare the names in `package.json` with the field names of the serde
//! types in both directions.

use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, forward_to_deserialize_any};
use serde_json::Value;

use super::{Attach, Launch, Rtt, RttChannel, Swo, SwoPort, read};

/// The fields that the DAP client always sends and the debug adapter does not use.
const CLIENT_FIELDS: [&str; 3] = ["type", "request", "name"];

/// A deserializer that reads no data. It only gets the field names of a struct.
struct FieldNames;

/// The result of [`FieldNames`]: the field names, or the text of another error.
#[derive(Debug)]
enum Probe {
    /// The field names of the struct, as serde reads them (after `rename_all`).
    Fields(&'static [&'static str]),
    /// The type is not a struct, or serde reported an error.
    Other(String),
}

impl fmt::Display for Probe {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fields(fields) => write!(formatter, "fields {fields:?}"),
            Self::Other(text) => formatter.write_str(text),
        }
    }
}

impl std::error::Error for Probe {}

impl de::Error for Probe {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self::Other(message.to_string())
    }
}

impl<'de> Deserializer<'de> for FieldNames {
    type Error = Probe;

    fn deserialize_any<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Probe> {
        Err(Probe::Other("not a struct".to_owned()))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        _visitor: V,
    ) -> Result<V::Value, Probe> {
        Err(Probe::Fields(fields))
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
        byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map enum
        identifier ignored_any
    }
}

/// Returns the field names of the struct `T`, as a DAP client sends them.
///
/// # Panics
///
/// If `T` is not a struct with derived `Deserialize`.
fn fields<T: for<'de> Deserialize<'de>>() -> BTreeSet<&'static str> {
    match T::deserialize(FieldNames) {
        Err(Probe::Fields(fields)) => fields.iter().copied().collect(),
        Err(error) => panic!("no field names: {error}"),
        Ok(_) => panic!("no field names: the probe read a value"),
    }
}

/// Returns the keys of the JSON object `object`.
///
/// # Panics
///
/// If `object` is not an object.
fn keys(object: &Value) -> BTreeSet<&str> {
    object
        .as_object()
        .unwrap_or_else(|| panic!("not an object: {object}"))
        .keys()
        .map(String::as_str)
        .collect()
}

/// Reads `package.json` of the extension and returns its debugger `ocdctl`.
///
/// # Panics
///
/// If the file is missing or not JSON, or if it has no debugger `ocdctl`.
fn debugger() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../editors/vscode/package.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    let package: Value = serde_json::from_str(&text).unwrap();

    package["contributes"]["debuggers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|debugger| debugger["type"] == "ocdctl")
        .expect("package.json has no debugger ocdctl")
        .clone()
}

/// The attributes of `launch` and `attach` have the field names of the debug adapter,
/// also in `rtt` and its channels and in `swo` and its ports.
#[test]
fn attributes_have_the_field_names() {
    let attributes = &debugger()["configurationAttributes"];
    let launch = &attributes["launch"]["properties"];
    let attach = &attributes["attach"]["properties"];

    assert_eq!(keys(launch), fields::<Launch>(), "launch");
    assert_eq!(keys(attach), fields::<Attach>(), "attach");

    for (name, request) in [("launch", launch), ("attach", attach)] {
        let rtt = &request["rtt"]["properties"];

        assert_eq!(keys(rtt), fields::<Rtt>(), "{name}.rtt");
        assert_eq!(
            keys(&rtt["channels"]["items"]["properties"]),
            fields::<RttChannel>(),
            "rtt.channels"
        );

        let swo = &request["swo"]["properties"];

        assert_eq!(keys(swo), fields::<Swo>(), "{name}.swo");
        assert_eq!(
            keys(&swo["ports"]["items"]["properties"]),
            fields::<SwoPort>(),
            "swo.ports"
        );
    }
}

/// The initial configurations are valid, and the snippets use only known fields.
#[test]
fn examples_use_the_field_names() {
    let debugger = debugger();
    let initial = debugger["initialConfigurations"].as_array().unwrap();
    let snippets = debugger["configurationSnippets"].as_array().unwrap();
    let bodies = snippets.iter().map(|snippet| &snippet["body"]);

    for configuration in initial {
        match configuration["request"].as_str() {
            Some("launch") => drop(
                read::<Launch>(configuration)
                    .unwrap_or_else(|error| panic!("{configuration}: {error:?}")),
            ),
            Some("attach") => drop(
                read::<Attach>(configuration)
                    .unwrap_or_else(|error| panic!("{configuration}: {error:?}")),
            ),
            other => panic!("unknown request {other:?}"),
        }
    }

    for configuration in initial.iter().chain(bodies) {
        let known = match configuration["request"].as_str() {
            Some("launch") => fields::<Launch>(),
            Some("attach") => fields::<Attach>(),
            other => panic!("unknown request {other:?}"),
        };
        let unknown: Vec<_> = keys(configuration)
            .into_iter()
            .filter(|key| !known.contains(key) && !CLIENT_FIELDS.contains(key))
            .collect();

        assert!(
            unknown.is_empty(),
            "unknown fields {unknown:?} in {configuration}"
        );
        assert_eq!(configuration["type"], "ocdctl", "{configuration}");
    }
}
