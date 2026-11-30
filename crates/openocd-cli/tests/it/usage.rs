//! The help texts, the usage errors and their exit codes. These tests need no OpenOCD.

use super::tool::ocdctl;

/// The largest number of command levels, as a guard against a loop in the help parser.
const MAX_LEVELS: usize = 4;

/// Returns the command names in the `Commands:` section of a help text, without `help`.
fn commands_in(help: &str) -> Vec<String> {
    help.lines()
        .skip_while(|line| *line != "Commands:")
        .skip(1)
        .take_while(|line| !line.trim().is_empty())
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
        .map(str::to_owned)
        .collect()
}

/// Checks the help of the command at `path` and of each command below it.
fn check_help(path: &[String], seen: &mut Vec<String>) {
    assert!(path.len() <= MAX_LEVELS, "too many levels: {path:?}");

    let mut arguments: Vec<&str> = path.iter().map(String::as_str).collect();
    arguments.push("--help");
    let run = ocdctl(&arguments);

    assert_eq!(run.code, 0, "{path:?}: {}", run.stderr);
    assert!(
        run.stdout.contains("Usage: ocdctl"),
        "{path:?}: {}",
        run.stdout
    );
    assert!(run.stderr.is_empty(), "{path:?}: {}", run.stderr);
    seen.push(path.join(" "));

    for name in commands_in(&run.stdout) {
        let mut below = path.to_vec();
        below.push(name);
        check_help(&below, seen);
    }
}

/// `--help` works for the tool and for each command at each level.
#[test]
fn help_renders_for_each_command() {
    let mut seen = Vec::new();

    check_help(&[], &mut seen);

    assert!(seen.contains(&"rpc".to_owned()), "{seen:?}");
}

/// The help of the tool has the exit code table.
#[test]
fn help_has_the_exit_codes() {
    let run = ocdctl(&["--help"]);

    assert!(run.stdout.contains("Exit codes:"), "{}", run.stdout);
    assert!(run.stdout.contains("130  interrupted"), "{}", run.stdout);
}

/// `--version` prints the name of the binary and the version of the package.
#[test]
fn version_is_printed() {
    let run = ocdctl(&["--version"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout.trim(),
        format!("ocdctl {}", env!("CARGO_PKG_VERSION"))
    );
}

/// A command line that clap refuses gives the exit code 2 and a text on the standard error.
#[test]
fn usage_errors_have_code_2() {
    for arguments in [
        &[][..],
        &["no-such-command"],
        &["rpc"],
        &["rpc", "version", "--no-such-option"],
        &["--timeout", "0", "rpc", "version"],
        &["rpc", "version", "-c", "after the command"],
    ] {
        let run = ocdctl(arguments);

        assert_eq!(run.code, 2, "{arguments:?}: {}", run.stderr);
        assert!(run.stdout.is_empty(), "{arguments:?}: {}", run.stdout);
        assert!(!run.stderr.is_empty(), "{arguments:?}");
    }
}

/// `--attach` together with `-f` or `-c` is a usage error, in text and in JSON.
#[test]
fn attach_and_spawn_options_conflict() {
    let text = ocdctl(&["--attach", "127.0.0.1:1", "-c", "init", "rpc", "version"]);
    let json = ocdctl(&[
        "--json",
        "--attach",
        "127.0.0.1:1",
        "-f",
        "a.cfg",
        "rpc",
        "x",
    ]);

    assert_eq!(text.code, 2, "{}", text.stderr);
    assert!(
        text.stderr.starts_with("error: --attach"),
        "{}",
        text.stderr
    );
    assert_eq!(json.code, 2, "{}", json.stderr);
    assert_eq!(json.error()["kind"], "usage");
    assert_eq!(json.error()["exit_code"], 2);
}

/// `completions` prints a script for each shell, and the script knows the commands.
#[test]
fn completions_are_printed() {
    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        let run = ocdctl(&["completions", shell]);

        assert_eq!(run.code, 0, "{shell}: {}", run.stderr);
        assert!(run.stdout.contains("ocdctl"), "{shell}: {}", run.stdout);
        assert!(run.stdout.contains("transports"), "{shell}: {}", run.stdout);
    }

    assert_eq!(ocdctl(&["completions", "no-shell"]).code, 2);
}
