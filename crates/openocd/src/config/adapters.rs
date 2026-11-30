//! Known USB adapters and the interface script of OpenOCD for each of them.
//!
//! [`identify`] takes the USB vendor ID, the product ID and the product string of a
//! device. It returns the [`KnownAdapter`] when OpenOCD 0.12.0 supports the device. This
//! module does not enumerate USB devices: the caller reads them, for example with the
//! crate `nusb`, and keeps this crate free of USB dependencies.
//!
//! # Source of the table
//!
//! The device list is the udev rules file `contrib/60-openocd.rules` of OpenOCD at the
//! tag `v0.12.0`
//! (<https://github.com/openocd-org/openocd/blob/v0.12.0/contrib/60-openocd.rules>). It
//! lists the adapters that OpenOCD supports by vendor and product ID, and each adapter
//! whose product string contains `CMSIS-DAP`. The names are the comments of that file.
//!
//! The interface script of an entry is the script in `tcl/interface/` of the same tag
//! that names the ID with a `vid_pid` command, or that selects the driver which finds the
//! device by itself (`cmsis-dap`, `jlink`, `xds110`, ...). An entry has no script when no
//! script names the ID, or when more than one script names it with different pin
//! layouts. The generic FTDI chips (`0403:6001` to `0403:6015`) are an example: a board
//! script must select the layout.

/// A USB adapter that OpenOCD supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct KnownAdapter {
    /// The name of the adapter, from the comment of the rules file.
    pub name: &'static str,

    /// The interface script for `-f`, for example `interface/stlink.cfg`. `None` when no
    /// single script fits the device.
    pub interface: Option<&'static str>,
}

/// The adapter for each device whose product string contains `CMSIS-DAP`.
///
/// The CMSIS-DAP specification makes the text a part of the product string. The rules
/// file matches it with `ATTRS{product}=="*CMSIS-DAP*"`.
pub const CMSIS_DAP: KnownAdapter =
    adapter("CMSIS-DAP compatible adapter", "interface/cmsis-dap.cfg");

/// The text in the product string of each CMSIS-DAP adapter.
const CMSIS_DAP_MARK: &str = "CMSIS-DAP";

/// One row of the table: vendor ID, product ID and the adapter.
type Row = (u16, u16, KnownAdapter);

/// Makes an entry with an interface script.
const fn adapter(name: &'static str, interface: &'static str) -> KnownAdapter {
    KnownAdapter {
        name,
        interface: Some(interface),
    }
}

/// Makes an entry without an interface script.
const fn unscripted(name: &'static str) -> KnownAdapter {
    KnownAdapter {
        name,
        interface: None,
    }
}

/// The FTDI chips that many adapters and boards use. Only a board script knows the pins.
const FTDI: KnownAdapter = unscripted("FTDI (adapter or board)");

/// ST-LINK of each version. `interface/stlink.cfg` lists all of their IDs.
const STLINK: KnownAdapter = adapter("STMicroelectronics ST-LINK", "interface/stlink.cfg");

/// SEGGER J-Link. The driver `jlink` finds each of the IDs.
const JLINK: KnownAdapter = adapter("SEGGER J-Link", "interface/jlink.cfg");

/// Nuvoton Nu-Link. `interface/nulink.cfg` lists all of its IDs.
const NULINK: KnownAdapter = adapter("Nuvoton Nu-Link", "interface/nulink.cfg");

/// TI XDS110. The driver `xds110` finds each of the IDs.
const XDS110: KnownAdapter = adapter("TI XDS110", "interface/xds110.cfg");

