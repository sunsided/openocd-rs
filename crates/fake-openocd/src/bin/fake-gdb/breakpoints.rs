//! The breakpoints of the fake GDB: `-break-insert` and `-break-delete`.
//!
//! The records have the forms of GDB 17.1 (observed): a source line on `/src/main.c`
//! moves to line 10, the first line with code. `main` is one location, `dup` has two
//! locations (`addr="<MULTIPLE>"`), an address (`*0x...`) has no source. Other files and
//! functions give the errors of GDB.

/// The number of hardware breakpoints of the fake target, as on a SAMD21.
pub const HARDWARE_BREAKPOINTS: usize = 4;

/// The first line with code in `/src/main.c`.
const FIRST_CODE_LINE: u64 = 10;

/// One inserted breakpoint.
struct Breakpoint {
    /// The GDB number.
    number: u64,
    /// The number of locations: each takes one hardware breakpoint.
    locations: usize,
    /// A location is at the program counter of the stop, `0x08000100`.
    at_pc: bool,
}

/// The breakpoints of the fake GDB.
#[derive(Default)]
pub struct Breakpoints {
    /// The inserted breakpoints.
    list: Vec<Breakpoint>,
    /// The number of the last breakpoint.
    last: u64,
}

impl Breakpoints {
    /// Returns the number of locations of all breakpoints.
    pub fn locations(&self) -> usize {
        self.list
            .iter()
            .map(|breakpoint| breakpoint.locations)
            .sum()
    }

    /// Reports if a breakpoint is at the program counter: GDB then steps over it before
    /// it inserts the breakpoints.
    pub fn at_pc(&self) -> bool {
        self.list.iter().any(|breakpoint| breakpoint.at_pc)
    }

    /// Returns the number of the first breakpoint, the one that the target hits.
    pub fn first(&self) -> Option<u64> {
        self.list.first().map(|breakpoint| breakpoint.number)
    }

    /// Answers `-break-insert` with the words `words`.
    pub fn insert(&mut self, token: &str, words: &[String]) -> String {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();

        let (body, locations) = match words.as_slice() {
            ["--source", path, "--line", line] => match source(path, line) {
                Ok(body) => (body, 1),
                Err(message) => return super::error(token, &message),
            },
            [location] if location.starts_with('*') => (address(location), 1),
            ["main"] => (main("main"), 1),
            ["dup"] => (multiple(), 2),
            [name] => return super::error(token, &format!("Function \"{name}\" not defined.")),
            _ => return super::error(token, "fake-gdb: bad -break-insert arguments"),
        };

        self.last = self.last.saturating_add(1);
        self.list.push(Breakpoint {
            number: self.last,
            locations,
            at_pc: body.contains(r#"addr="0x08000100""#),
        });

        format!(
            r#"{token}^done,bkpt={{number="{}",type="breakpoint",disp="keep",enabled="y",{body}}}"#,
            self.last
        )
    }

    /// Answers `-break-delete` with the numbers `words`. The error text for an unknown
    /// number is not checked: neither observed nor read in the GDB source.
    pub fn delete(&mut self, token: &str, words: &[String]) -> String {
        for word in words {
            let number = word.parse::<u64>().ok();
            let Some(index) = self
                .list
                .iter()
                .position(|breakpoint| Some(breakpoint.number) == number)
            else {
                return super::error(token, &format!("No breakpoint number {word}."));
            };

            self.list.remove(index);
        }

        format!("{token}^done")
    }
}

/// Returns the body of a source breakpoint, or the error of GDB.
fn source(path: &str, line: &str) -> Result<String, String> {
    if !path.ends_with("main.c") {
        return Err(format!("No source file named {path}."));
    }

    let line: u64 = line.parse().map_err(|_| format!("malformed line {line}"))?;
    let line = line.max(FIRST_CODE_LINE);

    Ok(format!(
        r#"addr="0x08000100",func="main",file="main.c",fullname="/src/main.c",line="{line}",thread-groups=["i1"],times="0",original-location="-source {path} -line {line}""#
    ))
}

/// Returns the body of an address breakpoint (observed form without symbols).
fn address(location: &str) -> String {
    let address = location.trim_start_matches('*');

    format!(r#"addr="{address}",thread-groups=["i1"],times="0",original-location="{location}""#)
}

/// Returns the body of the breakpoint on the function `name`.
fn main(name: &str) -> String {
    format!(
        r#"addr="0x08000100",func="main",file="main.c",fullname="/src/main.c",line="10",thread-groups=["i1"],times="0",original-location="{name}""#
    )
}

/// Returns the body of the breakpoint on `dup`, which has two locations.
fn multiple() -> String {
    r#"addr="<MULTIPLE>",times="0",original-location="dup",locations=[{number="1.1",enabled="y",addr="0x08000104",func="dup()",file="main.c",fullname="/src/main.c",line="12",thread-groups=["i1"]},{number="1.2",enabled="y",addr="0x08000108",func="dup(int)",file="main.c",fullname="/src/main.c",line="14",thread-groups=["i1"]}]"#.to_owned()
}
