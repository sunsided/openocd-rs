//! SWO trace: the TPIU of OpenOCD and the stimulus ports of the ITM.
//!
//! OpenOCD 0.12.0 has a TPIU object for each TPIU or SWO unit that a config script makes
//! with `tpiu create`, for example `stm32f3x.tpiu` of `target/stm32f3x.cfg`.
//! [`Client::swo_start`] sets it up for SWO in UART mode and lets OpenOCD read the trace
//! data from the adapter. OpenOCD then sends the data to each notification connection
//! that asked for trace data (`tcl_trace on`, see
//! [`Notifications::subscribe_trace`](crate::tcl::Notifications::subscribe_trace)), as
//! [`Notification::Trace`](crate::tcl::Notification::Trace). The bytes are ITM packets;
//! [`ItmDecoder`](crate::itm::ItmDecoder) decodes them.
//!
//! The commands and their texts are from the OpenOCD manual of 0.12.0 (section "ARM
//! Hardware Tracing", `doc/openocd.texi`) and from `src/target/arm_tpiu_swo.c` and
//! `src/target/armv7m_trace.c` at the tag `v0.12.0`. Observed on OpenOCD 0.12.0 with
//! the ST-LINK/V2 of an STM32F3 Discovery and with an STLINK-V3SET: each command of this
//! module gives an empty reply. With the STLINK-V3SET wired to PB3, the trace data of
//! the test firmware arrives at 2 MHz (`board::hardware_stm32f3discovery_swo`).

use std::num::NonZeroU32;

use futures_lite::io::{AsyncRead, AsyncWrite};

use super::quote::word;
use super::{Client, Error};
use crate::tcl::parse_list;