/// The table, sorted by vendor ID and product ID, as the rules file is.
static TABLE: &[Row] = &[
    (0x03eb, 0x204f, unscripted("opendous or eStick")),
    (0x0403, 0x6001, FTDI),
    (0x0403, 0x6010, FTDI),
    (0x0403, 0x6011, FTDI),
    (0x0403, 0x6014, FTDI),
    (0x0403, 0x6015, FTDI),
    (
        0x0403,
        0x8220,
        adapter(
            "DISTORTEC JTAG-lock-pick Tiny 2",
            "interface/ftdi/jtag-lock-pick_tiny_2.cfg",
        ),
    ),
    (0x0403, 0x8a98, adapter("TUMPA", "interface/ftdi/tumpa.cfg")),
    (
        0x0403,
        0x8a99,
        adapter("TUMPA Lite", "interface/ftdi/tumpa-lite.cfg"),
    ),
    (
        0x0403,
        0x9e90,
        adapter(
            "Marvell OpenRD JTAGKey FT2232D B",
            "interface/ftdi/openrd.cfg",
        ),
    ),
    (
        0x0403,
        0xa6d0,
        adapter("TI XDS100v2", "interface/ftdi/xds100v2.cfg"),
    ),
    (
        0x0403,
        0xa6d1,
        adapter("TI XDS100v3", "interface/ftdi/xds100v3.cfg"),
    ),
    (
        0x0403,
        0xbaf8,
        adapter("OOCDLink", "interface/ftdi/oocdlink.cfg"),
    ),
    (
        0x0403,
        0xbbe2,
        adapter("Kristech KT-Link", "interface/ftdi/kt-link.cfg"),
    ),
    (
        0x0403,
        0xbca0,
        adapter("Xverve Signalyzer Tool", "interface/ftdi/signalyzer.cfg"),
    ),
    (
        0x0403,
        0xbca1,
        adapter(
            "Xverve Signalyzer LITE",
            "interface/ftdi/signalyzer-lite.cfg",
        ),
    ),
    (
        0x0403,
        0xbcd9,
        unscripted("TI/Luminary Stellaris Evaluation Board FTDI"),
    ),
    (
        0x0403,
        0xbcda,
        adapter(
            "TI/Luminary Stellaris ICDI Board FTDI",
            "interface/ftdi/luminary-icdi.cfg",
        ),
    ),
    (0x0403, 0xbdc8, unscripted("egnite Turtelizer 2")),
    (
        0x0403,
        0xc140,
        adapter("Section5 ICEbear", "interface/ftdi/icebear.cfg"),
    ),
    (0x0403, 0xc141, unscripted("Section5 ICEbear")),
    (
        0x0403,
        0xcff8,
        unscripted("Amontec JTAGkey or JTAGkey-tiny"),
    ),
    (0x0403, 0xf1a0, unscripted("ASIX Presto programmer")),
    (0x0416, 0x511b, NULINK),
    (0x0416, 0x511c, NULINK),
    (0x0416, 0x511d, NULINK),
    (0x0416, 0x5200, NULINK),
    (0x0416, 0x5201, NULINK),
    (0x0451, 0xbef3, XDS110),
    (0x0451, 0xbef4, XDS110),
    (
        0x0451,
        0xc32a,
        adapter("TI ICDI", "interface/ftdi/ti-icdi.cfg"),
    ),
    (0x0483, 0x3744, STLINK),
    (0x0483, 0x3748, STLINK),
    (0x0483, 0x374b, STLINK),
    (0x0483, 0x374d, STLINK),
    (0x0483, 0x374e, STLINK),
    (0x0483, 0x374f, STLINK),
    (0x0483, 0x3752, STLINK),
    (0x0483, 0x3753, STLINK),
    (0x0483, 0x3754, STLINK),
    (
        0x04b4,
        0x0007,
        unscripted("Cypress SuperSpeed Explorer Kit"),
    ),
    (
        0x04b4,
        0xf138,
        adapter(
            "Cypress KitProg in CMSIS-DAP mode",
            "interface/cmsis-dap.cfg",
        ),
    ),
    (
        0x04b4,
        0xf139,
        adapter("Cypress KitProg", "interface/kitprog.cfg"),
    ),
    (
        0x058b,
        0x0043,
        adapter(
            "Infineon DAP miniWiggler v3",
            "interface/ftdi/miniwiggler.cfg",
        ),
    ),
    (
        0x0640,
        0x0026,
        adapter(
            "Hitex LPC1768-Stick",
            "interface/ftdi/hitex_lpc1768stick.cfg",
        ),
    ),
    (0x0640, 0x0028, unscripted("Hilscher NXHX Board")),
    (
        0x0640,
        0x002c,
        adapter(
            "Hitex STR9-comStick",
            "interface/ftdi/hitex_str9-comstick.cfg",
        ),
    ),
    (
        0x0640,
        0x002d,
        adapter(
            "Hitex STM32-PerformanceStick",
            "interface/ftdi/stm32-stick.cfg",
        ),
    ),
    (
        0x0640,
        0x0032,
        adapter("Hitex Cortino", "interface/ftdi/cortino.cfg"),
    ),
    (
        0x09fb,
        0x6001,
        adapter("Altera USB-Blaster", "interface/altera-usb-blaster.cfg"),
    ),
    (
        0x09fb,
        0x6010,
        adapter("Altera USB-Blaster II", "interface/altera-usb-blaster2.cfg"),
    ),
    (
        0x09fb,
        0x6810,
        adapter("Altera USB-Blaster II", "interface/altera-usb-blaster2.cfg"),
    ),
    (0x0b6b, 0x0040, unscripted("Ashling Opella-LD")),
    (0x0fbb, 0x1000, unscripted("Amontec JTAGkey-HiSpeed")),
    (0x1366, 0x0101, JLINK),
    (0x1366, 0x0102, JLINK),
    (0x1366, 0x0103, JLINK),
    (0x1366, 0x0104, JLINK),
    (0x1366, 0x0105, JLINK),
    (0x1366, 0x0107, JLINK),
    (0x1366, 0x0108, JLINK),
    (0x1366, 0x1010, JLINK),
    (0x1366, 0x1011, JLINK),
    (0x1366, 0x1012, JLINK),
    (0x1366, 0x1013, JLINK),
    (0x1366, 0x1014, JLINK),
    (0x1366, 0x1015, JLINK),
    (0x1366, 0x1016, JLINK),
    (0x1366, 0x1017, JLINK),
    (0x1366, 0x1018, JLINK),
    (0x1366, 0x1020, JLINK),
    (0x1366, 0x1051, JLINK),
    (0x1366, 0x1055, JLINK),
    (0x1366, 0x1061, JLINK),
    (
        0x138e,
        0x9000,
        adapter("Raisonance RLink", "interface/rlink.cfg"),
    ),
    (0x1457, 0x5118, unscripted("Debug Board for Neo1973")),
    (0x15a2, 0x0042, adapter("OSBDM", "interface/osbdm.cfg")),
    (0x15a2, 0x0058, adapter("OSBDM", "interface/osbdm.cfg")),
    (0x15a2, 0x005e, adapter("OSBDM", "interface/osbdm.cfg")),
    (
        0x15ba,
        0x0003,
        adapter(
            "Olimex ARM-USB-OCD",
            "interface/ftdi/olimex-arm-usb-ocd.cfg",
        ),
    ),
    (
        0x15ba,
        0x0004,
        adapter(
            "Olimex ARM-USB-OCD-TINY",
            "interface/ftdi/olimex-jtag-tiny.cfg",
        ),
    ),
    (
        0x15ba,
        0x001e,
        adapter("Olimex ARM-JTAG-EW", "interface/arm-jtag-ew.cfg"),
    ),
    (
        0x15ba,
        0x002a,
        adapter(
            "Olimex ARM-USB-OCD-TINY-H",
            "interface/ftdi/olimex-arm-usb-tiny-h.cfg",
        ),
    ),
    (
        0x15ba,
        0x002b,
        adapter(
            "Olimex ARM-USB-OCD-H",
            "interface/ftdi/olimex-arm-usb-ocd-h.cfg",
        ),
    ),
    (
        0x16c0,
        0x06ad,
        adapter("ixo-usb-jtag", "interface/usb-jtag.cfg"),
    ),
    (
        0x1781,
        0x0c63,
        adapter("USBprog with OpenOCD firmware", "interface/usbprog.cfg"),
    ),
    (
        0x1cbe,
        0x00fd,
        adapter("TI/Luminary Stellaris ICDI Board", "interface/ti-icdi.cfg"),
    ),
    (0x1cbe, 0x00ff, unscripted("TI ICDI or XDS110 in DFU mode")),
    (0x1cbe, 0x02a5, XDS110),
    (
        0x22b7,
        0x150d,
        adapter("isodebug v1", "interface/ftdi/isodebug.cfg"),
    ),
    (
        0x263d,
        0x4001,
        adapter(
            "PLS USB/JTAG Adapter for SPC5xxx",
            "interface/ftdi/pls_spc5.cfg",
        ),
    ),
    (0x2a19, 0x1009, unscripted("Numato Mimas A7")),
    (0x2aec, 0x1106, unscripted("Ambiq Micro EVK or debug board")),
    (0x2aec, 0x6010, unscripted("Ambiq Micro EVK or debug board")),
    (0x2aec, 0x6011, unscripted("Ambiq Micro EVK or debug board")),
    (0x303a, 0x1001, unscripted("Espressif USB JTAG/serial")),
    (
        0x303a,
        0x1002,
        adapter("Espressif USB Bridge", "interface/esp_usb_bridge.cfg"),
    ),
    (
        0x9e88,
        0x9e8f,
        adapter("Marvell SheevaPlug", "interface/ftdi/sheevaplug.cfg"),
    ),
    (0xc251, 0x2710, adapter("Keil ULINK", "interface/ulink.cfg")),
    (0xc251, 0x2750, unscripted("Keil ULINK")),
];

