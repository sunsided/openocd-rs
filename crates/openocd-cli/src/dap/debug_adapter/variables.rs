//! Scopes and variables: `scopes`, `variables`, `setVariable` and `evaluate`.
//!
//! Each stack frame has two scopes: `Locals` and `Registers`. The locals and the values of
//! `evaluate` are variable objects of GDB (`-var-create`); their children come from
//! `-var-list-children`. The registers come from `-data-list-register-values`.
//!
//! A variables reference is a number that the debug adapter gives out for one stop. The
//! references and the variable objects are valid until the target runs again. The next
//! request after that deletes the old variable objects with `-var-delete`.
//!
//! The limits: [`MAX_HANDLES`] references for each stop, [`MAX_DEPTH`] levels of
//! children, [`MAX_CHILDREN`] children for each request, [`MAX_LOCALS`] locals and
//! [`MAX_REGISTERS`] registers. A value beyond a limit has no children.
//!
//! `evaluate` is read-only. GDB evaluates the expression with `may-write-memory` and
//! `may-write-registers` off, thus an assignment fails ("Writing to memory is not
//! allowed", observed with GDB 17.1). GDB calls no function of the target: the debug
//! adapter sets `may-call-functions off` at the start. `setVariable` writes, because the
//! DAP client sends it for a change by the user.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::DebugAdapter;
use super::report;
use super::run_control::frame_location;
use crate::dap::config;
use crate::dap::mi::{self, Tuple};
use crate::failure::{Failure, Kind};

/// The largest number of variables references for one stop.
pub const MAX_HANDLES: usize = 4096;

/// The deepest level of children. A child at this level has no children.
pub const MAX_DEPTH: u32 = 16;

/// The largest number of children in one `variables` response.
pub const MAX_CHILDREN: u32 = 1000;

/// The largest number of locals of one frame.
pub const MAX_LOCALS: usize = 256;

/// The largest number of registers of one frame.
pub const MAX_REGISTERS: usize = 1024;

/// What a variables reference stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Container {
    /// The locals and arguments of a frame.
    Locals {
        /// The GDB thread number.
        thread: i64,
        /// The frame level. 0 is the innermost frame.
        level: i64,
    },
    /// The registers of a frame.
    Registers {
        /// The GDB thread number.
        thread: i64,
        /// The frame level.
        level: i64,
    },
    /// The children of a GDB variable object.
    Object {
        /// The name of the variable object, for example `var1.state`.
        name: String,
        /// The level of the object. A local or an expression has the level 0.
        depth: u32,
    },
}

/// One variables reference: the container and the variable objects of its members.
#[derive(Debug, Clone)]
struct Handle {
    /// What the reference stands for.
    container: Container,
    /// The members that the last `variables` response gave: the display name and the
    /// name of the variable object.
    members: Vec<(String, String)>,
}

/// The variables references and the variable objects of the current stop.
#[derive(Debug, Default)]
pub struct Handles {
    /// The references. The reference of an entry is its index plus 1.
    entries: Vec<Handle>,
    /// The variable objects that `-var-create` made in this stop.
    roots: Vec<String>,
    /// The variable objects of the earlier stops, to delete before the next use.
    stale: Vec<String>,
    /// The register names of GDB, by register number. Empty names are gaps.
    register_names: Option<Vec<String>>,
}

impl Handles {
    /// Gives out a reference for `container`. Returns 0, which is no reference, after
    /// [`MAX_HANDLES`] references.
    pub fn add(&mut self, container: Container) -> i64 {
        if self.entries.len() >= MAX_HANDLES {
            return 0;
        }

        self.entries.push(Handle {
            container,
            members: Vec::new(),
        });

        i64::try_from(self.entries.len()).unwrap_or(0)
    }

