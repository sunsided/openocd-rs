//! Tests on an STM32F3 Discovery board through an OpenOCD that each test starts itself
//! (feature `process`).
//!
//! The tests need the board, OpenOCD, and the test firmware of `firmware/stm32f3-test/`.
//! Build the firmware first (`task firmware:build`). The tests take the ELF file from the
//! environment variable `STM32F3_TEST_FIRMWARE`, or from the build directory of the
//! firmware. A test writes the firmware to flash when the board does not run it.
//!
//! Each test starts OpenOCD on free ports and stops it at its end. The ST-LINK takes one
//! OpenOCD at a time: no other OpenOCD may hold it, and the tests take turns (a lock in
//! this module). Run them like this:
//!
//! ```sh
//! cargo test -p openocd --features process --test it -- --ignored \
//!     board::hardware_stm32f3discovery_
//! ```
//!
//! The names start with `hardware_`, and the live job of the CI skips such tests.
//!
//! # Adapter
//!
//! The environment variable `STM32F3_ADAPTER` selects the debug adapter:
//!
//! - unset or `onboard`: the ST-LINK/V2 of the board on its `USB ST-LINK` port, with
//!   `board/stm32f3discovery.cfg`. Its SWO input is not connected to PB3 unless the
//!   solder bridge SB10 is closed (user manual UM1570). Set `STM32F3_SWO_WIRED=1` for a
//!   board with SB10 closed.
//! - `stlink-v3`: an external STLINK-V3 on the SWD header of the board, with SWO on PB3,
//!   with `interface/stlink.cfg` and `target/stm32f3x.cfg`. The tests accept only the USB
//!   IDs of the STLINK-V3 family, so the onboard ST-LINK/V2 can stay connected; it must
//!   not be in use, because both share the SWD lines. `STM32F3_ADAPTER_SERIAL` selects one
//!   adapter by its serial number (`adapter serial`). The SWO test checks
//!   the received lines with this adapter.

use std::env;
use std::io::{ErrorKind, Read};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::num::{NonZeroU16, NonZeroU32};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use async_io::Timer;
use futures_lite::future::{self, block_on};
use openocd::client::{
    Client, ResetMode, TargetEvent, TargetState, TypedNotification, TypedNotifications, Width,
};
use openocd::control::OpenOcdTarget;
use openocd::control::harness::with_target;
use openocd::itm::ItmDecoder;
use openocd::process::{Builder, OpenOcd, Session};
use openocd::tcl::{Notification, Notifications};

/// The config script of the board with its onboard ST-LINK/V2.
const BOARD: &str = "board/stm32f3discovery.cfg";

/// The interface and target scripts for an external ST-LINK.
const STLINK: [&str; 2] = ["interface/stlink.cfg", "target/stm32f3x.cfg"];

/// Restricts `interface/stlink.cfg` to the USB IDs of the STLINK-V3 family, so that
/// OpenOCD does not open the onboard ST-LINK/V2 (`0483:3748`) of the board.
const STLINK_V3_IDS: &str = "hla_vid_pid 0x0483 0x374e 0x0483 0x374f 0x0483 0x3753 0x0483 0x3754";

/// The name of the target in the config script.
const TARGET: &str = "stm32f3x.cpu";

/// The start of the flash of the STM32F303VC.
const FLASH: u64 = 0x0800_0000;

/// The size of the flash of the STM32F303VC: 256 KiB.
const FLASH_SIZE: u64 = 256 * 1024;

/// The start of the SRAM of the STM32F303VC.
const SRAM: u64 = 0x2000_0000;

/// The end of the SRAM of the STM32F303VC (40 KiB), exclusive.
const SRAM_END: u64 = SRAM + 40 * 1024;

/// `STATE` of the test firmware: magic, loop counter, value, LED (see `memory.x`).
const STATE: u64 = 0x2000_0000;

/// The value of `STATE.magic` while the test firmware runs. It changes with each change of
/// the firmware that the tests need, so that an old firmware is written again.
const MAGIC: u64 = 0xF37E_5702;

