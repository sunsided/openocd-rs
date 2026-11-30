//! Script names that a config script pulls in with `find`.

/// Returns the script names that `text` pulls in through `[find <name>]`.
///
/// A board script usually contains lines such as `source [find interface/stlink.cfg]`.
/// The result holds each name one time, in the order of the first appearance.
///
/// This is a hint from the text. It is not an evaluation of the script: the function does
/// not run Tcl and does not know which lines OpenOCD will execute. The rules are:
///
/// - The name can be bare, in braces (`[find {target/x.cfg}]`) or in double quotes
///   (`[find "target/x.cfg"]`). Whitespace around `find` and around the name is permitted.
/// - A name that contains `$` or `[` is left out. Only an evaluation can give its value.
/// - A line whose first non-blank character is `#` is a comment and is left out. A
///   comment after a command on the same line is not recognised.
/// - A `find` command that continues on the next line is not recognised.
///
/// # Examples
///
/// ```
/// let text = "source [find interface/stlink.cfg]\nsource [find target/stm32f3x.cfg]\n";
///
/// assert_eq!(
///     openocd::config::references(text),
///     ["interface/stlink.cfg", "target/stm32f3x.cfg"]
/// );
/// ```
#[must_use]
pub fn references(text: &str) -> Vec<String> {
    let mut names = Vec::new();

    for line in text.lines().filter(|line| !is_comment(line)) {
        collect_line(line, &mut names);
    }

    names
}

/// Returns `true` if the first non-blank character of `line` is `#`.
fn is_comment(line: &str) -> bool {
    line.trim_start().starts_with('#')
}

/// Adds the script names of all `[find <name>]` commands in `line` to `names`.
///
/// A name that `names` already holds is not added again.
fn collect_line(line: &str, names: &mut Vec<String>) {
    let mut rest = line;

    while let Some((_, after_bracket)) = rest.split_once('[') {
        rest = after_bracket;

        let Some(name) = find_argument(after_bracket) else {
            continue;
        };

        if !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    }
}

/// Returns the literal script name of a `find` command.
///
/// `after_bracket` is the text directly after the `[` that starts a Tcl command. The
/// result is `None` if the command is not `find` with one literal argument and a `]`.
fn find_argument(after_bracket: &str) -> Option<&str> {
    let after_find = after_bracket.trim_start().strip_prefix("find")?;
    let argument = after_find.trim_start();

    // Without whitespace after `find`, the command is a different word, such as `finder`.
    if argument.len() == after_find.len() {
        return None;
    }

    let (name, tail) = split_name(argument)?;
    let is_literal = !name.is_empty() && !name.contains(['$', '[']);

    (is_literal && tail.trim_start().starts_with(']')).then_some(name)
}

/// Splits `argument` into the first Tcl word, without its braces or quotes, and the rest.
///
/// Returns `None` if the word has no end on this line.
fn split_name(argument: &str) -> Option<(&str, &str)> {
    if let Some(braced) = argument.strip_prefix('{') {
        return braced.split_once('}');
    }

    if let Some(quoted) = argument.strip_prefix('"') {
        return quoted.split_once('"');
    }

    let end = argument.find(|character: char| character.is_whitespace() || character == ']')?;

    argument.split_at_checked(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names come back in the order of the text.
    #[test]
    fn bare_names_in_order() {
        let text = "source [find interface/stlink.cfg]\n\ntransport select hla_swd\n\
                    source [find target/stm32f3x.cfg]\n";

        assert_eq!(
            references(text),
            ["interface/stlink.cfg", "target/stm32f3x.cfg"]
        );
    }

    /// Braces, double quotes and additional whitespace are accepted.
    #[test]
    fn quoting_forms() {
        let text = "source [find {target/a.cfg}]\nsource [find \"target/b.cfg\"]\n\
                    source [ find\ttarget/c.cfg ]\nsource [find { target/d.cfg }]\n";

        assert_eq!(
            references(text),
            [
                "target/a.cfg",
                "target/b.cfg",
                "target/c.cfg",
                " target/d.cfg "
            ]
        );
    }

    /// A comment line gives no name, also when it is indented.
    #[test]
    fn comments_are_skipped() {
        let text = "# source [find target/a.cfg]\n  \t# source [find target/b.cfg]\n\
                    source [find target/c.cfg]\n";

        assert_eq!(references(text), ["target/c.cfg"]);
    }

    /// A name with a variable or a nested command is left out in each quoting form.
    #[test]
    fn names_that_need_evaluation_are_skipped() {
        let text = "source [find board/$name.cfg]\nsource [find \"target/${chip}.cfg\"]\n\
                    source [find [board_name].cfg]\nsource [find {target/$x.cfg}]\n\
                    source [find target/ok.cfg]\n";

        assert_eq!(references(text), ["target/ok.cfg"]);
    }

    /// A name that appears two times is in the result one time, at its first position.
    #[test]
    fn duplicates_are_removed() {
        let text = "source [find target/a.cfg]\nsource [find target/b.cfg]\n\
                    source [find target/a.cfg]\n";

        assert_eq!(references(text), ["target/a.cfg", "target/b.cfg"]);
    }

    /// One line can hold more than one command, also inside another command.
    #[test]
    fn more_than_one_command_in_a_line() {
        let text = "if {[catch {source [find target/a.cfg]}]} {source [find target/b.cfg]}\n";

        assert_eq!(references(text), ["target/a.cfg", "target/b.cfg"]);
    }

    /// Text that only looks like a `find` command gives no name.
    #[test]
    fn malformed_commands_are_skipped() {
        let text = "[finder target/a.cfg]\n[find]\n[find target/b.cfg\n[find {target/c.cfg]\n\
                    [find a.cfg b.cfg]\n[find {}]\n[find";

        assert!(references(text).is_empty(), "no command is complete");
    }
}
