//! The scopes of the tools. A scope is a group of tools with the same risk.
//!
//! Only [`Scope::Inspect`] is on by default. Each other scope needs `--allow <SCOPE>` on
//! the command line. The server does not list a tool of a scope that is off, and it
//! refuses a call to such a tool as a call to an unknown tool.

use clap::ValueEnum;

/// A group of tools with the same risk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Scope {
    /// Read the state of OpenOCD and of the targets. Changes nothing. Always on
    Inspect,
    /// Halt, resume, step and reset targets
    Control,
    /// Write target memory and registers
    MemoryWrite,
    /// Erase flash and write an image to flash
    Flash,
    /// Run any Tcl command in OpenOCD. This includes all other scopes
    RawCommand,
}

impl Scope {
    /// Returns the name of the scope, as `--allow` takes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Inspect => "inspect",
            Self::Control => "control",
            Self::MemoryWrite => "memory-write",
            Self::Flash => "flash",
            Self::RawCommand => "raw-command",
        }
    }
}

/// The scopes that are on for the life of one server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scopes {
    /// The scopes that are on. Always contains [`Scope::Inspect`]. No duplicates.
    enabled: Vec<Scope>,
}

impl Scopes {
    /// Makes the set of [`Scope::Inspect`] and the scopes of `allowed`.
    #[must_use]
    pub fn new(allowed: &[Scope]) -> Self {
        let mut enabled = vec![Scope::Inspect];

        for scope in allowed {
            if !enabled.contains(scope) {
                enabled.push(*scope);
            }
        }

        Self { enabled }
    }

    /// Reports if `scope` is on.
    #[must_use]
    pub fn contains(&self, scope: Scope) -> bool {
        self.enabled.contains(&scope)
    }

    /// Returns the names of the scopes that are on, in the sequence of the command line.
    #[must_use]
    pub fn names(&self) -> Vec<&'static str> {
        self.enabled.iter().map(|scope| scope.name()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `inspect` is always on, and a scope is on only when it is allowed.
    #[test]
    fn only_inspect_is_on_by_default() {
        let default = Scopes::new(&[]);
        let flash = Scopes::new(&[Scope::Flash, Scope::Flash, Scope::Inspect]);

        assert!(default.contains(Scope::Inspect), "inspect is off");
        for scope in [
            Scope::Control,
            Scope::MemoryWrite,
            Scope::Flash,
            Scope::RawCommand,
        ] {
            assert!(!default.contains(scope), "{scope:?} is on by default");
        }

        assert!(flash.contains(Scope::Flash), "an allowed scope is off");
        assert!(
            !flash.contains(Scope::Control),
            "a scope is on without --allow"
        );
        assert_eq!(flash.names(), ["inspect", "flash"]);
    }

    /// The names are the values of `--allow`.
    #[test]
    fn names_are_the_values_of_clap() {
        for scope in Scope::value_variants() {
            let value = scope.to_possible_value().unwrap();

            assert_eq!(value.get_name(), scope.name());
        }
    }
}