/// 256 bytes of SRAM that the test firmware never uses.
const SCRATCH: u64 = 0x2000_0100;

/// The range in which OpenOCD searches the RTT control block of the firmware.
const RTT_SEARCH: (u64, u32) = (0x2000_0000, 0x2000);

/// The time between two loop lines of the firmware.
const PERIOD: Duration = Duration::from_millis(500);

/// The time that a step on a busy machine can use before a test fails.
const PATIENCE: Duration = Duration::from_secs(60);

/// The time that a notification or an RTT line has to arrive.
const ARRIVAL: Duration = Duration::from_secs(10);

/// The board takes one OpenOCD at a time, thus the tests of this module take turns.
static BOARD_LOCK: Mutex<()> = Mutex::new(());

/// Takes the board for one test. A test that failed before does not block the others.
fn take_board() -> MutexGuard<'static, ()> {
    BOARD_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Returns the path of the ELF file of the test firmware.
fn firmware() -> String {
    let path = env::var_os("STM32F3_TEST_FIRMWARE").map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
                "../../firmware/stm32f3-test/target/thumbv7em-none-eabihf/release/stm32f3-test",
            )
        },
        PathBuf::from,
    );
    let path = path.canonicalize().unwrap_or_else(|_| {
        panic!(
            "no test firmware at {}: run `task firmware:build` or set STM32F3_TEST_FIRMWARE",
            path.display()
        )
    });

    // OpenOCD reads the path in its `program` procedure, which refuses backslashes.
    path.to_str().unwrap().replace('\\', "/")
}

/// Reports if `STM32F3_ADAPTER` selects an external STLINK-V3.
///
/// # Panics
///
/// If the variable has another value than `onboard` and `stlink-v3`.
fn external_adapter() -> bool {
    match env::var("STM32F3_ADAPTER").as_deref() {
        Err(_) | Ok("onboard") => false,
        Ok("stlink-v3") => true,
        Ok(other) => panic!("STM32F3_ADAPTER={other:?}: use onboard or stlink-v3"),
    }
}

/// Returns a builder for OpenOCD with the adapter of `STM32F3_ADAPTER` on free ports.
fn board() -> Builder {
    let builder = OpenOcd::builder().ready_timeout(PATIENCE);

    if !external_adapter() {
        return builder.config(BOARD);
    }

    let builder = builder.config(STLINK[0]).command(STLINK_V3_IDS);
    let builder = match env::var("STM32F3_ADAPTER_SERIAL") {
        Ok(serial) => {
            // The serial number goes into a Tcl command: only letters and digits pass.
            assert!(
                !serial.is_empty() && serial.chars().all(|c| c.is_ascii_alphanumeric()),
                "STM32F3_ADAPTER_SERIAL must have only letters and digits: {serial:?}"
            );
            builder.command(format!("adapter serial {serial}"))
        }
        Err(_) => builder,
    };

    builder.config(STLINK[1])
}

/// Reports if the SWO pin PB3 reaches the adapter: an external STLINK-V3, or
/// `STM32F3_SWO_WIRED` for the onboard ST-LINK with SB10 closed.
fn swo_wired() -> bool {
    external_adapter() || env::var_os("STM32F3_SWO_WIRED").is_some()
}

/// Returns a free TCP port of localhost.
fn free_port() -> NonZeroU16 {
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();

    NonZeroU16::new(port).unwrap()
}

/// Reads the four words of `STATE`: magic, loop counter, value, LED.
async fn read_state(target: &mut OpenOcdTarget<async_net::TcpStream>) -> [u64; 4] {
    let words = target
        .client()
        .read_memory(STATE, Width::Bits32, 4)
        .await
        .unwrap();

    words.try_into().unwrap()
}

/// Makes sure that the board runs the test firmware: writes it to flash when `STATE` has
/// no magic value after a reset.
async fn ensure_firmware(target: &mut OpenOcdTarget<async_net::TcpStream>) {
    target.client().reset(ResetMode::Run).await.unwrap();
    Timer::after(PERIOD).await;

    if read_state(target).await[0] != MAGIC {
        eprintln!("The board does not run the test firmware. Writing it to flash.");
        target.flash_and_run(&firmware()).await.unwrap();
        Timer::after(PERIOD).await;
    }

    let state = read_state(target).await;
    assert_eq!(
        state[0], MAGIC,
        "the test firmware does not run: {state:x?}"
    );
}

