//! A test run on real hardware: flash an image, let it run, wait for its verdict on RTT.
//!
//! This example writes to the flash of the board. It does nothing without an image
//! path on the command line.
//!
//! # What you need
//!
//! - An STM32F3 Discovery board. Connect the USB port with the label `USB ST-LINK`. No
//!   other OpenOCD may use the ST-LINK.
//! - OpenOCD on `PATH`, or its path in the environment variable `OPENOCD`. OpenOCD
//!   must find the config script `board/stm32f3discovery.cfg`, which is part of it.
//! - A firmware image in ELF format for the STM32F303VC of the board. The firmware
//!   writes its verdict to RTT up-channel 0 (SEGGER RTT, for example with the crate
//!   `rtt-target`): one line with a marker when its tests passed. A line is complete only
//!   after a line end. Its RTT control block must be in the SRAM (`0x2000_0000`, 40 KiB).
//!
//! The test firmware of this repository (`firmware/stm32f3-test/`) writes the line
//! `f3-test: start` at its start, and that is the default marker. Build it with
//! `task firmware:build`.
//!
//! # How to run it
//!
//! ```sh
//! cargo run -p openocd --features process --example hil_stm32f3discovery -- \
//!     firmware/stm32f3-test/target/thumbv7em-none-eabihf/release/stm32f3-test
//! ```
//!
//! A second argument sets another marker, for example `"TEST OK"`. OpenOCD reads the
//! image, and its `program` command accepts no backslash and no brace in the path. Use
//! forward slashes.
//!
//! # What it does, step by step
//!
//! 1. It makes sure that the image path is given and that the file exists. If not,
//!    it stops with exit code 2 and starts nothing.
//! 2. It starts OpenOCD with `board/stm32f3discovery.cfg` on free ports and waits until
//!    the session is ready. Without the board, OpenOCD ends, and the example stops with
//!    exit code 1 and the last log lines.
//! 3. It writes the image to flash, verifies it, and lets the target run
//!    (`program <image> verify`, then `reset run`).
//! 4. It tells OpenOCD to search the SRAM for the RTT control block (`rtt setup`) and
//!    starts an RTT server of OpenOCD for up-channel 0 on a free port (`rtt server
//!    start`). It sends `rtt start` until OpenOCD lists the channels, at most 10 times:
//!    the firmware writes its control block only after its start.
//! 5. It reads the RTT server and waits up to 30 seconds for a line with the marker.
//! 6. It stops RTT and the server, halts the target, reads the first 8 bytes of flash
//!    (the initial stack pointer and the reset vector of the image) and lets the target
//!    run again.
//! 7. It stops OpenOCD. The exit code is 0 when the marker came, and 1 if not.
//!
//! Step 6 uses only the trait `TargetControl`. The other steps are specific to OpenOCD.
//!
//! Observed with the test firmware on an STM32F3 Discovery and OpenOCD 0.12.0: a run
//! takes 1.4 to 3.4 seconds, the write to flash included, and ends with
//! `PASS: f3-test: start`.

use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::num::NonZeroU16;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use async_io::Timer;
use async_net::{TcpListener, TcpStream};
use futures_lite::future::{self, block_on};
use futures_lite::io::AsyncReadExt;
use openocd::client::Client;
use openocd::control::TargetControl;
use openocd::control::harness::with_target;
use openocd::process::OpenOcd;

/// The config script of the board, as OpenOCD finds it in its script directory.
const BOARD: &str = "board/stm32f3discovery.cfg";

/// The marker that the firmware writes when the arguments give no other: the start line
/// of the test firmware of this repository.
const DEFAULT_MARKER: &str = "f3-test: start";

/// The time that the firmware has to write the marker after the start of RTT.
const MARKER_TIMEOUT: Duration = Duration::from_secs(30);

/// The SRAM of the STM32F303VC, where OpenOCD searches the RTT control block.
const SRAM: (u64, u32) = (0x2000_0000, 40 * 1024);

/// The largest number of `rtt start` commands.
const RTT_ATTEMPTS: u32 = 10;

/// The time between two `rtt start` commands.
const RTT_INTERVAL: Duration = Duration::from_millis(500);

/// The address of the vector table of an STM32F303 image: the start of the flash.
const VECTOR_TABLE: u64 = 0x0800_0000;

/// The exit code for arguments that are absent or wrong. Nothing was started.
const USAGE: u8 = 2;

/// An error of each kind that the test body can meet.
type TestError = Box<dyn Error + Send + Sync>;