impl<S> Client<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Lists the names of the TPIU objects.
    ///
    /// Sends `tpiu names`. The reply is a Tcl list. Observed on OpenOCD 0.12.0 with
    /// `board/stm32f3discovery.cfg`: `stm32f3x.tpiu`.
    ///
    /// # Errors
    ///
    /// - [`Error::UnknownCommand`] when the OpenOCD instance has no `tpiu` command.
    /// - [`Error::UnexpectedReply`] when the reply is not a Tcl list.
    /// - See [`Error`] for the other errors.
    pub async fn tpiu_names(&mut self) -> Result<Vec<String>, Error> {
        let command = "tpiu names";
        let reply = self.run(command).await?;

        parse_list(&reply).map_err(|_| Error::unexpected(command, &reply))
    }

    /// Sets up the TPIU `tpiu` for SWO in UART mode and starts the capture of the adapter.
    ///
    /// Sends three commands:
    ///
    /// The name `tpiu` goes out as a quoted Tcl word, for example `"stm32f3x.tpiu" enable`.
    ///
    /// 1. `<tpiu> disable`. OpenOCD refuses `configure` while the TPIU is enabled, and
    ///    `disable` of a disabled TPIU does nothing (from the source).
    /// 2. `<tpiu> configure -protocol uart -output - -traceclk <trace_clock>` and
    ///    `-pin-freq <pin_frequency>` when it is given. `-output -` sends the trace data to
    ///    the notification connections with `tcl_trace on`.
    /// 3. `<tpiu> enable`. OpenOCD writes the TPIU registers and starts the trace capture
    ///    of the adapter.
    ///
    /// `trace_clock` is the frequency of `TRACECLKIN` in Hz, on a Cortex-M3 or M4 usually
    /// the core clock (HCLK). It must be the real clock of the running firmware, or the
    /// data rate on the pin is wrong. Without `pin_frequency`, the adapter selects its
    /// highest rate. An ST-LINK/V2 takes at most 2 MHz, and the trace clock divided by the
    /// pin frequency must be within 3 % of a whole number (from `stlink_config_trace` in
    /// `src/jtag/drivers/stlink_usb.c`).
    ///
    /// The ITM stimulus ports are separate: see [`Client::itm_port`]. OpenOCD enables port
    /// 0 when it makes the target.
    ///
    /// # Errors
    ///
    /// - [`Error::InvalidArgument`] when `tpiu` contains the byte `0x00` or `0x1a`.
    /// - [`Error::UnknownCommand`] when no TPIU has this name.
    /// - [`Error::NoDetail`] or [`Error::Command`] when OpenOCD refuses the setup, for
    ///   example a pin frequency that the adapter cannot make. The OpenOCD log has the
    ///   reason.
    /// - See [`Error`] for the other errors.
    pub async fn swo_start(
        &mut self,
        tpiu: &str,
        trace_clock: NonZeroU32,
        pin_frequency: Option<NonZeroU32>,
    ) -> Result<(), Error> {
        let tpiu = word(tpiu)?;
        let pin = pin_frequency.map_or_else(String::new, |hz| format!(" -pin-freq {hz}"));

        self.run(&format!("{tpiu} disable")).await?;
        self.run(&format!(
            "{tpiu} configure -protocol uart -output - -traceclk {trace_clock}{pin}"
        ))
        .await?;
        self.run(&format!("{tpiu} enable")).await?;

        Ok(())
    }

    /// Stops the TPIU `tpiu` and the trace capture of the adapter.
    ///
    /// Sends `<tpiu> disable`. A disabled TPIU stays disabled, and this is not an error.
    ///
    /// # Errors
    ///
    /// - [`Error::InvalidArgument`] when `tpiu` contains the byte `0x00` or `0x1a`.
    /// - [`Error::UnknownCommand`] when no TPIU has this name.
    /// - See [`Error`] for the other errors.
    pub async fn swo_stop(&mut self, tpiu: &str) -> Result<(), Error> {
        let command = format!("{} disable", word(tpiu)?);
        self.run(&command).await?;

        Ok(())
    }

    /// Turns the trace output of ITM stimulus port `port` on or off.
    ///
    /// Sends `itm port <port> on` or `itm port <port> off`. On a running OpenOCD, the
    /// command writes the ITM registers of the current target at once (from
    /// `handle_itm_port_command` in `src/target/armv7m_trace.c`).
    ///
    /// # Errors
    ///
    /// - [`Error::UnknownCommand`] when the current target has no ITM, for example a
    ///   Cortex-M0+.
    /// - See [`Error`] for the other errors.
    pub async fn itm_port(&mut self, port: u8, enable: bool) -> Result<(), Error> {
        let state = if enable { "on" } else { "off" };
        self.run(&format!("itm port {port} {state}")).await?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{all, assert_sent, block_on, scripted};
    use super::*;

    /// A trace clock of 8 MHz.
    const CLOCK: NonZeroU32 = NonZeroU32::new(8_000_000).unwrap();

    /// The start sends disable, configure and enable; the stop sends disable. The replies
    /// are the observed empty ones.
    #[test]
    fn start_and_stop() {
        let mut client = scripted(all(), &["0 ", "0 ", "0 ", "0 ", "0 ", "0 ", "0 "]);

        block_on(client.swo_start("stm32f3x.tpiu", CLOCK, NonZeroU32::new(2_000_000))).unwrap();
        block_on(client.swo_start("stm32f3x.tpiu", CLOCK, None)).unwrap();
        block_on(client.swo_stop("stm32f3x.tpiu")).unwrap();

        assert_sent(
            client,
            &[
                r#""stm32f3x.tpiu" disable"#,
                r#""stm32f3x.tpiu" configure -protocol uart -output - -traceclk 8000000 -pin-freq 2000000"#,
                r#""stm32f3x.tpiu" enable"#,
                r#""stm32f3x.tpiu" disable"#,
                r#""stm32f3x.tpiu" configure -protocol uart -output - -traceclk 8000000"#,
                r#""stm32f3x.tpiu" enable"#,
                r#""stm32f3x.tpiu" disable"#,
            ],
        );
    }

    /// A refused setup stops at the failed command.
    #[test]
    fn start_stops_at_a_failure() {
        let mut client = scripted(
            all(),
            &[
                "0 ",
                "1 Cannot configure TPIU/SWO; stm32f3x.tpiu is enabled!",
            ],
        );

        let result = block_on(client.swo_start("stm32f3x.tpiu", CLOCK, None));

        assert!(
            matches!(&result, Err(Error::Command { code: 1, message }) if message.contains("is enabled")),
            "{result:?}"
        );
        assert_sent(
            client,
            &[
                r#""stm32f3x.tpiu" disable"#,
                r#""stm32f3x.tpiu" configure -protocol uart -output - -traceclk 8000000"#,
            ],
        );
    }

    /// A TPIU name with Tcl syntax stays one word.
    #[test]
    fn tpiu_name_is_quoted() {
        let mut client = scripted(all(), &["0 "]);

        block_on(client.swo_stop("x; shutdown")).unwrap();

        assert_sent(client, &[r#""x; shutdown" disable"#]);
    }

    /// The names are a Tcl list; the ITM port commands carry `on` or `off`.
    #[test]
    fn names_and_ports() {
        let mut client = scripted(all(), &["0 stm32f3x.tpiu", "0 ", "0 ", "0 "]);

        assert_eq!(block_on(client.tpiu_names()).unwrap(), ["stm32f3x.tpiu"]);
        assert_eq!(block_on(client.tpiu_names()).unwrap(), Vec::<String>::new());
        block_on(client.itm_port(0, true)).unwrap();
        block_on(client.itm_port(31, false)).unwrap();

        assert_sent(
            client,
            &[
                "tpiu names",
                "tpiu names",
                "itm port 0 on",
                "itm port 31 off",
            ],
        );
    }
}