/// Waits up to [`ARRIVAL`] for a notification that `wanted` accepts. Returns the
/// notifications that came, the matching one last.
async fn wait_for(
    notifications: &mut TypedNotifications<async_net::TcpStream>,
    wanted: impl Fn(&TypedNotification) -> bool,
) -> Vec<TypedNotification> {
    let mut seen = Vec::new();

    let search = async {
        while let Some(notification) = notifications.next().await.unwrap() {
            let done = wanted(&notification);
            seen.push(notification);

            if done {
                return true;
            }
        }

        false
    };
    let expiry = async {
        Timer::after(ARRIVAL).await;
        false
    };

    let found = future::or(search, expiry).await;
    assert!(found, "the notification did not come; seen: {seen:?}");

    seen
}

/// Runs `test` with a target on the board that runs the test firmware.
fn on_board<T>(
    test: impl AsyncFnOnce(&mut OpenOcdTarget<async_net::TcpStream>, &Session) -> T,
) -> T {
    let _board = take_board();

    block_on(with_target(&board(), async |target, session| {
        ensure_firmware(target).await;
        test(target, session).await
    }))
    .unwrap()
}

/// The session finds the adapter, the transport and the target, and the target runs.
#[test]
#[ignore = "needs an STM32F3 Discovery board"]
fn hardware_stm32f3discovery_connects() {
    on_board(async |target, _| {
        let client = target.client();

        assert_eq!(client.adapter_name().await.unwrap(), "hla");
        assert_eq!(client.transport().await.unwrap(), "hla_swd");
        assert_eq!(client.target_names().await.unwrap(), [TARGET]);
        assert_eq!(
            client.current_target().await.unwrap().as_deref(),
            Some(TARGET)
        );
        assert_eq!(
            client.target_state(TARGET).await.unwrap(),
            TargetState::Running
        );
    });
}

/// A halted target has its program counter in flash and its stack pointer in SRAM, and
/// `STATE` changes while the target runs.
#[test]
#[ignore = "needs an STM32F3 Discovery board"]
fn hardware_stm32f3discovery_halts_and_reads() {
    on_board(async |target, _| {
        let client = target.client();

        client.halt(Duration::from_secs(5)).await.unwrap();
        assert_eq!(
            client.target_state(TARGET).await.unwrap(),
            TargetState::Halted
        );

        let registers = client.read_registers(&["pc", "sp"], false).await.unwrap();
        let pc = registers[0].as_u64().unwrap();
        let sp = registers[1].as_u64().unwrap();
        assert!((FLASH..FLASH + FLASH_SIZE).contains(&pc), "pc {pc:#x}");
        assert!((SRAM..=SRAM_END).contains(&sp), "sp {sp:#x}");

        let halted = read_state(target).await;
        Timer::after(PERIOD).await;
        assert_eq!(
            read_state(target).await,
            halted,
            "STATE changed while halted"
        );

        target.client().resume().await.unwrap();
        Timer::after(PERIOD * 3).await;
        let running = read_state(target).await;

        assert!(running[1] > halted[1], "{halted:x?} then {running:x?}");
        let loops = running[1];
        assert_eq!(running[2], loops.wrapping_mul(loops) & 0xFFFF_FFFF);
    });
}