    /// Gives out a reference for the children of the variable object `name` at `depth`,
    /// when it has children and `depth` is below [`MAX_DEPTH`]. Else 0.
    pub fn object(&mut self, name: &str, depth: u32, has_children: bool) -> i64 {
        if !has_children || depth >= MAX_DEPTH {
            return 0;
        }

        self.add(Container::Object {
            name: name.to_owned(),
            depth,
        })
    }

    /// Returns the container of `reference`.
    #[must_use]
    pub fn container(&self, reference: i64) -> Option<&Container> {
        self.handle(reference).map(|handle| &handle.container)
    }

    /// Returns the variable object of the member `name` of `reference`.
    #[must_use]
    pub fn member(&self, reference: i64, name: &str) -> Option<&str> {
        let handle = self.handle(reference)?;

        handle
            .members
            .iter()
            .find(|(member, _)| member == name)
            .map(|(_, object)| object.as_str())
    }

    /// Records the members of `reference` from the last `variables` response.
    pub fn remember(&mut self, reference: i64, members: Vec<(String, String)>) {
        let index = usize::try_from(reference.saturating_sub(1)).ok();

        if let Some(handle) = index.and_then(|index| self.entries.get_mut(index)) {
            handle.members = members;
        }
    }

    /// Ends the references of this stop. The variable objects become stale.
    pub fn invalidate(&mut self) {
        self.entries.clear();
        self.stale.append(&mut self.roots);
    }

    /// Forgets the register names, for a new connection.
    pub fn forget_registers(&mut self) {
        self.register_names = None;
    }

    /// Returns the handle of `reference`.
    fn handle(&self, reference: i64) -> Option<&Handle> {
        let index = usize::try_from(reference.checked_sub(1)?).ok()?;

        self.entries.get(index)
    }
}

/// The arguments of `scopes`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScopesArguments {
    /// The DAP frame id.
    frame_id: i64,
}

/// The arguments of `variables`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VariablesArguments {
    /// The reference of the container.
    variables_reference: i64,
    /// The index of the first child.
    #[serde(default)]
    start: Option<u32>,
    /// The number of children. 0 or absent is all, up to [`MAX_CHILDREN`].
    #[serde(default)]
    count: Option<u32>,
}

/// The arguments of `setVariable`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetVariableArguments {
    /// The reference of the container.
    variables_reference: i64,
    /// The name of the variable in the container.
    name: String,
    /// The new value, as an expression.
    value: String,
}

/// The arguments of `evaluate`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EvaluateArguments {
    /// The expression.
    expression: String,
    /// The DAP frame id. Absent selects the frame that GDB has selected.
    #[serde(default)]
    frame_id: Option<i64>,
}

