//! A test of the probe-rs backend on an STM32F3 Discovery board (feature `probe-rs`).
//!
//! The test needs the board. Connect the USB port with the label `USB ST-LINK`, and
//! connect no other adapter: the backend opens the first adapter that it finds. On
//! Linux, the user needs access to the ST-Link USB device (a udev rule).
//!
//! Its name starts with `hardware_`, and the live job of the CI skips such tests. Run it
//! like this:
//!
//! ```sh
//! cargo test -p openocd --features probe-rs,probe-rs/builtin-targets --test it -- \
//!     --ignored --exact probe_rs::hardware_stm32f3discovery_reads_and_resets
//! ```
//!
//! The feature `probe-rs/builtin-targets` gives probe-rs its chip list. Without it, the
//! test fails with `ChipNotFound`.
//!
//! The test does not write memory or flash. It resets the core and halts it, reads the
//! first 8 bytes of flash (the initial stack pointer and the reset vector) and the device
//! ID, and lets the core run again. It checks only the device ID, because the flash can
//! hold each firmware or none. It prints the 8 bytes of flash.

use futures_lite::future::block_on;
use openocd::control::{ProbeRsTarget, TargetControl};

/// The chip of the STM32F3 Discovery board, as probe-rs names it.
const CHIP: &str = "STM32F303VCTx";

/// The address of the vector table in the flash of the STM32F303VC.
const FLASH: u64 = 0x0800_0000;

/// The address of the debug MCU ID register (`DBGMCU_IDCODE`) of the STM32F3.
const DBGMCU_IDCODE: u64 = 0xE004_2000;

/// The device ID of the STM32F303xB/C in bits 0 to 11 of `DBGMCU_IDCODE`.
const DEVICE_ID: u32 = 0x422;

/// Halts the core after a reset, reads the first 8 bytes of flash and the device ID, and
/// lets the core run.
#[test]
#[ignore = "needs an STM32F3 Discovery board"]
fn hardware_stm32f3discovery_reads_and_resets() {
    let mut target = ProbeRsTarget::open(CHIP).unwrap();
    let mut vectors = [0_u8; 8];
    let mut idcode = [0; 4];

    block_on(target.reset_halt()).unwrap();
    block_on(target.read_memory(FLASH, &mut vectors)).unwrap();
    block_on(target.read_memory(DBGMCU_IDCODE, &mut idcode)).unwrap();
    block_on(target.resume()).unwrap();

    eprintln!("vector table: {vectors:02x?}");
    assert_eq!(
        u32::from_le_bytes(idcode) & 0xfff,
        DEVICE_ID,
        "the chip is not an STM32F303xB/C"
    );
}