/// Bytes written to free SRAM read back the same, and the old bytes are restored.
#[test]
#[ignore = "needs an STM32F3 Discovery board"]
fn hardware_stm32f3discovery_writes_sram() {
    on_board(async |target, _| {
        let client = target.client();
        client.halt(Duration::from_secs(5)).await.unwrap();

        let old = client.read_memory(SCRATCH, Width::Bits8, 64).await.unwrap();
        let pattern: Vec<u64> = (0..64_u64).map(|index| (index * 37 + 11) & 0xFF).collect();

        client
            .write_memory(SCRATCH, Width::Bits8, &pattern)
            .await
            .unwrap();
        let bytes = client.read_memory(SCRATCH, Width::Bits8, 64).await.unwrap();
        let words = client.read_memory(SCRATCH, Width::Bits32, 1).await.unwrap();

        client
            .write_memory(SCRATCH, Width::Bits8, &old)
            .await
            .unwrap();
        let restored = client.read_memory(SCRATCH, Width::Bits8, 64).await.unwrap();
        client.resume().await.unwrap();

        assert_eq!(bytes, pattern);
        assert_eq!(
            words[0],
            u64::from(u32::from_le_bytes([11, 48, 85, 122])),
            "the target is little-endian"
        );
        assert_eq!(restored, old);
    });
}

/// `reset halt` stops at the reset vector; `reset run` starts the firmware again.
#[test]
#[ignore = "needs an STM32F3 Discovery board"]
fn hardware_stm32f3discovery_resets() {
    on_board(async |target, _| {
        let client = target.client();

        client.reset(ResetMode::Halt).await.unwrap();
        assert_eq!(
            client.target_state(TARGET).await.unwrap(),
            TargetState::Halted
        );
        let vector = client
            .read_memory(FLASH + 4, Width::Bits32, 1)
            .await
            .unwrap()[0];
        let pc = client.read_registers(&["pc"], false).await.unwrap()[0]
            .as_u64()
            .unwrap();
        assert_eq!(pc, vector & !1, "the core did not stop at the reset vector");

        let before = read_state(target).await;
        target.client().reset(ResetMode::Run).await.unwrap();
        // Observed with the hla adapter: right after `reset run` the state can be `reset`.
        target
            .client()
            .wait_for_state(TARGET, &TargetState::Running, Duration::from_secs(5))
            .await
            .unwrap();
        Timer::after(PERIOD * 3).await;
        let after = read_state(target).await;

        assert_eq!(after[0], MAGIC);
        // The counter starts again at 1 after the reset; three periods give 3 or 4.
        assert!((1..=5).contains(&after[1]), "{before:x?} then {after:x?}");
    });
}

/// Halt, resume and reset give their notifications.
#[test]
#[ignore = "needs an STM32F3 Discovery board"]
fn hardware_stm32f3discovery_notifications() {
    on_board(async |target, session| {
        let mut notifications = TypedNotifications::new(session.notifications().await.unwrap());

        target.client().halt(Duration::from_secs(5)).await.unwrap();
        let halt = wait_for(&mut notifications, |notification| {
            *notification == TypedNotification::TargetEvent(TargetEvent::Halted)
        })
        .await;
        assert!(
            halt.contains(&TypedNotification::TargetState(TargetState::Halted)),
            "{halt:?}"
        );

        target.client().resume().await.unwrap();
        let resume = wait_for(&mut notifications, |notification| {
            *notification == TypedNotification::TargetEvent(TargetEvent::ResumeEnd)
        })
        .await;
        assert!(
            resume.contains(&TypedNotification::TargetEvent(TargetEvent::Resumed)),
            "{resume:?}"
        );

        // Observed with the hla adapter: a reset gives `target_reset mode run` and then the
        // notifications of a resume, without the events `reset-start` and `reset-end`.
        target.client().reset(ResetMode::Run).await.unwrap();
        let reset = wait_for(&mut notifications, |notification| {
            *notification == TypedNotification::TargetEvent(TargetEvent::ResumeEnd)
        })
        .await;
        assert_eq!(
            reset.first(),
            Some(&TypedNotification::TargetReset(ResetMode::Run)),
            "{reset:?}"
        );
        assert!(
            reset.contains(&TypedNotification::TargetState(TargetState::Running)),
            "{reset:?}"
        );
    });
}