impl DebugAdapter<'_> {
    /// Answers `scopes`: the locals and the registers of the frame.
    ///
    /// # Errors
    ///
    /// A usage [`Failure`] for invalid arguments, an unknown frame id, or without
    /// connection.
    pub(super) fn scopes(&mut self, arguments: &Value) -> Result<Value, Failure> {
        let arguments: ScopesArguments = config::read(arguments)?;
        self.require_connection()?;

        let (thread, level) = frame_location(arguments.frame_id).ok_or_else(|| {
            Failure::new(
                Kind::Usage,
                format!("unknown frame id {}", arguments.frame_id),
            )
        })?;
        let locals = self.variables.add(Container::Locals { thread, level });
        let registers = self.variables.add(Container::Registers { thread, level });

        Ok(json!({ "scopes": [
            { "name": "Locals", "presentationHint": "locals", "variablesReference": locals, "expensive": false },
            { "name": "Registers", "presentationHint": "registers", "variablesReference": registers, "expensive": false },
        ] }))
    }

    /// Answers `variables` for a scope or for the children of a value.
    ///
    /// # Errors
    ///
    /// A [`Failure`] for invalid arguments, an unknown reference, a running target, or a
    /// failed GDB command.
    pub(super) async fn variables(&mut self, arguments: &Value) -> Result<Value, Failure> {
        let arguments: VariablesArguments = config::read(arguments)?;
        let reference = arguments.variables_reference;
        let container = self.container(reference)?;
        self.require_halted()?;
        self.drop_stale().await;

        let variables = match container {
            Container::Locals { thread, level } => self.locals(reference, thread, level).await?,
            Container::Registers { thread, level } => self.registers(thread, level).await?,
            Container::Object { name, depth } => {
                let start = arguments.start.unwrap_or(0);
                let count = arguments
                    .count
                    .filter(|count| *count > 0)
                    .unwrap_or(MAX_CHILDREN);
                self.children(reference, &name, depth, start, count.min(MAX_CHILDREN))
                    .await?
            }
        };

        Ok(json!({ "variables": variables }))
    }

    /// Answers `setVariable`: `-var-assign` for a local or a child, an assignment to the
    /// register for a register.
    ///
    /// # Errors
    ///
    /// A [`Failure`] for invalid arguments, an unknown reference or name, a running
    /// target, or a refusal of GDB.
    pub(super) async fn set_variable(&mut self, arguments: &Value) -> Result<Value, Failure> {
        let arguments: SetVariableArguments = config::read(arguments)?;
        let reference = arguments.variables_reference;
        let container = self.container(reference)?;
        self.require_halted()?;

        let results = match container {
            Container::Registers { thread, level } => {
                self.set_register(thread, level, &arguments.name, &arguments.value)
                    .await?
            }
            Container::Locals { .. } | Container::Object { .. } => {
                let object = self
                    .variables
                    .member(reference, &arguments.name)
                    .ok_or_else(|| {
                        Failure::new(
                            Kind::Usage,
                            format!("unknown variable {:?}", arguments.name),
                        )
                    })?;
                let command = format!(
                    "-var-assign {} {}",
                    mi::quote(object),
                    mi::quote(&arguments.value)
                );
                self.execute(&command).await?
            }
        };

        Ok(json!({ "value": results.text("value").unwrap_or_default() }))
    }

    /// Answers `evaluate` with GDB writes off: the expression cannot change the target.
    ///
    /// # Errors
    ///
    /// A [`Failure`] for invalid arguments, a running target, or when GDB cannot evaluate
    /// the expression. The message is the one of GDB.
    pub(super) async fn evaluate(&mut self, arguments: &Value) -> Result<Value, Failure> {
        let arguments: EvaluateArguments = config::read(arguments)?;
        let frame = match arguments.frame_id {
            Some(id) => {
                let (thread, level) = frame_location(id)
                    .ok_or_else(|| Failure::new(Kind::Usage, format!("unknown frame id {id}")))?;
                format!("--thread {thread} --frame {level} ")
            }
            None => String::new(),
        };
        self.require_halted()?;
        self.drop_stale().await;

        self.allow_writes(false).await?;
        let outcome = self.evaluate_read_only(&frame, &arguments.expression).await;
        let restored = self.allow_writes(true).await;
        let body = outcome?;
        restored?;

        Ok(body)
    }

    /// Evaluates `expression` in `frame` (GDB options or empty) as a variable object.
    ///
    /// GDB makes a variable object also for an expression that it cannot evaluate, with
    /// an empty value, and the text of `-var-create` for an unknown symbol has no reason
    /// (both observed with GDB 17.1). In both cases `-data-evaluate-expression` gives the
    /// result or the reason.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of GDB.
    async fn evaluate_read_only(
        &mut self,
        frame: &str,
        expression: &str,
    ) -> Result<Value, Failure> {
        let quoted = mi::quote(expression);
        let created = self
            .execute(&format!("-var-create {frame}- * {quoted}"))
            .await;

        if let Ok(results) = &created
            && let Some(name) = results.text("name")
        {
            self.variables.roots.push(name.to_owned());
        }

        match created {
            Ok(results) if !results.text("value").unwrap_or_default().is_empty() => {
                let mut variable = self.variable(expression, &results, 0);

                variable.remove("name");
                if let Some(value) = variable.remove("value") {
                    variable.insert("result".to_owned(), value);
                }

                Ok(Value::Object(variable))
            }
            Ok(_)
            | Err(Failure {
                kind: Kind::Command,
                ..
            }) => {
                let results = self
                    .execute(&format!("-data-evaluate-expression {frame}{quoted}"))
                    .await?;
                Ok(
                    json!({ "result": results.text("value").unwrap_or_default(), "variablesReference": 0 }),
                )
            }
            Err(failure) => Err(failure),
        }
    }

    /// Returns the locals of a frame as variable objects, and records them as members of
    /// `reference`.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of `-stack-list-variables`.
    async fn locals(
        &mut self,
        reference: i64,
        thread: i64,
        level: i64,
    ) -> Result<Vec<Value>, Failure> {
        let frame = format!("--thread {thread} --frame {level}");
        let results = self
            .execute(&format!("-stack-list-variables {frame} --no-values"))
            .await?;
        let names: Vec<String> = results
            .get("variables")
            .and_then(mi::Value::as_list)
            .unwrap_or_default()
            .iter()
            .filter_map(mi::Value::as_tuple)
            .filter_map(|variable| variable.text("name").map(ToOwned::to_owned))
            .take(MAX_LOCALS)
            .collect();

        let mut variables = Vec::new();
        let mut members = Vec::new();

        for name in names {
            match self
                .execute(&format!("-var-create {frame} - * {}", mi::quote(&name)))
                .await
            {
                Ok(results) => {
                    if let Some(object) = results.text("name") {
                        self.variables.roots.push(object.to_owned());
                        members.push((name.clone(), object.to_owned()));
                    }

                    variables.push(Value::Object(self.variable(&name, &results, 0)));
                }
                Err(failure) if failure.kind == Kind::Command => {
                    variables.push(
                        json!({ "name": name, "value": failure.message, "variablesReference": 0 }),
                    );
                }
                Err(failure) => return Err(failure),
            }
        }

        self.variables.remember(reference, members);

        Ok(variables)
    }

    /// Returns the children of the variable object `name` at `depth`, from the index
    /// `start`, at most `count`, and records them as members of `reference`.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of `-var-list-children`.
    async fn children(
        &mut self,
        reference: i64,
        name: &str,
        depth: u32,
        start: u32,
        count: u32,
    ) -> Result<Vec<Value>, Failure> {
        let children = self.child_objects(name, start, count).await?;
        let depth = depth.saturating_add(1);

        let mut variables = Vec::new();
        let mut members = Vec::new();

        for child in &children {
            let display = child
                .text("exp")
                .or_else(|| child.text("name"))
                .unwrap_or("?")
                .to_owned();

            if let Some(object) = child.text("name") {
                members.push((display.clone(), object.to_owned()));
            }

            variables.push(Value::Object(self.variable(&display, child, depth)));
        }

        self.variables.remember(reference, members);

        Ok(variables)
    }

    /// Returns the child tuples of the variable object `name`, from the index `start`, at
    /// most `count`.
    ///
    /// For a C++ class, GDB gives the access groups `public`, `private` and `protected`
    /// as children without a type (observed with GDB 17.1). The members of each group
    /// take its place, so that the DAP client shows the members directly.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of `-var-list-children`.
    async fn child_objects(
        &mut self,
        name: &str,
        start: u32,
        count: u32,
    ) -> Result<Vec<Tuple>, Failure> {
        let direct = self
            .list_children(name, start, start.saturating_add(count))
            .await?;
        let mut children = Vec::new();

        for child in direct {
            let group = child.text("name").filter(|_| is_access_group(&child));

            match group {
                Some(group) => {
                    let group = group.to_owned();
                    children.extend(self.list_children(&group, 0, MAX_CHILDREN).await?);
                }
                None => children.push(child),
            }
        }

        Ok(children)
    }

    /// Returns the child tuples of `-var-list-children` for `name` from `start` up to
    /// `end`.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of `-var-list-children`.
    async fn list_children(
        &mut self,
        name: &str,
        start: u32,
        end: u32,
    ) -> Result<Vec<Tuple>, Failure> {
        let command = format!(
            "-var-list-children --all-values {} {start} {end}",
            mi::quote(name)
        );
        let results = self.execute(&command).await?;
        let children = results
            .get("children")
            .and_then(mi::Value::as_list)
            .unwrap_or_default();

        Ok(children
            .iter()
            .filter_map(mi::Value::as_tuple)
            .cloned()
            .collect())
    }

    /// Returns the registers of a frame.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of `-data-list-register-names` or `-data-list-register-values`.
    async fn registers(&mut self, thread: i64, level: i64) -> Result<Vec<Value>, Failure> {
        let names = self.register_names().await?;
        let command = format!(
            "-data-list-register-values --thread {thread} --frame {level} --skip-unavailable x"
        );
        let results = self.execute(&command).await?;
        let values = results
            .get("register-values")
            .and_then(mi::Value::as_list)
            .unwrap_or_default();

        Ok(values
            .iter()
            .filter_map(mi::Value::as_tuple)
            .filter_map(|register| {
                let number: usize = register.text("number")?.parse().ok()?;
                let name = names.get(number).filter(|name| !name.is_empty())?;
                let value = register.text("value")?;

                Some(json!({ "name": name, "value": value, "variablesReference": 0 }))
            })
            .take(MAX_REGISTERS)
            .collect())
    }

    /// Writes `value` to the register `name` of a frame.
    ///
    /// # Errors
    ///
    /// A usage [`Failure`] for an unknown register, else the [`Failure`] of GDB.
    async fn set_register(
        &mut self,
        thread: i64,
        level: i64,
        name: &str,
        value: &str,
    ) -> Result<Tuple, Failure> {
        let names = self.register_names().await?;

        if name.is_empty() || !names.iter().any(|known| known == name) {
            return Err(Failure::new(
                Kind::Usage,
                format!("unknown register {name:?}"),
            ));
        }

        let assignment = mi::quote(&format!("${name} = {value}"));

        self.execute(&format!(
            "-data-evaluate-expression --thread {thread} --frame {level} {assignment}"
        ))
        .await
    }

    /// Returns the register names of GDB. Reads them once for each connection.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of `-data-list-register-names`.
    async fn register_names(&mut self) -> Result<Vec<String>, Failure> {
        if let Some(names) = &self.variables.register_names {
            return Ok(names.clone());
        }

        let results = self.execute("-data-list-register-names").await?;
        let names: Vec<String> = results
            .get("register-names")
            .and_then(mi::Value::as_list)
            .unwrap_or_default()
            .iter()
            .map(|name| name.as_str().unwrap_or_default().to_owned())
            .collect();
        self.variables.register_names = Some(names.clone());

        Ok(names)
    }

    /// Returns the DAP variable `name` for the variable object `object` at `depth`.
    fn variable(&mut self, name: &str, object: &Tuple, depth: u32) -> Map<String, Value> {
        let has_children = object
            .text("numchild")
            .and_then(|count| count.parse::<u64>().ok())
            .is_some_and(|count| count > 0);
        let reference = object.text("name").map_or(0, |object| {
            self.variables.object(object, depth, has_children)
        });

        let mut json = Map::new();
        json.insert("name".to_owned(), json!(name));
        json.insert(
            "value".to_owned(),
            json!(object.text("value").unwrap_or_default()),
        );
        json.insert("variablesReference".to_owned(), json!(reference));

        if let Some(kind) = object.text("type") {
            json.insert("type".to_owned(), json!(kind));
        }

        json
    }

    /// Returns the container of `reference`.
    ///
    /// # Errors
    ///
    /// A usage [`Failure`] for a reference of an earlier stop or an unknown one.
    fn container(&self, reference: i64) -> Result<Container, Failure> {
        self.variables.container(reference).cloned().ok_or_else(|| {
            Failure::new(
                Kind::Usage,
                format!("unknown variables reference {reference}: the target ran after it"),
            )
        })
    }

    /// Deletes the variable objects of the earlier stops. A failure goes to the standard
    /// error only.
    async fn drop_stale(&mut self) {
        for name in std::mem::take(&mut self.variables.stale) {
            if let Err(failure) = self
                .execute(&format!("-var-delete {}", mi::quote(&name)))
                .await
            {
                report(&format!(
                    "cannot delete the variable object {name}: {}",
                    failure.message
                ));
            }
        }
    }

    /// Permits or forbids writes of GDB to the memory and the registers of the target.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of `-gdb-set`.
    async fn allow_writes(&mut self, allowed: bool) -> Result<(), Failure> {
        let value = if allowed { "on" } else { "off" };

        self.execute(&format!("-gdb-set may-write-memory {value}"))
            .await?;
        self.execute(&format!("-gdb-set may-write-registers {value}"))
            .await?;

        Ok(())
    }
}

