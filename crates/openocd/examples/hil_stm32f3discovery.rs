//! A test run on real hardware: flash an image, let it run, wait for its verdict.
//!
//! This example writes to the flash of the board. It does nothing without an image
//! path on the command line.
//!
//! # What you need
//!
//! - An STM32F3 Discovery board. Connect the USB port with the label `USB ST-LINK`.
//! - OpenOCD on `PATH`, or its path in the environment variable `OPENOCD`. OpenOCD
//!   must find the config script `board/stm32f3discovery.cfg`, which is part of it.
//! - A firmware image in ELF format for the STM32F303VC of the board. The firmware
//!   must write one line with a marker through semihosting when its tests passed. A
//!   line is complete only after a line end. The default marker is `TEST OK`.
//!
//! # How to run it
//!
//! ```sh
//! cargo run -p openocd --features process --example hil_stm32f3discovery -- \
//!     path/to/firmware.elf "TEST OK"
//! ```
//!
//! The second argument is the marker and is optional. OpenOCD reads the image, and
//! its `program` command accepts no backslash and no brace in the path. Use forward
//! slashes.
//!
//! # What it does, step by step
//!
//! 1. It makes sure that the image path is given and that the file exists. If not,
//!    it stops with exit code 2 and starts nothing.
//! 2. It starts OpenOCD with `board/stm32f3discovery.cfg` and waits until the session
//!    is ready. Without the board, OpenOCD ends, and the example stops with exit
//!    code 1 and the last log lines.
//! 3. It resets the target and halts it (`reset halt`).
//! 4. It turns semihosting on (`arm semihosting enable`). OpenOCD then prints the
//!    semihosting output of the firmware, and the session reads it with the log.
//! 5. It writes the image to flash, verifies it, and lets the target run
//!    (`program <image> verify`, then `reset run`).
//! 6. It waits up to 30 seconds for a line with the marker.
//! 7. It halts the target and reads the first 8 bytes of flash: the initial stack
//!    pointer and the reset vector of the image.
//! 8. It stops OpenOCD. The exit code is 0 when the marker came, and 1 if not.
//!
//! Steps 3, 6 and 7 use only the trait `TargetControl` and the session. Steps 4 and 5
//! are specific to OpenOCD.
//!
//! This example was compiled, and its checks of the arguments were run. It was not
//! run with a board. Step 4 is from the documentation of OpenOCD and was not observed:
//! if OpenOCD does not write semihosting output to its log without a delay, step 6
//! ends at its time limit.

use std::env;
use std::error::Error;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use futures_lite::future::block_on;
use openocd::control::TargetControl;
use openocd::control::harness::{wait_for_log_marker, with_target};
use openocd::process::{LogLine, OpenOcd};

/// The config script of the board, as OpenOCD finds it in its script directory.
const BOARD: &str = "board/stm32f3discovery.cfg";

/// The marker that the firmware writes when the arguments give no other.
const DEFAULT_MARKER: &str = "TEST OK";

/// The time that the firmware has to write the marker after the reset.
const MARKER_TIMEOUT: Duration = Duration::from_secs(30);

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
        target.reset_halt().await?;
        target
            .client()
            .tcl()
            .execute("arm semihosting enable")
            .await?;

        println!("Writing {image} to flash.");
        target.flash_and_run(image).await?;

        println!("Waiting for a line with `{marker}`.");
        let line = wait_for_log_marker(session, marker, MARKER_TIMEOUT).await?;

        target.halt().await?;
        let (stack_pointer, reset_vector) = vector_table(target).await?;
        println!("Initial stack pointer {stack_pointer:#010x}, reset vector {reset_vector:#010x}.");

        Ok::<LogLine, TestError>(line)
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