/// After `flash probe`, the flash bank has the size of the chip.
#[test]
#[ignore = "needs an STM32F3 Discovery board"]
fn hardware_stm32f3discovery_flash_bank() {
    on_board(async |target, _| {
        let client = target.client();

        client.tcl().execute("flash probe 0").await.unwrap();
        let banks = client.flash_banks().await.unwrap();

        assert_eq!(banks.len(), 1, "{banks:?}");
        assert_eq!(banks[0].name, "stm32f3x.flash");
        assert_eq!(banks[0].driver, "stm32f1x");
        assert_eq!(banks[0].base, FLASH);
        assert_eq!(banks[0].size, FLASH_SIZE);
    });
}

/// `program` with verification writes the firmware, and the firmware runs after it.
#[test]
#[ignore = "needs an STM32F3 Discovery board"]
fn hardware_stm32f3discovery_programs_firmware() {
    let image = firmware();

    on_board(async |target, _| {
        target.flash_and_run(&image).await.unwrap();
        Timer::after(PERIOD * 3).await;

        let state = read_state(target).await;
        assert_eq!(state[0], MAGIC);
        assert!((1..=5).contains(&state[1]), "{state:x?}");
    });
}

/// Starts RTT for up-channel 0 with a server on a free port. Returns the port.
///
/// SRAM keeps an old control block over a reset, and the firmware writes a new one at
/// its start. Thus the search repeats until OpenOCD lists the channels.
async fn start_rtt(client: &mut Client<async_net::TcpStream>) -> NonZeroU16 {
    let port = free_port();

    client
        .rtt_setup(RTT_SEARCH.0, RTT_SEARCH.1, "SEGGER RTT")
        .await
        .unwrap();
    client.rtt_server_start(port, 0).await.unwrap();

    for _ in 0..10 {
        client.rtt_start().await.unwrap();

        if let Ok(channels) = client.rtt_channels().await {
            assert_eq!(channels.up[0].name, "Terminal");
            return port;
        }

        Timer::after(PERIOD).await;
    }

    panic!("OpenOCD did not find the RTT control block");
}

/// Reads lines from the RTT server on `port` until `count` lines `loop N value M` came.
fn read_loop_lines(port: NonZeroU16, count: usize) -> Vec<(u64, u64)> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port.get())).unwrap();
    stream.set_read_timeout(Some(ARRIVAL)).unwrap();

    let start = Instant::now();
    let mut text = String::new();
    let mut buffer = [0; 256];

    loop {
        let lines = loop_lines(&text);
        if lines.len() >= count {
            return lines;
        }

        assert!(
            start.elapsed() < ARRIVAL.saturating_mul(2),
            "too few RTT lines: {text:?}"
        );

        match stream.read(&mut buffer) {
            Ok(0) => panic!("the RTT server closed: {text:?}"),
            Ok(read) => text.push_str(&String::from_utf8_lossy(&buffer[..read])),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => panic!("RTT read failed: {error}; {text:?}"),
        }
    }
}

/// Returns `N` and `M` of each complete line `loop N value M` in `text`.
fn loop_lines(text: &str) -> Vec<(u64, u64)> {
    let complete = text.rsplit_once('\n').map_or("", |(lines, _)| lines);

    complete
        .lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("loop ")?;
            let (loops, value) = rest.split_once(" value ")?;

            Some((loops.parse().ok()?, value.parse().ok()?))
        })
        .collect()
}

/// RTT up-channel 0 carries the lines of the firmware to the TCP server of OpenOCD.
#[test]
#[ignore = "needs an STM32F3 Discovery board"]
fn hardware_stm32f3discovery_rtt_lines() {
    on_board(async |target, _| {
        let port = start_rtt(target.client()).await;

        // A blocking read is fine: the test has its own thread and nothing else to do.
        let lines = read_loop_lines(port, 3);

        target.client().rtt_server_stop(port).await.unwrap();
        target.client().rtt_stop().await.unwrap();

        for (loops, value) in &lines {
            assert_eq!(*value, loops * loops, "{lines:?}");
        }
        for pair in lines.windows(2) {
            assert_eq!(pair[1].0, pair[0].0 + 1, "a line is missing: {lines:?}");
        }
    });
}

/// The TPIU of the board config.
const TPIU: &str = "stm32f3x.tpiu";

/// The trace clock of the test firmware: the 8 MHz reset clock.
const TRACE_CLOCK: NonZeroU32 = NonZeroU32::new(8_000_000).unwrap();