/// Reports if `child` is a C++ access group: `public`, `private` or `protected` without a
/// type.
fn is_access_group(child: &Tuple) -> bool {
    child.get("type").is_none()
        && matches!(child.text("exp"), Some("public" | "private" | "protected"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the access groups without a type are groups (records of GDB 17.1).
    #[test]
    fn access_groups() {
        let child = |line: &str| match mi::parse(line).unwrap() {
            mi::Record::Result { results, .. } => results,
            other => panic!("no results in {other:?}"),
        };

        assert!(is_access_group(&child(
            r#"1^done,name="var1.public",exp="public",numchild="3",value="",thread-id="1""#
        )));
        assert!(!is_access_group(&child(
            r#"1^done,name="var1.public",exp="public",numchild="0",value="1",type="int""#
        )));
        assert!(!is_access_group(&child(
            r#"1^done,name="var1.loops",exp="loops",numchild="0",value="7""#
        )));
    }

    /// References count from 1, end at the limit, and end with the stop.
    #[test]
    fn references_are_bounded() {
        let mut handles = Handles::default();

        let first = handles.add(Container::Locals {
            thread: 1,
            level: 0,
        });
        for _ in 1..MAX_HANDLES {
            assert!(
                handles.add(Container::Registers {
                    thread: 1,
                    level: 0
                }) > 0,
                "below the limit"
            );
        }

        assert_eq!(first, 1);
        assert_eq!(
            handles.add(Container::Locals {
                thread: 1,
                level: 1
            }),
            0
        );
        assert_eq!(
            handles.container(1),
            Some(&Container::Locals {
                thread: 1,
                level: 0
            })
        );

        handles.invalidate();
        assert_eq!(handles.container(1), None);
        assert_eq!(handles.container(0), None);
        assert_eq!(handles.container(-1), None);
    }

    /// A value without children and a value at the deepest level get no reference.
    #[test]
    fn depth_is_bounded() {
        let mut handles = Handles::default();

        assert_eq!(handles.object("var1", 0, false), 0);
        assert_eq!(handles.object("var1", MAX_DEPTH, true), 0);
        assert_eq!(handles.object("var1.next", MAX_DEPTH - 1, true), 1);
    }

    /// Members map display names to variable objects, and the stop makes the variable
    /// objects stale.
    #[test]
    fn members_and_stale_objects() {
        let mut handles = Handles::default();
        let reference = handles.add(Container::Locals {
            thread: 1,
            level: 0,
        });
        handles.roots.push("var1".to_owned());

        handles.remember(reference, vec![("count".to_owned(), "var1".to_owned())]);
        assert_eq!(handles.member(reference, "count"), Some("var1"));
        assert_eq!(handles.member(reference, "other"), None);

        handles.invalidate();
        assert_eq!(handles.stale, ["var1"]);
        assert!(handles.roots.is_empty(), "{handles:?}");
    }
}
