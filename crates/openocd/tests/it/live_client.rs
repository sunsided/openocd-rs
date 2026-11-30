//! Tests of the typed client against a real OpenOCD. Start OpenOCD with the dummy adapter
//! and without a target first:
//!
//! ```sh
//! openocd -c "adapter driver dummy" -c "tcl_port 6666" -c "gdb_port disabled" -c "telnet_port disabled"
//! ```
//!
//! The tests use only commands that work without a target. They make loose assertions,
//! because another version of OpenOCD can have other adapter drivers and commands.

use async_net::TcpStream;
use futures_lite::future::block_on;
use openocd::client::{Client, Error};
use openocd::tcl::TclClient;

/// Connects a typed client to the address in `OPENOCD_TCL_ADDR`, or to `127.0.0.1:6666`.
async fn connect() -> Client<TcpStream> {
    let address = std::env::var("OPENOCD_TCL_ADDR").unwrap_or_else(|_| "127.0.0.1:6666".to_owned());
    let stream = TcpStream::connect(&address)
        .await
        .expect("an OpenOCD instance must listen at OPENOCD_TCL_ADDR or at 127.0.0.1:6666");

    Client::new(TclClient::new(stream))
}

/// The version line has the product name.
#[test]
#[ignore = "needs a running OpenOCD"]
fn version_line() {
    block_on(async {
        let mut client = connect().await;

        let version = client.version().await.unwrap();
        assert!(version.starts_with("Open On-Chip Debugger"), "{version}");
    });
}

/// The probe gets a reply with the expected shape, and the result is stored.
#[test]
#[ignore = "needs a running OpenOCD"]
fn capabilities_probe() {
    block_on(async {
        let mut client = connect().await;

        let first = client.capabilities().await.unwrap();
        let second = client.probe_capabilities().await.unwrap();
        assert_eq!(first, second);

        // Without a target, OpenOCD does not register the target commands.
        assert!(!first.read_memory, "{first:?}");
        assert!(!first.get_reg, "{first:?}");
        // Each variant has the RTT server. Its name has spaces, which jimtcl 0.84 hides
        // from `info commands`.
        assert!(first.rtt_server, "{first:?}");

        if first.services {
            let services = client.services().await.unwrap();
            assert!(
                services.iter().any(|service| service.name == "tcl"),
                "{services:?}"
            );
        }
    });
}

/// The adapter and transport commands give the dummy adapter and lists that contain it.
#[test]
#[ignore = "needs a running OpenOCD"]
fn adapter_and_transport_discovery() {
    block_on(async {
        let mut client = connect().await;

        assert_eq!(client.adapter_name().await.unwrap(), "dummy");

        let drivers = client.adapter_drivers().await.unwrap();
        assert!(drivers.iter().any(|name| name == "dummy"), "{drivers:?}");

        let transports = client.transports().await.unwrap();
        let active = client.transport().await.unwrap();
        assert!(transports.contains(&active), "{active} in {transports:?}");
    });
}

/// Without a target and without a flash bank, the lists are empty.
#[test]
#[ignore = "needs a running OpenOCD"]
fn empty_target_and_flash_lists() {
    block_on(async {
        let mut client = connect().await;

        assert_eq!(client.target_names().await.unwrap(), Vec::<String>::new());
        assert_eq!(client.current_target().await.unwrap(), None);
        assert_eq!(client.flash_banks().await.unwrap(), Vec::new());
    });
}

/// OpenOCD finds a config script that each installation has, and reports a miss.
///
/// The miss has the return code `1` on 0.12.0, and the code `-603` in `errorCode` on
/// upstream master and the Espressif fork.
#[test]
#[ignore = "needs a running OpenOCD"]
fn find_script() {
    block_on(async {
        let mut client = connect().await;

        let path = client.find_script("interface/dummy.cfg").await.unwrap();
        assert!(path.ends_with("interface/dummy.cfg"), "{path}");

        let miss = client.find_script("no such [file]; $x.cfg").await;
        assert!(
            matches!(miss, Err(Error::NoDetail { code: 1 | -603 })),
            "{miss:?}"
        );
    });
}

/// Methods that need an absent command give the typed error and send no command.
#[test]
#[ignore = "needs a running OpenOCD"]
fn absent_commands_are_unsupported() {
    block_on(async {
        let mut client = connect().await;

        let registers = client.read_registers(&["pc"], false).await;
        assert!(
            matches!(registers, Err(Error::Unsupported { command: "get_reg" })),
            "{registers:?}"
        );
    });
}

/// A target name with Tcl syntax in it reaches OpenOCD as one word: OpenOCD reports it
/// as the name of an unknown command, and no part of it runs.
#[test]
#[ignore = "needs a running OpenOCD"]
fn hostile_target_names_are_one_word() {
    block_on(async {
        let mut client = connect().await;

        for name in [
            "no such target",
            "x; shutdown",
            "[shutdown]",
            "$::env(HOME)",
            "{open",
            "close}",
            "\"quoted\"",
            "back\\slash\\",
            "line\nfeed",
            "non-ASCII é 日本",
        ] {
            let result = client.target_state(name).await;

            assert!(
                matches!(
                    &result,
                    Err(Error::UnknownCommand { message })
                        if *message == format!("invalid command name \"{name}\"")
                ),
                "{name:?}: {result:?}"
            );
        }

        // OpenOCD still runs: no name was able to send `shutdown`.
        let version = client.version().await.unwrap();
        assert!(version.starts_with("Open On-Chip Debugger"), "{version}");
    });
}