/// The SWO rate: 2 MHz, the highest rate of the ST-LINK/V2, a quarter of the trace clock.
/// The STLINK-V3 takes it too.
const SWO_RATE: NonZeroU32 = NonZeroU32::new(2_000_000).unwrap();

/// Collects the trace data of `notifications` for `time`.
async fn collect_trace(
    notifications: &mut Notifications<async_net::TcpStream>,
    time: Duration,
) -> Vec<u8> {
    let mut data = Vec::new();

    let collect = async {
        while let Some(notification) = notifications.next().await.unwrap() {
            if let Notification::Trace(bytes) = notification {
                data.extend_from_slice(&bytes);
            }
        }
    };
    future::or(collect, async {
        Timer::after(time).await;
    })
    .await;

    data
}

/// SWO setup through the TPIU of OpenOCD: the commands succeed, and the TPIU and the ITM
/// registers of the target have the values for SWO in UART mode at 2 MHz.
///
/// When PB3 reaches the adapter (see [`swo_wired`]), the lines of the firmware arrive as
/// trace notifications, and the test decodes them with [`ItmDecoder`] and checks them.
/// On the onboard ST-LINK of the tested board, SB10 is open and no trace byte comes.
#[test]
#[ignore = "needs an STM32F3 Discovery board"]
fn hardware_stm32f3discovery_swo() {
    on_board(async |target, session| {
        let mut trace = session.trace_notifications().await.unwrap();
        let client = target.client();

        assert_eq!(client.tpiu_names().await.unwrap(), [TPIU]);
        client
            .swo_start(TPIU, TRACE_CLOCK, Some(SWO_RATE))
            .await
            .unwrap();
        client.itm_port(0, true).await.unwrap();

        let word = async |client: &mut Client<async_net::TcpStream>, address| {
            client.read_memory(address, Width::Bits32, 1).await.unwrap()[0]
        };
        // ITM_TCR: ITMENA; ITM_TER: port 0; TPIU_ACPR: prescaler - 1; TPIU_SPPR: 2 for
        // UART; DBGMCU_CR: TRACE_IOEN.
        assert_eq!(word(client, 0xE000_0E80).await & 1, 1, "ITM_TCR");
        assert_eq!(word(client, 0xE000_0E00).await & 1, 1, "ITM_TER");
        assert_eq!(word(client, 0xE004_0010).await, 3, "TPIU_ACPR");
        assert_eq!(word(client, 0xE004_00F0).await, 2, "TPIU_SPPR");
        assert_eq!(word(client, 0xE004_2004).await & 0x20, 0x20, "DBGMCU_CR");

        let data = collect_trace(&mut trace, PERIOD * 5).await;
        target.client().swo_stop(TPIU).await.unwrap();

        let mut decoder = ItmDecoder::new();
        let mut writes = Vec::new();
        decoder.push(&data, &mut writes);
        let text: Vec<u8> = writes
            .iter()
            .filter(|write| write.port() == 0)
            .flat_map(|write| write.data().to_vec())
            .collect();
        let text = String::from_utf8_lossy(&text);
        eprintln!("SWO: {} bytes, text {text:?}", data.len());

        if swo_wired() {
            let lines = loop_lines(&text);
            assert!(lines.len() >= 3, "too few SWO lines: {text:?}");
            assert!(
                lines.iter().all(|(loops, value)| *value == loops * loops),
                "{lines:?}"
            );
            for pair in lines.windows(2) {
                assert_eq!(pair[1].0, pair[0].0 + 1, "a line is missing: {lines:?}");
            }
            assert_eq!(decoder.overflows(), 0, "the ITM lost packets");
        }
    });
}

/// The parser takes only complete loop lines.
#[test]
fn loop_lines_are_parsed() {
    assert_eq!(
        loop_lines("f3-test: start\nloop 1 value 1\nloop 2 value 4\nloop 3 va"),
        [(1, 1), (2, 4)]
    );
    assert_eq!(loop_lines("loop 1 value 1"), []);
}
