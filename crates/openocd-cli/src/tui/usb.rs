//! The USB devices of this computer, from `nusb`, with hot-plug events.
//!
//! [`watch`] sends the complete device list at the start and again after each hot-plug
//! event. `nusb` has the events on Linux (netlink), macOS (`IOKit`) and Windows (device
//! notifications), and the UI does not poll. A new enumeration after each event is
//! simpler than a list that the events change one by one, and it is fast enough for a
//! few devices.
//!
//! When the operating system refuses the events, the pane shows the reason and the list
//! of the start. The UI continues without hot-plug.

use std::future;

use async_channel::Sender;
use futures_lite::StreamExt;
use nusb::{DeviceInfo, MaybeFuture};
use openocd::config::adapters::identify;

use super::pane::adapters::UsbDevice;
use super::state::Message;
use crate::failure::Failure;

impl From<&DeviceInfo> for UsbDevice {
    fn from(info: &DeviceInfo) -> Self {
        let text = |value: Option<&str>| value.map(str::to_owned);

        Self {
            vendor_id: info.vendor_id(),
            product_id: info.product_id(),
            manufacturer: text(info.manufacturer_string()),
            product: text(info.product_string()),
            serial: text(info.serial_number()),
            adapter: identify(info.vendor_id(), info.product_id(), info.product_string()),
        }
    }
}

/// Sends the device list now and after each hot-plug event. Never ends.
///
/// # Errors
///
/// None. The signature fits the other tasks of the UI.
pub async fn watch(messages: &Sender<Message>) -> Result<(), Failure> {
    // The watch starts before the first list, so that no device is lost between them.
    let events = nusb::watch_devices();
    send(messages, Message::Devices(list()));

    match events {
        Ok(mut events) => {
            while events.next().await.is_some() {
                send(messages, Message::Devices(list()));
            }
        }
        Err(error) => send(
            messages,
            Message::Devices(Err(format!("no hot-plug events: {error}"))),
        ),
    }

    future::pending().await
}

/// Reads the USB devices.
///
/// `wait` reads them on this thread. With `.await`, the result would depend on the
/// features `smol` and `tokio` of `nusb`, which other crates can switch on.
fn list() -> Result<Vec<UsbDevice>, String> {
    nusb::list_devices()
        .wait()
        .map(|devices| devices.map(|info| UsbDevice::from(&info)).collect())
        .map_err(|error| format!("cannot list the USB devices: {error}"))
}

/// Sends a message to the UI. The UI reads until it ends, and then nobody needs it.
fn send(messages: &Sender<Message>, message: Message) {
    drop(messages.try_send(message));
}
