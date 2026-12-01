//! Test firmware for the STM32F3 Discovery board (STM32F303VCT6).
//!
//! The hardware tests of `openocd-rs` flash this firmware and watch it. It does this:
//!
//! - It writes `f3-test: start` to RTT up-channel 0 and to ITM stimulus port 0.
//! - Each 500 ms, it adds one to a loop counter `N` and calls [`tick`], which returns
//!   `M = N * N` (wrapping). It writes the line `loop N value M` to RTT up-channel 0 and to
//!   ITM stimulus port 0, and it lights the next of the eight LEDs (PE8 to PE15).
//! - [`STATE`] is at the fixed address `0x2000_0000` (see `memory.x`). It holds the magic
//!   value [`MAGIC`], `N`, `M` and the LED number, as four little-endian `u32`.
//! - The 256 bytes at `0x2000_0100` are free for the tests. The firmware never uses them.
//!
//! The firmware runs on the reset clock: the internal 8 MHz RC oscillator. Thus HCLK and
//! the trace clock (`TRACECLKIN`) are 8 MHz.
//!
//! The firmware turns on the clock of GPIO port B: PB3 sends SWO only with it. It does not
//! change PB3, which is `TRACESWO` after a reset.
//!
//! The firmware does not set up the ITM. The debugger does that (in OpenOCD: `itm port 0
//! on` and `<tpiu> enable`). Without that setup, the ITM output is dropped. The firmware
//! waits at most [`FIFO_SPINS`] polls for the FIFO of the stimulus port, and then drops
//! the rest of the text: it never blocks without a debugger.
//!
//! The firmware uses no semihosting: a semihosting call stops the core when no debugger
//! is connected.
//!
//! Build it with `cargo build --release` in this directory. The ELF file is
//! `target/thumbv7em-none-eabihf/release/stm32f3-test`.

#![no_std]
#![no_main]

use core::fmt::{self, Write as _};
use core::hint::black_box;
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m::delay::Delay;
use cortex_m::peripheral::ITM;
use cortex_m_rt::entry;
use panic_halt as _;
use rtt_target::{ChannelMode, rprintln, rtt_init_print};

/// The value of [`State::magic`] while the firmware runs: `F3 7E 57 02` as a number. The
/// last byte counts the versions of the firmware: version 2 turns on the clock of port B
/// for SWO. The tests write the firmware again when the board runs another version.
pub const MAGIC: u32 = 0xF37E_5702;

/// The core clock after a reset: the internal RC oscillator, 8 MHz.
const HCLK: u32 = 8_000_000;

/// The time between two loop lines, in milliseconds.
const PERIOD_MS: u32 = 500;

/// The largest number of polls for the FIFO of ITM stimulus port 0, for each byte.
const FIFO_SPINS: u32 = 10_000;

/// `RCC_AHBENR`: the clock enable bits of the AHB peripherals (RM0316, section 9.4.6).
const RCC_AHBENR: *mut u32 = ptr::with_exposed_provenance_mut(0x4002_1014);

/// The bit `IOPEEN` of `RCC_AHBENR`: the clock of GPIO port E.
const IOPEEN: u32 = 1 << 21;

/// The bit `IOPBEN` of `RCC_AHBENR`: the clock of GPIO port B.
///
/// PB3 is the SWO pin (`TRACESWO`, alternate function 0, its mode after a reset). Without
/// the clock of port B, PB3 sends no SWO data, and each register of port B reads as one
/// stale value. Observed on an STM32F3 Discovery.
const IOPBEN: u32 = 1 << 18;

/// `GPIOE_MODER`: the mode of each pin of port E (RM0316, section 11.4.1).
const GPIOE_MODER: *mut u32 = ptr::with_exposed_provenance_mut(0x4800_1000);

/// `GPIOE_BSRR`: sets and resets pins of port E (RM0316, section 11.4.7).
const GPIOE_BSRR: *mut u32 = ptr::with_exposed_provenance_mut(0x4800_1018);

/// The state that the tests read, at a fixed address.
#[repr(C)]
pub struct State {
    /// [`MAGIC`] after the start of the firmware.
    pub magic: AtomicU32,
    /// The loop counter `N`.
    pub loops: AtomicU32,
    /// The value `M` of the last [`tick`].
    pub value: AtomicU32,
    /// The number of the LED that is on, 0 to 7 for PE8 to PE15.
    pub led: AtomicU32,
}

