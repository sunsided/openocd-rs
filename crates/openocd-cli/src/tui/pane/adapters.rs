//! The adapters pane: the USB devices of this computer, the known adapters first.
//!
//! Each row has the USB IDs, the vendor, the product, the serial number and the
//! interface script of OpenOCD from [`openocd::config::adapters`]. The pane also lists
//! the devices that are not known adapters, because a board can have its adapter on the
//! board under an ID that OpenOCD does not list.

use openocd::config::adapters::KnownAdapter;
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Row, Table, TableState};

use super::block;

/// One USB device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbDevice {
    /// The USB vendor ID.
    pub vendor_id: u16,
    /// The USB product ID.
    pub product_id: u16,
    /// The manufacturer string of the device.
    pub manufacturer: Option<String>,
    /// The product string of the device.
    pub product: Option<String>,
    /// The serial number string of the device.
    pub serial: Option<String>,
    /// The adapter, when OpenOCD knows the device.
    pub adapter: Option<KnownAdapter>,
}

/// The state of the adapters pane.
#[derive(Debug, Default)]
pub struct Adapters {
    /// The devices: the known adapters first, then by vendor ID and product ID.
    pub devices: Vec<UsbDevice>,
    /// The index of the selected device. A new session starts with it.
    pub selected: usize,
    /// The reason why the list is empty or old, for example a refused USB access.
    pub note: Option<String>,
}

impl Adapters {
    /// Replaces the list with a new enumeration, or keeps it and shows the error.
    ///
    /// The selection stays on the same device when the device is still there.
    pub fn replace(&mut self, devices: Result<Vec<UsbDevice>, String>) {
        let mut devices = match devices {
            Ok(devices) => devices,
            Err(error) => {
                self.note = Some(error);
                return;
            }
        };

        devices.sort_by_key(|device| {
            (
                device.adapter.is_none(),
                device.vendor_id,
                device.product_id,
            )
        });

        let before = self.selected_device().cloned();
        self.selected = before
            .and_then(|old| devices.iter().position(|device| *device == old))
            .unwrap_or(0);
        self.devices = devices;
        self.note = None;
    }

    /// Moves the selection one row up, or down when `up` is `false`.
    pub fn select(&mut self, up: bool) {
        let last = self.devices.len().saturating_sub(1);

        self.selected = if up {
            self.selected.saturating_sub(1)
        } else {
            self.selected.saturating_add(1).min(last)
        };
    }

    /// Returns the selected device.
    #[must_use]
    pub fn selected_device(&self) -> Option<&UsbDevice> {
        self.devices.get(self.selected)
    }
}

/// Returns the cells of one row.
fn cells(device: &UsbDevice) -> [String; 5] {
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    let script = match device.adapter {
        Some(KnownAdapter {
            interface: Some(script),
            ..
        }) => script.to_owned(),
        Some(adapter) => format!("({})", adapter.name),
        None => String::new(),
    };

    [
        format!("{:04x}:{:04x}", device.vendor_id, device.product_id),
        text(&device.manufacturer),
        text(&device.product),
        text(&device.serial),
        script,
    ]
}

/// Draws the adapters pane.
pub fn render(frame: &mut Frame<'_>, area: Rect, adapters: &Adapters, focused: bool) {
    let known = adapters
        .devices
        .iter()
        .filter(|device| device.adapter.is_some())
        .count();
    let count = adapters.devices.len();
    let title = match &adapters.note {
        Some(note) => format!("USB adapters: {known} known of {count} devices ({note})"),
        None => format!("USB adapters: {known} known of {count} devices"),
    };
    let widths = [
        Constraint::Length(9),
        Constraint::Fill(2),
        Constraint::Fill(3),
        Constraint::Fill(2),
        Constraint::Fill(3),
    ];
    let table = Table::new(
        adapters
            .devices
            .iter()
            .map(|device| Row::new(cells(device))),
        widths,
    )
    .header(Row::new([
        "ID",
        "VENDOR",
        "PRODUCT",
        "SERIAL",
        "INTERFACE SCRIPT",
    ]))
    .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED))
    .block(block(&title, focused));
    let mut selection = TableState::new().with_selected(Some(adapters.selected));

    frame.render_stateful_widget(table, area, &mut selection);
}

#[cfg(test)]
mod tests {
    use openocd::config::adapters::identify;

    use super::*;

    /// Makes a device with the adapter that the table gives.
    pub fn device(vendor_id: u16, product_id: u16, product: &str) -> UsbDevice {
        UsbDevice {
            vendor_id,
            product_id,
            manufacturer: None,
            product: Some(product.to_owned()),
            serial: Some("S1".to_owned()),
            adapter: identify(vendor_id, product_id, Some(product)),
        }
    }

    /// Known adapters come first, and the selection follows its device.
    #[test]
    fn known_adapters_come_first() {
        let board = device(0x2341, 0x8054, "Arduino MKR WiFi 1010");
        let probe = device(0xc251, 0xf001, "CMSIS-DAP_LU");
        let mut adapters = Adapters::default();

        adapters.replace(Ok(vec![board.clone(), probe.clone()]));
        assert_eq!(adapters.devices, [probe.clone(), board.clone()]);

        adapters.select(false);
        let stlink = device(0x0483, 0x374b, "STM32 STLink");
        adapters.replace(Ok(vec![board.clone(), stlink, probe]));

        assert_eq!(adapters.selected_device(), Some(&board));
    }

    /// An enumeration error keeps the list and shows the reason.
    #[test]
    fn errors_keep_the_list() {
        let mut adapters = Adapters::default();
        adapters.replace(Ok(vec![device(0x0483, 0x374b, "STM32 STLink")]));

        adapters.replace(Err("permission denied".to_owned()));

        assert_eq!(adapters.devices.len(), 1);
        assert_eq!(adapters.note.as_deref(), Some("permission denied"));
    }

    /// The script column has the script, the adapter name without a script, or nothing.
    #[test]
    fn script_column_has_three_forms() {
        let [.., script] = cells(&device(0xc251, 0xf001, "CMSIS-DAP_LU"));
        assert_eq!(script, "interface/cmsis-dap.cfg");

        let [.., script] = cells(&device(0x0403, 0x6010, "Dual RS232-HS"));
        assert_eq!(script, "(FTDI (adapter or board))");

        let [id, .., script] = cells(&device(0x2341, 0x8054, "Arduino MKR WiFi 1010"));
        assert_eq!((id.as_str(), script.as_str()), ("2341:8054", ""));
    }
}
