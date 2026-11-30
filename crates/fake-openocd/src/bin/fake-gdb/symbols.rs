//! The symbols of the fake target: locals, variable objects, registers and expressions.
//!
//! Frame 0 (`main`) has three locals:
//!
//! - `count`: an `int` with the value 42;
//! - `state`: a `struct state` with `loops` (7) and `flags` (an array of 3 bytes);
//! - `node`: a `struct node *` that points to itself, thus its children never end.
//!
//! The global `g_counter` is an `unsigned int` with the value 5. The global `g_object` is
//! a C++ object: its only child is the access group `public` with `x` and `y`. Variable objects have the
//! names of GDB: `var1` for a root, `var1.state` for a child. The records and the error
//! texts follow GDB 17.1 (observed), except where a comment says otherwise.

use std::collections::HashMap;

/// The register names, by number, with a gap as GDB has them for a Cortex-M.
const REGISTER_NAMES: &str = r#"["r0","r1","sp","lr","pc","","xPSR"]"#;

/// The register values of frame 0, in hexadecimal: number and value.
const REGISTERS: [(u32, &str); 6] = [
    (0, "0x0"),
    (1, "0x1"),
    (2, "0x20001000"),
    (3, "0x8000101"),
    (4, "0x8000100"),
    (6, "0x1000000"),
];

/// The refusal of a frame command while the target runs (observed with GDB 17.1).
const THREAD_RUNNING: &str = "Selected thread is running.";

/// The GDB settings that forbid writes.
#[derive(Clone, Copy)]
pub struct Writes {
    /// `may-write-memory` is on.
    pub memory: bool,
    /// `may-write-registers` is on.
    pub registers: bool,
}

/// One value of the fake program.
struct Node {
    /// The C type.
    kind: &'static str,
    /// The value as GDB writes it.
    value: String,
    /// The names of the children.
    children: Vec<String>,
}

/// The variable objects of the fake GDB.
#[derive(Default)]
pub struct Symbols {
    /// The path of each variable object: the root expression and the child names.
    objects: HashMap<String, Vec<String>>,
    /// The number of the last root.
    last: u32,
}

impl Symbols {
    /// Answers `-stack-list-variables` for `words`.
    pub fn locals(token: &str, words: &[String], running: bool) -> String {
        if running {
            return super::error(token, THREAD_RUNNING);
        }

        if frame(words) == Some("0") {
            return format!(
                r#"{token}^done,variables=[{{name="count"}},{{name="state"}},{{name="node"}}]"#
            );
        }

        format!("{token}^done,variables=[]")
    }

    /// Answers `-var-create` for `words`. GDB makes a variable object with an empty value
    /// for an expression that it cannot evaluate (observed for an assignment with writes
    /// off), and refuses an unknown symbol with a text without reason (observed).
    pub fn create(&mut self, token: &str, words: &[String], writes: Writes) -> String {
        let rest = skip_frame_options(words);
        let ["-", "*", expression] = rest.as_slice() else {
            return super::error(token, "fake-gdb: bad -var-create arguments");
        };

        let node = match evaluate(expression, writes) {
            Ok(node) => node,
            Err(Failure::Unknown) => {
                return super::error(token, "-var-create: unable to create variable object");
            }
            Err(Failure::Refused(_)) => Node {
                kind: "int",
                value: String::new(),
                children: Vec::new(),
            },
        };

        self.last = self.last.saturating_add(1);
        let name = format!("var{}", self.last);
        self.objects
            .insert(name.clone(), vec![(*expression).to_owned()]);

        format!(
            r#"{token}^done,name="{name}",numchild="{}",value="{}",{}thread-id="1",has_more="0""#,
            node.children.len(),
            node.value,
            type_field(node.kind)
        )
    }