/// The state that the tests read. `memory.x` puts it at `0x2000_0000`.
#[unsafe(link_section = ".state")]
#[unsafe(no_mangle)]
pub static STATE: State = State {
    magic: AtomicU32::new(0),
    loops: AtomicU32::new(0),
    value: AtomicU32::new(0),
    led: AtomicU32::new(0),
};

/// Computes the value of loop `loops`, stores both in [`STATE`] and returns the value.
///
/// A breakpoint target for the debugger tests. The local `square` is visible in GDB.
#[inline(never)]
#[unsafe(no_mangle)]
pub extern "C" fn tick(loops: u32) -> u32 {
    let square = black_box(loops.wrapping_mul(loops));

    STATE.loops.store(loops, Ordering::Relaxed);
    STATE.value.store(square, Ordering::Relaxed);

    square
}

/// Text output to ITM stimulus port 0.
struct ItmPort<'a> {
    /// The ITM of the core.
    itm: &'a mut ITM,
}

impl ItmPort<'_> {
    /// Reports if the debugger enabled the ITM and stimulus port 0.
    fn enabled(&self) -> bool {
        let itm_enabled = self.itm.tcr.read() & 1 == 1;
        let port_enabled = self.itm.ter[0].read() & 1 == 1;

        itm_enabled && port_enabled
    }
}

impl fmt::Write for ItmPort<'_> {
    /// Writes the bytes of `text`. Drops the rest of the text when the ITM is off or its
    /// FIFO stays full.
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if !self.enabled() {
            return Ok(());
        }

        let Some(port) = self.itm.stim.first_mut() else {
            return Ok(());
        };

        for byte in text.bytes() {
            let mut spins = 0;

            while !port.is_fifo_ready() {
                spins += 1;

                if spins > FIFO_SPINS {
                    return Ok(());
                }
            }

            port.write_u8(byte);
        }

        Ok(())
    }
}

/// Turns on the clocks of ports B (for SWO on PB3) and E, and makes PE8 to PE15 outputs.
fn init_gpio() {
    // SAFETY: RCC_AHBENR is a valid register of the STM32F303. This firmware has one
    // thread and no interrupts, so nothing else writes it.
    let enabled = unsafe { ptr::read_volatile(RCC_AHBENR) };
    // SAFETY: as above.
    unsafe { ptr::write_volatile(RCC_AHBENR, enabled | IOPBEN | IOPEEN) };

    // SAFETY: GPIOE_MODER is valid once the clock of port E runs. Only this firmware
    // writes it.
    let modes = unsafe { ptr::read_volatile(GPIOE_MODER) };
    // Mode 01 (general purpose output) for the pins 8 to 15, the others stay.
    let modes = (modes & 0x0000_FFFF) | 0x5555_0000;
    // SAFETY: as above.
    unsafe { ptr::write_volatile(GPIOE_MODER, modes) };
}

/// Lights LED `led` (0 to 7 for PE8 to PE15) and turns the others off.
fn show_led(led: u32) {
    let on = 1_u32 << (8 + (led % 8));
    let off = (0xFF00 & !on) << 16;

    // SAFETY: GPIOE_BSRR is a valid register; a write sets and resets only pins of port E.
    unsafe { ptr::write_volatile(GPIOE_BSRR, on | off) };

    STATE.led.store(led % 8, Ordering::Relaxed);
}

/// Starts RTT, writes the start marker and then a loop line each [`PERIOD_MS`].
#[entry]
fn main() -> ! {
    STATE.loops.store(0, Ordering::Relaxed);
    STATE.value.store(0, Ordering::Relaxed);
    STATE.led.store(0, Ordering::Relaxed);
    STATE.magic.store(MAGIC, Ordering::Relaxed);

    rtt_init_print!(ChannelMode::NoBlockSkip, 1024);

    let Some(mut core) = cortex_m::Peripherals::take() else {
        panic!("the core peripherals are taken");
    };
    let mut delay = Delay::new(core.SYST, HCLK);
    let mut itm = ItmPort { itm: &mut core.ITM };

    init_gpio();

    rprintln!("f3-test: start");
    // The ITM output drops text and never fails.
    writeln!(itm, "f3-test: start").ok();

    let mut loops: u32 = 0;

    loop {
        loops = loops.wrapping_add(1);
        let value = tick(loops);

        show_led(loops);
        rprintln!("loop {} value {}", loops, value);
        writeln!(itm, "loop {loops} value {value}").ok();

        delay.delay_ms(PERIOD_MS);
    }
}
