//! Tests against a real OpenOCD. Start OpenOCD with the dummy adapter first:
//!
//! ```sh
//! openocd -c "adapter driver dummy" -c "tcl_port 6666" -c "gdb_port disabled" -c "telnet_port disabled"
//! ```

use async_net::TcpStream;
use futures_lite::future::{block_on, poll_once};
use openocd::tcl::{Error, Notifications, TclClient};

/// Connects to the address in `OPENOCD_TCL_ADDR`, or to `127.0.0.1:6666`.
async fn connect() -> TcpStream {
    let address = std::env::var("OPENOCD_TCL_ADDR").unwrap_or_else(|_| "127.0.0.1:6666".to_owned());

    TcpStream::connect(&address)
        .await
        .expect("an OpenOCD instance must listen at OPENOCD_TCL_ADDR or at 127.0.0.1:6666")
}

/// Commands, command errors and special characters work with a real server.
#[test]
#[ignore = "needs a running OpenOCD"]
fn commands_round_trip() {
    block_on(async {
        let mut client = TclClient::new(connect().await);

        let version = client.execute("version").await.unwrap();
        assert!(version.starts_with("Open On-Chip Debugger"), "{version}");

        let error = client.execute("bogus_command").await.unwrap_err();
        assert!(
            matches!(&error, Error::Command { code: 1, error_code, .. } if error_code == "NONE"),
            "{error}"
        );

        // A miss of `ocd_find` has no error code on 0.12.0, and `OpenOCD -603` on upstream
        // master and the Espressif fork.
        let error = client.execute("ocd_find nosuch.cfg").await.unwrap_err();
        assert!(
            matches!(
                &error,
                Error::Command { code: 1, error_code, message }
                    if message.is_empty() && (error_code == "NONE" || error_code == "OpenOCD -603")
            ),
            "{error:?}"
        );

        let raw = client.execute_raw("bogus_command").await.unwrap();
        assert!(raw.contains("invalid command name"), "{raw}");

        assert_eq!(
            client.execute("set x {a b}; llength $x").await.unwrap(),
            "2"
        );
        assert_eq!(
            client
                .execute("expr {1 + [llength {a b c}]}")
                .await
                .unwrap(),
            "4"
        );
        assert_eq!(client.execute(r#"set y "back\\""#).await.unwrap(), "back\\");
        assert_eq!(client.execute("set z \"}\"").await.unwrap(), "}");
        assert_eq!(
            client.execute("set w \"two\nlines\"").await.unwrap(),
            "two\nlines"
        );
        assert_eq!(client.execute("return value").await.unwrap(), "value");
        assert_eq!(client.execute("set e {}").await.unwrap(), "");
    });
}

/// A real server accepts both subscriptions. A command connection that opens while the
/// subscriptions are active gets a normal reply.
///
/// The dummy adapter has no target, so this test cannot check that notifications arrive.
#[test]
#[ignore = "needs a running OpenOCD"]
fn subscriptions_are_accepted() {
    block_on(async {
        let events = Notifications::subscribe(connect().await).await.unwrap();
        let trace = Notifications::subscribe_trace(connect().await)
            .await
            .unwrap();

        let mut client = TclClient::new(connect().await);
        let version = client.execute("version").await.unwrap();
        assert!(version.starts_with("Open On-Chip Debugger"), "{version}");
        assert_eq!(client.execute("set x 1; set y 2").await.unwrap(), "2");

        drop((events, trace));
    });
}

/// The reply of a request that the caller dropped does not reach the subsequent request.
#[test]
#[ignore = "needs a running OpenOCD"]
fn dropped_request_is_resynchronised() {
    block_on(async {
        let mut client = TclClient::new(connect().await);

        let dropped = poll_once(client.execute("sleep 200; set a first")).await;
        assert!(
            dropped.is_none(),
            "the reply arrived before the sleep ended"
        );
        assert!(!client.is_poisoned());

        assert_eq!(client.execute("set b second").await.unwrap(), "second");
        assert_eq!(client.execute("set c third").await.unwrap(), "third");
        assert!(!client.is_poisoned());
    });
}