    /// Answers `-var-list-children --all-values NAME FROM TO`.
    pub fn children(&mut self, token: &str, words: &[String]) -> String {
        let [values, name, from, to] = words else {
            return super::error(token, "fake-gdb: bad -var-list-children arguments");
        };
        let (Some(path), "--all-values") = (self.objects.get(name).cloned(), values.as_str())
        else {
            return super::error(token, "Variable object not found");
        };
        let Some(node) = lookup(&path) else {
            return super::error(token, "Variable object not found");
        };

        let from: usize = from.parse().unwrap_or(0);
        let to: usize = to.parse().unwrap_or(usize::MAX);
        let mut children = Vec::new();

        for child in node.children.iter().take(to).skip(from) {
            let mut child_path = path.clone();
            child_path.push(child.clone());
            let Some(child_node) = lookup(&child_path) else {
                continue;
            };

            let object = format!("{name}.{child}");
            children.push(format!(
                r#"child={{name="{object}",exp="{child}",numchild="{}",value="{}",{}thread-id="1"}}"#,
                child_node.children.len(),
                child_node.value,
                type_field(child_node.kind)
            ));
            self.objects.insert(object, child_path);
        }

        format!(
            r#"{token}^done,numchild="{}",children=[{}],has_more="0""#,
            children.len(),
            children.join(",")
        )
    }

