//! Fuzz target for the SVD reader.
//!
//! Input: the text of an SVD file. Input that is not UTF-8 is skipped, because
//! `Device::parse` takes a `&str`. The target also decodes each register, so that the
//! decode sees each field that the expansion makes.

#![no_main]

use libfuzzer_sys::fuzz_target;
use openocd::svd::{Device, MAX_ELEMENTS};

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data)
        && let Ok(device) = Device::parse(text)
    {
        check(&device);
    }
});

/// Makes sure that the device is in the documented bounds and that each decode works.
fn check(device: &Device) {
    let mut count = 0_usize;

    for peripheral in device.peripherals() {
        for register in peripheral.registers() {
            count = count.saturating_add(1);
            let values = register.decode(u64::MAX);

            assert_eq!(
                values.len(),
                register.fields().len(),
                "one value for each field"
            );
            assert!(
                device.register(register.path()).is_some(),
                "{} is found by its path",
                register.path()
            );
        }
    }

    assert!(count <= MAX_ELEMENTS, "{count} registers");
}