/// Returns the adapter for a USB device, or `None` when OpenOCD does not know the device.
///
/// `product` is the product string of the device, when it has one. A product string
/// with `CMSIS-DAP` in it gives [`CMSIS_DAP`] before the IDs are compared: an adapter
/// with CMSIS-DAP firmware can have the IDs of another adapter.
///
/// ```
/// use openocd::config::adapters::{CMSIS_DAP, identify};
///
/// let stlink = identify(0x0483, 0x374b, Some("STM32 STLink")).unwrap();
/// assert_eq!(stlink.interface, Some("interface/stlink.cfg"));
///
/// assert_eq!(identify(0xc251, 0xf001, Some("CMSIS-DAP_LU")), Some(CMSIS_DAP));
/// assert_eq!(identify(0x2341, 0x8054, Some("Arduino MKR WiFi 1010")), None);
/// ```
#[must_use]
pub fn identify(vendor_id: u16, product_id: u16, product: Option<&str>) -> Option<KnownAdapter> {
    if product.is_some_and(|text| text.contains(CMSIS_DAP_MARK)) {
        return Some(CMSIS_DAP);
    }

    TABLE
        .iter()
        .find(|(vendor, id, _)| *vendor == vendor_id && *id == product_id)
        .map(|(_, _, adapter)| *adapter)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the interface script for a device without a product string.
    fn script(vendor_id: u16, product_id: u16) -> Option<&'static str> {
        identify(vendor_id, product_id, None).and_then(|adapter| adapter.interface)
    }

    /// The table is sorted by vendor ID and product ID and has no ID twice.
    #[test]
    fn table_is_sorted_and_unique() {
        let ids: Vec<(u16, u16)> = TABLE.iter().map(|(vendor, id, _)| (*vendor, *id)).collect();

        // The rules file has the XDS110 IDs of TI after `1cbe:00ff`; the table sorts them.
        assert!(ids.is_sorted(), "{ids:04x?}");
        assert!(ids.windows(2).all(|pair| pair[0] != pair[1]), "{ids:04x?}");
    }

    /// Each script name is in `interface/` and ends in `.cfg`, and each entry has a name.
    #[test]
    fn scripts_are_interface_scripts() {
        for (vendor, id, adapter) in TABLE {
            if let Some(script) = adapter.interface {
                assert!(
                    script.starts_with("interface/"),
                    "{vendor:04x}:{id:04x} {script}"
                );
                assert!(
                    std::path::Path::new(script).extension() == Some("cfg".as_ref()),
                    "{vendor:04x}:{id:04x} {script}"
                );
            }

            assert!(
                !adapter.name.is_empty(),
                "{vendor:04x}:{id:04x} has no name"
            );
        }
    }

    /// The product string `CMSIS-DAP` wins over the IDs, also for unknown IDs.
    #[test]
    fn cmsis_dap_is_found_by_its_product_string() {
        assert_eq!(
            identify(0xc251, 0xf001, Some("CMSIS-DAP_LU")),
            Some(CMSIS_DAP)
        );
        assert_eq!(
            identify(0x2e8a, 0x000c, Some("Debugprobe on Pico (CMSIS-DAP)")),
            Some(CMSIS_DAP)
        );
        assert_eq!(
            identify(0xc251, 0x2710, Some("ULINK2 CMSIS-DAP")),
            Some(CMSIS_DAP)
        );
        assert_eq!(script(0xc251, 0x2710), Some("interface/ulink.cfg"));
    }

    /// The adapters of the usual vendors have their scripts.
    #[test]
    fn known_vendors_have_their_scripts() {
        assert_eq!(script(0x0483, 0x3748), Some("interface/stlink.cfg"));
        assert_eq!(script(0x0483, 0x374e), Some("interface/stlink.cfg"));
        assert_eq!(script(0x1366, 0x0101), Some("interface/jlink.cfg"));
        assert_eq!(script(0x1366, 0x1061), Some("interface/jlink.cfg"));
        assert_eq!(script(0x0451, 0xbef3), Some("interface/xds110.cfg"));
        assert_eq!(script(0x1cbe, 0x02a5), Some("interface/xds110.cfg"));
        assert_eq!(script(0x0416, 0x511d), Some("interface/nulink.cfg"));
        assert_eq!(script(0x04b4, 0xf138), Some("interface/cmsis-dap.cfg"));
        assert_eq!(script(0x04b4, 0xf139), Some("interface/kitprog.cfg"));
        assert_eq!(script(0x303a, 0x1002), Some("interface/esp_usb_bridge.cfg"));
        assert_eq!(
            script(0x09fb, 0x6810),
            Some("interface/altera-usb-blaster2.cfg")
        );
        assert_eq!(script(0x0403, 0xa6d1), Some("interface/ftdi/xds100v3.cfg"));
        assert_eq!(
            script(0x15ba, 0x002b),
            Some("interface/ftdi/olimex-arm-usb-ocd-h.cfg")
        );
    }

    /// A known device without a single fitting script has a name and no script.
    #[test]
    fn ambiguous_devices_have_no_script() {
        for (vendor, id) in [
            (0x0403, 0x6010),
            (0x0403, 0x6014),
            (0x0403, 0xcff8),
            (0x303a, 0x1001),
        ] {
            let adapter = identify(vendor, id, None).unwrap();

            assert_eq!(adapter.interface, None, "{vendor:04x}:{id:04x}");
        }
    }

    /// A device that is not an adapter is unknown, with or without a product string.
    #[test]
    fn other_devices_are_unknown() {
        assert_eq!(
            identify(0x2341, 0x8054, Some("Arduino MKR WiFi 1010")),
            None
        );
        assert_eq!(identify(0x046d, 0xc52b, None), None);
    }
}