    /// Answers `-var-assign NAME VALUE`. Only a value without children is editable.
    pub fn assign(&self, token: &str, words: &[String], writes: Writes) -> String {
        let [name, value] = words else {
            return super::error(token, "fake-gdb: bad -var-assign arguments");
        };
        let Some(node) = self.objects.get(name).and_then(|path| lookup(path)) else {
            return super::error(token, "Variable object not found");
        };

        if !node.children.is_empty() {
            return super::error(token, "-var-assign: Variable object is not editable");
        }

        if !writes.memory {
            return super::error(
                token,
                "Writing to memory is not allowed (addr 0x20000000, len 4)",
            );
        }

        format!(r#"{token}^done,value="{value}""#)
    }

    /// Answers `-var-delete NAME`: deletes the object and its children.
    pub fn delete(&mut self, token: &str, words: &[String]) -> String {
        let [name] = words else {
            return super::error(token, "fake-gdb: bad -var-delete arguments");
        };

        if !self.objects.contains_key(name) {
            return super::error(token, "Variable object not found");
        }

        let prefix = format!("{name}.");
        let before = self.objects.len();
        self.objects
            .retain(|object, _| object != name && !object.starts_with(&prefix));

        format!(
            r#"{token}^done,ndeleted="{}""#,
            before.saturating_sub(self.objects.len())
        )
    }

    /// Answers `-data-evaluate-expression` for `words`.
    pub fn evaluate(token: &str, words: &[String], writes: Writes) -> String {
        let rest = skip_frame_options(words);
        let [expression] = rest.as_slice() else {
            return super::error(token, "fake-gdb: bad -data-evaluate-expression arguments");
        };

        match evaluate(expression, writes) {
            Ok(node) => format!(r#"{token}^done,value="{}""#, node.value),
            Err(Failure::Unknown) => super::error(
                token,
                &format!("No symbol \"{expression}\" in current context."),
            ),
            Err(Failure::Refused(message)) => super::error(token, &message),
        }
    }

    /// Answers `-data-list-register-names`.
    pub fn register_names(token: &str) -> String {
        format!("{token}^done,register-names={REGISTER_NAMES}")
    }

    /// Answers `-data-list-register-values`.
    pub fn register_values(token: &str, running: bool) -> String {
        if running {
            return super::error(token, THREAD_RUNNING);
        }

        let values: Vec<String> = REGISTERS
            .iter()
            .map(|(number, value)| format!(r#"{{number="{number}",value="{value}"}}"#))
            .collect();

        format!("{token}^done,register-values=[{}]", values.join(","))
    }
}

/// Why an expression has no value.
enum Failure {
    /// The expression has an unknown symbol.
    Unknown,
    /// GDB refuses the expression, with this text.
    Refused(String),
}

/// Evaluates an expression of the fake program.
fn evaluate(expression: &str, writes: Writes) -> Result<Node, Failure> {
    if let Some((target, value)) = assignment(expression) {
        return assign(target, value, writes);
    }

    if expression == "count + 1" {
        return Ok(leaf("int", "43"));
    }

    lookup(&[expression.to_owned()]).ok_or(Failure::Unknown)
}

/// Evaluates the assignment of `value` to `target`.
fn assign(target: &str, value: &str, writes: Writes) -> Result<Node, Failure> {
    if let Some(register) = target.strip_prefix('$') {
        let number = register_number(register).ok_or(Failure::Unknown)?;

        if !writes.registers {
            return Err(Failure::Refused(format!(
                "Writing to registers is not allowed (regno {number})"
            )));
        }

        return Ok(leaf("int", value));
    }

    let node = lookup(&[target.to_owned()]).ok_or(Failure::Unknown)?;

    if !writes.memory {
        return Err(Failure::Refused(
            "Writing to memory is not allowed (addr 0x20000000, len 4)".to_owned(),
        ));
    }

    Ok(leaf(node.kind, value))
}

/// Splits `a = b` into its sides. `==`, `<=`, `>=` and `!=` are no assignment.
fn assignment(expression: &str) -> Option<(&str, &str)> {
    let (target, value) = expression.split_once('=')?;

    if value.starts_with('=') || target.ends_with(['<', '>', '!']) {
        return None;
    }

    Some((target.trim(), value.trim()))
}

/// Returns the number of the register `name`.
fn register_number(name: &str) -> Option<usize> {
    ["r0", "r1", "sp", "lr", "pc", "", "xPSR"]
        .iter()
        .position(|candidate| *candidate == name)
}

/// Returns the value at `path`: a root expression and child names.
fn lookup(path: &[String]) -> Option<Node> {
    let (root, children) = path.split_first()?;
    let mut node = root_node(root)?;
    let mut kind_path = vec![root.as_str()];

    for child in children {
        if !node.children.contains(child) {
            return None;
        }

        kind_path.push(child);
        node = child_node(&kind_path)?;
    }

    Some(node)
}

/// Returns the value of a root expression.
fn root_node(root: &str) -> Option<Node> {
    match root {
        "count" => Some(leaf("int", "42")),
        "g_counter" => Some(leaf("unsigned int", "5")),
        "state" => Some(branch("struct state", "{...}", &["loops", "flags"])),
        "g_object" => Some(branch("Object", "{...}", &["public"])),
        "node" => Some(list_node()),
        _ => None,
    }
}

/// Returns the value of the child at `path`, whose parent exists.
fn child_node(path: &[&str]) -> Option<Node> {
    match path {
        [.., "next"] => Some(list_node()),
        ["node", .., "value"] => Some(leaf("int", "1")),
        ["state", "loops"] => Some(leaf("unsigned int", "7")),
        ["g_object", "public"] => Some(branch("", "", &["x", "y"])),
        ["g_object", "public", _] => Some(leaf("int", "3")),
        ["state", "flags"] => Some(branch("unsigned char [3]", "[3]", &["0", "1", "2"])),
        ["state", "flags", _] => Some(leaf("unsigned char", "0 '\\\\000'")),
        _ => None,
    }
}

/// Returns a node of the list that points to itself.
fn list_node() -> Node {
    branch("struct node *", "0x20000100", &["value", "next"])
}

/// Makes a value without children.
fn leaf(kind: &'static str, value: &str) -> Node {
    Node {
        kind,
        value: value.to_owned(),
        children: Vec::new(),
    }
}

/// Makes a value with children.
fn branch(kind: &'static str, value: &str, children: &[&str]) -> Node {
    Node {
        kind,
        value: value.to_owned(),
        children: children.iter().map(|child| (*child).to_owned()).collect(),
    }
}

/// Returns the `type` field of a value. A C++ access group (`public`) has no type
/// (observed with GDB 17.1).
fn type_field(kind: &str) -> String {
    if kind.is_empty() {
        String::new()
    } else {
        format!(r#"type="{kind}","#)
    }
}

/// Returns the value of `--frame` in `words`.
fn frame(words: &[String]) -> Option<&str> {
    let position = words.iter().position(|word| word == "--frame")?;

    words.get(position.saturating_add(1)).map(String::as_str)
}

/// Returns `words` without the options `--thread N` and `--frame N`.
fn skip_frame_options(words: &[String]) -> Vec<&str> {
    let mut rest = Vec::new();
    let mut iterator = words.iter();

    while let Some(word) = iterator.next() {
        if word == "--thread" || word == "--frame" {
            iterator.next();
            continue;
        }

        rest.push(word.as_str());
    }

    rest
}
