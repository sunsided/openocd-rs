//! The flash commands against the scripted server.
//!
//! No test writes to a real target. The tests check the exact `program` command that
//! arrives. The image paths have no directory, so that they are the same on each platform.

use serde_json::json;

use super::server::{NO_CAPABILITIES, PROBE_START, Script, Server};
use super::tool::ocdctl;

/// Returns the commands that arrived after the capability probe.
fn after_probe(server: &Server) -> Vec<String> {
    let requests = server.requests();
    let (probe, rest) = requests.split_first().unwrap();

    assert!(probe.starts_with(PROBE_START), "{probe}");

    rest.to_vec()
}

/// `flash <IMAGE>` sends `program` with the path, reports the step and the result.
#[test]
fn flash_writes_the_image() {
    let server = Server::start(Script::new().reply(r#"program "fw.elf""#, ""));

    let run = ocdctl(&["--attach", &server.address(), "flash", "fw.elf"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "fw.elf: written\n");
    assert!(
        run.stderr.contains("erases the sectors of fw.elf"),
        "{}",
        run.stderr
    );
    assert_eq!(after_probe(&server), [r#"program "fw.elf""#]);
}

/// The options go into the `program` command, and the JSON result names them.
#[test]
fn flash_options_reach_openocd() {
    let command = r#"program "fw.bin" 0x8000000 verify reset"#;
    let server = Server::start(Script::new().reply(command, ""));

    let run = ocdctl(&[
        "--attach",
        &server.address(),
        "--json",
        "flash",
        "fw.bin",
        "--address",
        "0x08000000",
        "--verify",
        "--reset",
    ]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    assert_eq!(
        run.json(),
        json!({
            "image": "fw.bin",
            "address": 134_217_728,
            "verified": true,
            "reset": true
        })
    );
    assert_eq!(after_probe(&server), [command]);
}

/// A failed write gives the exit code 4 and the text of OpenOCD.
#[test]
fn failed_write_has_code_4() {
    let script = Script::new().failure(r#"program "fw.elf""#, 1, "** Programming Failed **");
    let server = Server::start(script);

    let run = ocdctl(&["--attach", &server.address(), "flash", "fw.elf"]);

    assert_eq!(run.code, 4, "{}", run.stderr);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(
        run.stderr.contains("** Programming Failed **"),
        "{}",
        run.stderr
    );
}

/// An OpenOCD without a flash bank gives the exit code 6, and no `program` is sent.
#[test]
fn no_flash_bank_has_code_6() {
    let script = Script::new()
        .capabilities(NO_CAPABILITIES)
        .reply(r#"program "fw.elf""#, "");
    let server = Server::start(script);

    let run = ocdctl(&["--attach", &server.address(), "--json", "flash", "fw.elf"]);

    assert_eq!(run.code, 6, "{}", run.stderr);
    assert_eq!(run.error()["kind"], "unsupported");
    assert!(after_probe(&server).is_empty(), "{:?}", server.requests());
}

/// A path that `program` cannot take is a usage error, and nothing is sent.
#[test]
fn refused_path_sends_nothing() {
    let server = Server::start(Script::new());

    let run = ocdctl(&["--attach", &server.address(), "flash", "dir\\fw.elf"]);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(server.requests().is_empty(), "{:?}", server.requests());
}

/// `flash` without an image and options of the write with `banks` are usage errors.
#[test]
fn flash_usage_errors() {
    for arguments in [
        &["flash"][..],
        &["flash", "--verify"],
        &["flash", "--verify", "banks"],
        &["flash", "fw.elf", "--address", "top"],
    ] {
        let run = ocdctl(arguments);

        assert_eq!(run.code, 2, "{arguments:?}: {}", run.stderr);
    }
}

/// `flash banks` lists the banks as a table and as JSON, and does not write.
#[test]
fn banks_are_listed() {
    let entry = "{name stm32f1x.flash driver stm32f1x base 134217728 size 65536 \
                 bus_width 0 chip_width 0 target stm32f1x.cpu}";
    let server = Server::start(Script::new().reply("flash list", entry));
    let address = server.address();

    let text = ocdctl(&["--attach", &address, "flash", "banks"]);
    let json = ocdctl(&["--attach", &address, "flash", "banks", "--json"]);

    assert_eq!(text.code, 0, "{}", text.stderr);
    assert_eq!(
        text.stdout,
        "BANK  NAME            DRIVER    BASE        SIZE   TARGET\n\
         0     stm32f1x.flash  stm32f1x  0x08000000  65536  stm32f1x.cpu\n"
    );
    assert_eq!(
        json.json(),
        json!({
            "banks": [{
                "name": "stm32f1x.flash",
                "driver": "stm32f1x",
                "base": 134_217_728,
                "size": 65536,
                "bus_width": 0,
                "chip_width": 0,
                "target": "stm32f1x.cpu"
            }]
        })
    );
    assert_eq!(server.requests(), ["flash list", "flash list"]);
}

/// An OpenOCD without flash banks gives an empty list.
#[test]
fn no_banks_is_an_empty_list() {
    let server = Server::start(Script::new().reply("flash list", ""));
    let address = server.address();

    let text = ocdctl(&["--attach", &address, "flash", "banks"]);
    let json = ocdctl(&["--attach", &address, "--json", "flash", "banks"]);

    assert_eq!(text.stdout, "no flash banks\n");
    assert_eq!(json.json(), json!({ "banks": [] }));
}
