//! Helpers for the unit tests of the typed client.

use std::future::Future;

use super::{Capabilities, Client};
use crate::tcl::TclClient;
use crate::tcl::script::ScriptedStream;

/// The byte that ends each frame.
const TERMINATOR: u8 = 0x1a;

/// Makes a client that gets `replies` in order, one for each request.
///
/// A reply is the text that OpenOCD sends for a wrapped command: the return code, one
/// space and the result text, for example `"0 t.cpu"`. The helper adds the terminator.
///
/// With `capabilities`, the client does not probe. With `None`, the first method that
/// needs a capability sends the probe, and `replies` must have the reply for it.
pub(crate) fn scripted(
    capabilities: impl Into<Option<Capabilities>>,
    replies: &[&str],
) -> Client<ScriptedStream> {
    let mut stream = ScriptedStream::default();

    for reply in replies {
        let mut frame = reply.as_bytes().to_vec();
        frame.push(TERMINATOR);
        stream.push_data(&frame);
    }

    let mut client = Client::new(TclClient::new(stream));
    client.capabilities = capabilities.into();

    client
}

/// A capability set in which each command is present.
pub(crate) fn all() -> Capabilities {
    Capabilities {
        read_memory: true,
        write_memory: true,
        get_reg: true,
        set_reg: true,
        rtt_setup: true,
        rtt_server: true,
        flash_write_image: true,
        services: true,
    }
}

/// A capability set in which each command is absent.
pub(crate) fn none() -> Capabilities {
    Capabilities {
        read_memory: false,
        write_memory: false,
        get_reg: false,
        set_reg: false,
        rtt_setup: false,
        rtt_server: false,
        flash_write_image: false,
        services: false,
    }
}

/// The capability probe command, written out.
///
/// The tests compare the wire bytes with this text and not with the output of the code
/// that builds the command.
pub(crate) const PROBE: &str = "list [exists -command {read_memory}] \
                                [exists -command {write_memory}] [exists -command {get_reg}] \
                                [exists -command {set_reg}] [exists -command {rtt setup}] \
                                [exists -command {rtt server start}] \
                                [exists -command {flash write_image}] \
                                [exists -command {services}]";

/// Builds the request bytes for `command`, as `TclClient::execute` must send them.
///
/// This function repeats the format of `tcl/wrap.rs` on purpose. Thus a test compares the
/// bytes on the wire with text that does not come from the code under test.
pub(crate) fn request(command: &str) -> Vec<u8> {
    let mut escaped = String::new();

    for character in command.chars() {
        if matches!(character, '\\' | '"' | '$' | '[' | ']' | '{' | '}') {
            escaped.push('\\');
        }

        escaped.push(character);
    }

    let mut request = format!(
        "set ::errorCode NONE; set ::openocd_rs_rc [catch \"{escaped}\" ::openocd_rs_out]; \
         if {{$::openocd_rs_rc == 0 || $::openocd_rs_rc == 2}} \
         {{set ::openocd_rs_out \"$::openocd_rs_rc $::openocd_rs_out\"}} \
         else {{set ::openocd_rs_out \"$::openocd_rs_rc [list $::errorCode] $::openocd_rs_out\"}}"
    )
    .into_bytes();
    request.push(TERMINATOR);

    request
}

/// Asserts that the client sent exactly `commands`, in order and each wrapped one time.
pub(crate) fn assert_sent(client: Client<ScriptedStream>, commands: &[&str]) {
    let expected: Vec<u8> = commands
        .iter()
        .flat_map(|command| request(command))
        .collect();
    let written = client.into_inner().into_inner().written;

    assert_eq!(
        String::from_utf8_lossy(&written),
        String::from_utf8_lossy(&expected),
        "the bytes on the wire are not the expected requests"
    );
}

/// Runs a future to its end on the current thread.
pub(crate) fn block_on<T>(future: impl Future<Output = T>) -> T {
    futures_lite::future::block_on(future)
}
