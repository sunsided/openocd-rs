//! The terminal UI `ocdctl tui`, in its test mode: `--keys` takes the keys from a text,
//! draws on a screen in memory and prints the last screen. No terminal is necessary.

use super::server::{Script, Server};
use super::tool::{accepts, command, finish, ocdctl, wait_until, with_fake};

/// The script of an instance with one running target.
fn one_target() -> Script {
    Script::new()
        .reply("target current", "samd21.cpu")
        .reply("target names", "samd21.cpu")
        .reply(r#""samd21.cpu" curstate"#, "running")
}

/// The UI attaches, shows the target with its state and ends after the last key.
#[test]
fn ui_attaches_and_quits() {
    let server = Server::start(one_target());

    let run = ocdctl(&["--attach", &server.address(), "tui", "--keys", ""]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("attached to"), "{}", run.stdout);
    assert!(run.stdout.contains("samd21.cpu"), "{}", run.stdout);
    assert!(run.stdout.contains("running"), "{}", run.stdout);
    assert!(run.stdout.contains("USB adapters"), "{}", run.stdout);
    assert!(
        server.requests().contains(&"target names".to_owned()),
        "{:?}",
        server.requests()
    );
}

/// `h` halts the selected target.
#[test]
fn halt_key_halts_the_target() {
    let server = Server::start(
        one_target()
            .reply(r#"targets "samd21.cpu""#, "")
            .reply("halt 5000", ""),
    );

    let run = ocdctl(&["--attach", &server.address(), "tui", "--keys", "h"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("samd21.cpu halted"), "{}", run.stdout);
    assert!(
        server.requests().contains(&"halt 5000".to_owned()),
        "{:?}",
        server.requests()
    );
}

/// Flash writes only after the answer yes.
#[test]
fn flash_needs_a_yes() {
    let server = Server::start(one_target().reply(r#"program "fw.elf" verify reset"#, ""));
    let address = server.address();
    let written = |server: &Server| {
        server
            .requests()
            .iter()
            .any(|request| request.starts_with("program"))
    };

    let refused = ocdctl(&["--attach", &address, "tui", "--keys", "ffw.elf\nn"]);
    assert_eq!(refused.code, 0, "{}", refused.stderr);
    assert!(!written(&server), "{:?}", server.requests());
    assert!(refused.stdout.contains("cancelled"), "{}", refused.stdout);

    let accepted = ocdctl(&["--attach", &address, "tui", "--keys", "ffw.elf\ny"]);
    assert_eq!(accepted.code, 0, "{}", accepted.stderr);
    assert!(written(&server), "{:?}", server.requests());
}

/// An instance that is not there is an error in the UI, not the end of the UI.
#[test]
fn missing_instance_is_shown() {
    let run = ocdctl(&["--attach", "127.0.0.1:1", "tui", "--keys", ""]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("error:"), "{}", run.stdout);
    assert!(run.stdout.contains("no instance"), "{}", run.stdout);
}

/// The UI stops the session that it started when it ends.
#[test]
fn session_stops_at_the_end() {
    let run = finish(with_fake().args(["-c", "init", "tui", "--keys", ""]));

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("session started by ocdctl"),
        "{}",
        run.stdout
    );

    let (_, rest) = run
        .stdout
        .split_once("Tcl port 127.0.0.1:")
        .expect(&run.stdout);
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let port: u16 = digits.parse().expect(&digits);

    wait_until("the stand-in is gone", || !accepts(port));
}

/// Without a terminal and without the test mode, the UI does not start.
#[test]
fn no_terminal_is_a_usage_error() {
    let run = finish(command().args(["--attach", "127.0.0.1:1", "tui"]));

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("needs a terminal"), "{}", run.stderr);
}

/// `p` reads the registers of a register path from the SVD file and decodes the fields.
#[cfg(feature = "svd")]
#[test]
fn peripheral_key_reads_a_register() {
    let svd = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../openocd/src/svd/fixtures/small.svd"
    );
    let server = Server::start(one_target().reply("read_memory 0x40000000 16 1", "0x3"));

    let run = ocdctl(&[
        "--attach",
        &server.address(),
        "tui",
        "--svd",
        svd,
        "--keys",
        "pUART0.CTRL\n",
    ]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("UART0.CTRL @ 0x40000000"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("= 0x3"), "{}", run.stdout);
    assert!(run.stdout.contains("UART0.CTRL read"), "{}", run.stdout);
}