/// Checks the arguments, runs the test and gives the verdict as the exit code.
fn main() -> ExitCode {
    let arguments: Vec<String> = env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();

    let Some(image) = arguments.first() else {
        eprintln!("usage: hil_stm32f3discovery <image.elf> [marker]");
        eprintln!("No image was given. Nothing was started and nothing was written.");
        return ExitCode::from(USAGE);
    };

    if !Path::new(image).is_file() {
        eprintln!("The image `{image}` is not a file. Nothing was started.");
        return ExitCode::from(USAGE);
    }

    let marker = arguments.get(1).map_or(DEFAULT_MARKER, String::as_str);

    block_on(run(image, marker))
}

/// Runs the test in its own session and prints the result.
async fn run(image: &str, marker: &str) -> ExitCode {
    let builder = OpenOcd::builder().config(BOARD);

    let outcome = with_target(&builder, async |target, session| {
        println!("Writing {image} to flash.");
        target.flash_and_run(image).await?;

        let port = free_port().await?;
        start_rtt(target.client(), port).await?;

        println!("Waiting for a line with `{marker}` on RTT channel 0.");
        let address = SocketAddr::new(session.tcl_address().ip(), port.get());
        let line = wait_for_rtt_marker(address, marker).await;

        target.client().rtt_server_stop(port).await?;
        target.client().rtt_stop().await?;
        target.halt().await?;
        let (stack_pointer, reset_vector) = vector_table(target).await?;
        target.resume().await?;
        println!("Initial stack pointer {stack_pointer:#010x}, reset vector {reset_vector:#010x}.");

        line
    })
    .await;

    match outcome {
        Ok(Ok(line)) => {
            println!("PASS: {line}");
            ExitCode::SUCCESS
        }
        Ok(Err(error)) => {
            eprintln!("FAIL: {error}");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("OpenOCD did not start or did not stop. Is the board connected?");
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Returns a free TCP port of this computer, for the RTT server of OpenOCD.
///
/// The port is free when the listener closes. OpenOCD binds it right after; another
/// process can take it in between.
///
/// # Errors
///
/// The I/O error when the operating system gives no port.
async fn free_port() -> Result<NonZeroU16, TestError> {
    let port = TcpListener::bind("127.0.0.1:0").await?.local_addr()?.port();

    NonZeroU16::new(port).ok_or_else(|| "no free TCP port".into())
}

/// Sets up RTT in the SRAM, starts a server for up-channel 0 on `port`, and sends `rtt
/// start` until OpenOCD has the control block.
///
/// # Errors
///
/// The error of a command, or a text when OpenOCD finds no control block.
async fn start_rtt(client: &mut Client<TcpStream>, port: NonZeroU16) -> Result<(), TestError> {
    client.rtt_setup(SRAM.0, SRAM.1, "SEGGER RTT").await?;
    client.rtt_server_start(port, 0).await?;

    for _ in 0..RTT_ATTEMPTS {
        client.rtt_start().await?;

        if client.rtt_channels().await.is_ok() {
            return Ok(());
        }

        Timer::after(RTT_INTERVAL).await;
    }

    Err("OpenOCD found no RTT control block in the SRAM".into())
}

/// Reads the RTT server at `address` until a complete line contains `marker`, and
/// returns that line.
///
/// # Errors
///
/// A text when [`MARKER_TIMEOUT`] ends or the server closes first, and the I/O error of
/// the connection.
async fn wait_for_rtt_marker(address: SocketAddr, marker: &str) -> Result<String, TestError> {
    let search = async {
        let mut stream = TcpStream::connect(address).await?;
        let mut text = String::new();
        let mut buffer = [0; 256];

        loop {
            let read = stream.read(&mut buffer).await?;
            let Some(data) = buffer.get(..read).filter(|data| !data.is_empty()) else {
                return Err::<String, TestError>("the RTT server closed".into());
            };
            text.push_str(&String::from_utf8_lossy(data));

            let complete = text.rsplit_once('\n').map_or("", |(lines, _)| lines);
            if let Some(line) = complete.lines().find(|line| line.contains(marker)) {
                return Ok(line.trim_end().to_owned());
            }
        }
    };
    let expiry = async {
        Timer::after(MARKER_TIMEOUT).await;
        Err("the marker did not come in time".into())
    };

    future::or(search, expiry).await
}

/// Reads the initial stack pointer and the reset vector of a Cortex-M image.
///
/// The function uses only the trait, thus it works with each backend. A Cortex-M
/// target is little-endian.
async fn vector_table<T: TargetControl>(target: &mut T) -> Result<(u32, u32), T::Error> {
    let mut stack_pointer = [0; 4];
    let mut reset_vector = [0; 4];

    target.read_memory(VECTOR_TABLE, &mut stack_pointer).await?;
    target
        .read_memory(VECTOR_TABLE.saturating_add(4), &mut reset_vector)
        .await?;

    Ok((
        u32::from_le_bytes(stack_pointer),
        u32::from_le_bytes(reset_vector),
    ))
}
