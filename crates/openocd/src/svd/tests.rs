//! Tests of the SVD module with a small hand-written file, the SAMD21 file and bad input.

use super::read::check;
use super::*;

/// The small test file. Each element tests one rule.
const SMALL: &str = include_str!("fixtures/small.svd");

/// The SVD file of the SAMD21G18A from the Microchip pack (Apache-2.0).
const SAMD21: &str = include_str!("fixtures/ATSAMD21G18A.svd");

/// Returns the small test device.
fn small() -> Device {
    Device::parse(SMALL).expect("the small file is valid")
}

/// Returns the register at `path`.
fn register<'a>(device: &'a Device, path: &str) -> &'a Register {
    device
        .register(path)
        .unwrap_or_else(|| panic!("{path} is in the device"))
}

/// Returns the field values of `register` for `raw` as name, value and enumerated name.
fn decoded(register: &Register, raw: u64) -> Vec<(String, u64, Option<String>)> {
    register
        .decode(raw)
        .iter()
        .map(|value| {
            (
                value.field().name().to_owned(),
                value.value(),
                value.enumerated().map(|entry| entry.name().to_owned()),
            )
        })
        .collect()
}

/// Returns an SVD file with `peripherals` in it.
fn file(peripherals: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><device><name>D</name><addressUnitBits>8</addressUnitBits>\
         <width>32</width><size>32</size><access>read-write</access>\
         <peripherals>{peripherals}</peripherals></device>"
    )
}

/// Returns a peripheral named `name` at address 0 with `registers` in it.
fn peripheral(name: &str, registers: &str) -> String {
    format!(
        "<peripheral><name>{name}</name><baseAddress>0</baseAddress>\
         <registers>{registers}</registers></peripheral>"
    )
}

/// Returns a register named `name` at `offset`, with extra elements `extra`.
fn reg(name: &str, offset: u32, extra: &str) -> String {
    format!(
        "<register>{extra}<name>{name}</name><addressOffset>{offset}</addressOffset></register>"
    )
}

/// The device and its peripherals have the names and addresses of the file.
#[test]
fn small_device() {
    let device = small();

    assert_eq!(device.name(), "TESTCHIP");
    let names: Vec<_> = device.peripherals().iter().map(Peripheral::name).collect();
    assert_eq!(names, ["UART0", "UART1"]);

    let uart1 = device.peripheral("UART1").expect("UART1 is in the device");
    assert_eq!(uart1.base_address(), 0x4000_1000);
    assert_eq!(uart1.group(), Some("UART"));
    assert_eq!(uart1.description(), Some("First UART"));
}

/// Registers get their path, address and properties, also through a parent.
#[test]
fn small_registers() {
    let device = small();

    let ctrl = register(&device, "UART0.CTRL");
    assert_eq!(ctrl.name(), "CTRL");
    assert_eq!(ctrl.address(), 0x4000_0000);
    assert_eq!(ctrl.size(), 16);
    assert_eq!(ctrl.access(), Access::ReadWrite);
    assert_eq!(ctrl.reset_value(), Some(2));

    let baud = register(&device, "UART0.MODE0.BAUD");
    assert_eq!(baud.address(), 0x4000_0024);
    assert_eq!(baud.size(), 32);
    assert_eq!(baud.access(), Access::ReadOnly);

    let fifo: Vec<_> = (0..4)
        .map(|index| register(&device, &format!("UART0.FIFO{index}")).address())
        .collect();
    assert_eq!(fifo, [0x4000_0010, 0x4000_0014, 0x4000_0018, 0x4000_001c]);

    assert_eq!(register(&device, "UART0.CH0.CFG").address(), 0x4000_0040);
    assert_eq!(register(&device, "UART0.CH1.CFG").address(), 0x4000_0050);
    assert_eq!(register(&device, "UART1.MODE0.BAUD").address(), 0x4000_1024);
    assert!(device.register("UART0.FIFO%s").is_none());
}

/// `derivedFrom` copies the fields of a register and the values of a field.
#[test]
fn small_derived() {
    let device = small();

    assert_eq!(
        decoded(register(&device, "UART0.CTRL2"), 0b101),
        [
            ("EN".to_owned(), 1, None),
            ("MODE".to_owned(), 2, Some("TX".to_owned()))
        ]
    );
    assert_eq!(
        decoded(register(&device, "UART0.MODE2"), 1),
        [("M".to_owned(), 1, Some("RX".to_owned()))]
    );
}

/// The decode names a value with its entry, or with the default entry.
#[test]
fn small_decode() {
    let device = small();
    let ctrl = register(&device, "UART0.CTRL");

    assert_eq!(
        decoded(ctrl, 0b111),
        [
            ("EN".to_owned(), 1, None),
            ("MODE".to_owned(), 3, Some("OTHER".to_owned()))
        ]
    );
}

/// The decode does not panic for fields outside 64 bits.
#[test]
fn decode_is_total() {
    let field = |bit_offset, bit_width| Field {
        name: "F".to_owned(),
        description: None,
        bit_offset,
        bit_width,
        access: Access::ReadWrite,
        read_action: None,
        enumerated_values: Vec::new(),
    };

    assert_eq!(field(0, 64).extract(u64::MAX), u64::MAX);
    assert_eq!(field(60, 8).extract(u64::MAX), 0xf);
    assert_eq!(field(64, 1).extract(u64::MAX), 0);
    assert_eq!(field(200, 200).extract(u64::MAX), 0);
    assert_eq!(field(3, 0).extract(u64::MAX), 0);
}

/// The read guard refuses registers with side effects and write-only registers.
#[test]
fn read_guard() {
    let device = small();
    let refused = |path, policy| check(register(&device, path), policy).err();

    assert!(matches!(
        refused("UART0.STATUS", ReadPolicy::SafeOnly),
        Some(ReadError::SideEffects)
    ));
    assert!(matches!(
        refused("UART0.DATA", ReadPolicy::SafeOnly),
        Some(ReadError::SideEffects)
    ));
    assert!(matches!(
        refused("UART0.CMD", ReadPolicy::SafeOnly),
        Some(ReadError::WriteOnly)
    ));
    assert!(refused("UART0.CTRL", ReadPolicy::SafeOnly).is_none());
    assert!(refused("UART0.STATUS", ReadPolicy::AllowSideEffects).is_none());
    assert!(refused("UART0.CMD", ReadPolicy::AllowSideEffects).is_none());

    let status = register(&device, "UART0.STATUS");
    assert_eq!(status.read_action(), Some(ReadAction::Clear));
}

/// The address lookup finds each register at an address.
#[test]
fn small_address_lookup() {
    let device = small();
    let paths: Vec<_> = device
        .registers_at(0x4000_1000)
        .map(Register::path)
        .collect();

    assert_eq!(paths, ["UART1.CTRL"]);
    assert_eq!(device.registers_at(0x1).count(), 0);
}

/// A `derivedFrom` cycle that does not include the start element gives an error.
#[test]
fn derive_cycle() {
    let registers = [reg("Q", 0, ""), reg("A", 4, ""), reg("B", 8, "")]
        .concat()
        .replace("<register><name>Q", "<register derivedFrom=\"A\"><name>Q")
        .replace("<register><name>A", "<register derivedFrom=\"B\"><name>A")
        .replace("<register><name>B", "<register derivedFrom=\"A\"><name>B");
    let error = Device::parse(&file(&peripheral("P", &registers))).unwrap_err();

    assert!(matches!(error, Error::Derive(_)), "{error}");
}

/// A `derivedFrom` that names no element gives an error.
#[test]
fn derive_missing() {
    let registers = reg("Q", 0, "").replace("<register>", "<register derivedFrom=\"NONE\">");
    let error = Device::parse(&file(&peripheral("P", &registers))).unwrap_err();

    assert!(matches!(error, Error::Derive(_)), "{error}");
}

/// A large `dim` or `dimIndex` range is refused before `svd-parser` sees it.
#[test]
fn dim_limits() {
    let large = reg("R%s", 0, "<dim>100000</dim><dimIncrement>4</dimIncrement>");
    let error = Device::parse(&file(&peripheral("P", &large))).unwrap_err();
    assert!(matches!(error, Error::DimTooLarge { .. }), "{error}");

    let range = reg(
        "R%s",
        0,
        "<dim>2</dim><dimIncrement>4</dimIncrement><dimIndex>0-4000000000</dimIndex>",
    );
    let error = Device::parse(&file(&peripheral("P", &range))).unwrap_err();
    assert!(matches!(error, Error::DimTooLarge { .. }), "{error}");
}

/// Nested arrays that together are too large give an error.
#[test]
fn element_budget() {
    let inner = reg("R%s", 0, "<dim>65536</dim><dimIncrement>4</dimIncrement>");
    let cluster = format!(
        "<cluster><dim>65536</dim><dimIncrement>4</dimIncrement><name>C%s</name>\
         <addressOffset>0</addressOffset>{inner}</cluster>"
    );
    let error = Device::parse(&file(&peripheral("P", &cluster))).unwrap_err();

    assert!(matches!(error, Error::TooManyElements { .. }), "{error}");
}

/// Many fields that each derive a large set of values give an error before the copies.
#[test]
fn enum_copy_budget() {
    let values = (0..4000)
        .map(|value| {
            format!(
                "<enumeratedValue><name>V{value}</name><value>{value}</value></enumeratedValue>"
            )
        })
        .collect::<Vec<_>>()
        .concat();
    let first = format!(
        "<field><name>F0</name><bitOffset>0</bitOffset><bitWidth>16</bitWidth>\
         <enumeratedValues><name>E</name>{values}</enumeratedValues></field>"
    );
    let others = (1..4000)
        .map(|index| {
            format!(
                "<field><name>F{index}</name><bitOffset>0</bitOffset><bitWidth>16</bitWidth>\
                 <enumeratedValues derivedFrom=\"F0.E\"></enumeratedValues></field>"
            )
        })
        .collect::<Vec<_>>()
        .concat();
    let register = reg("R", 0, &format!("<fields>{first}{others}</fields>"));
    let error = Device::parse(&file(&peripheral("P", &register))).unwrap_err();

    assert!(matches!(error, Error::TooManyElements { .. }), "{error}");
}

/// An array address that does not fit in 64 bits gives an error, not a panic.
#[test]
fn address_overflow() {
    let registers = reg(
        "R%s",
        0,
        "<dim>4</dim><dimIncrement>0x80000000</dimIncrement>",
    );
    let text = file(&peripheral("P", &registers)).replace(
        "<baseAddress>0</baseAddress>",
        "<baseAddress>0xFFFFFFFFFFFFFFFF</baseAddress>",
    );
    let error = Device::parse(&text).unwrap_err();

    assert!(matches!(error, Error::Address(_)), "{error}");
}

/// Deep nesting gives an error, not a stack overflow.
#[test]
fn nesting_limit() {
    let depth = 100_000;
    let clusters = format!(
        "{}{}",
        "<cluster><name>C</name><addressOffset>0</addressOffset>".repeat(depth),
        "</cluster>".repeat(depth)
    );
    let error = Device::parse(&file(&peripheral("P", &clusters))).unwrap_err();

    assert!(matches!(error, Error::TooDeep { .. }), "{error}");
}

/// A cluster that derives from a cluster that contains it gives an error, not a stack
/// overflow.
#[test]
fn derive_self_containing_cluster() {
    let clusters = "<cluster><name>A</name><addressOffset>0</addressOffset>\
         <cluster derivedFrom=\"P.A\"><name>B</name><addressOffset>4</addressOffset></cluster>\
         </cluster>";
    let error = Device::parse(&file(&peripheral("P", clusters))).unwrap_err();

    assert!(matches!(error, Error::TooDeep { .. }), "{error}");
}

/// A text larger than the limit, a DTD and bad XML give errors.
#[test]
fn input_errors() {
    let large = " ".repeat(usize::try_from(MAX_FILE_SIZE).unwrap() + 1);
    assert!(matches!(Device::parse(&large), Err(Error::TooLarge { .. })));

    let dtd = "<?xml version=\"1.0\"?><!DOCTYPE device [<!ENTITY a \"b\">]><device/>";
    assert!(matches!(Device::parse(dtd), Err(Error::Xml(_))));
    assert!(matches!(Device::parse("<device>"), Err(Error::Xml(_))));
    assert!(matches!(Device::parse("<other/>"), Err(Error::Svd(_))));
}

/// The SAMD21 file gives its peripherals, with derived peripherals and clusters.
#[test]
fn samd21_model() {
    let device = Device::parse(SAMD21).expect("the SAMD21 file is valid");

    assert_eq!(device.name(), "ATSAMD21G18A");
    assert_eq!(register(&device, "DSU.DID").address(), 0x4100_2018);
    assert_eq!(register(&device, "GCLK.CTRL").size(), 8);
    assert_eq!(register(&device, "PORT.DIR1").address(), 0x4100_4480);
    assert_eq!(register(&device, "PORT.PMUX1_3").address(), 0x4100_44b3);
    assert_eq!(register(&device, "PORT_IOBUS.DIR0").address(), 0x6000_0000);
    assert_eq!(
        register(&device, "SERCOM1.USART.BAUD").address(),
        0x4200_0c0c
    );

    let wrconfig = register(&device, "PORT.WRCONFIG0");
    assert_eq!(wrconfig.access(), Access::WriteOnly);
    assert!(matches!(
        check(wrconfig, ReadPolicy::SafeOnly),
        Err(ReadError::WriteOnly)
    ));

    let modes: Vec<_> = device
        .registers_at(0x4200_0800)
        .map(Register::path)
        .collect();
    assert!(modes.contains(&"SERCOM0.USART.CTRLA"), "{modes:?}");
    assert!(modes.contains(&"SERCOM0.SPI.CTRLA"), "{modes:?}");
}

/// `DSU.DID` and `GCLK.CTRL` of the SAMD21 decode into their fields.
#[test]
fn samd21_decode() {
    let device = Device::parse(SAMD21).expect("the SAMD21 file is valid");

    let did = decoded(register(&device, "DSU.DID"), 0x1001_0305);
    let value = |name: &str| {
        did.iter()
            .find(|(field, ..)| field == name)
            .map(|(_, value, _)| *value)
    };
    assert_eq!(value("DEVSEL"), Some(0x05));
    assert_eq!(value("REVISION"), Some(0x3));
    assert_eq!(value("DIE"), Some(0x0));
    assert_eq!(value("SERIES"), Some(0x01));
    assert_eq!(value("FAMILY"), Some(0x0));
    assert_eq!(value("PROCESSOR"), Some(0x1));

    let ctrl = decoded(register(&device, "GCLK.CTRL"), 1);
    assert_eq!(ctrl, [("SWRST".to_owned(), 1, None)]);

    let pmux = decoded(register(&device, "PORT.PMUX1_0"), 0x21);
    assert_eq!(
        pmux.first(),
        Some(&("PMUXE".to_owned(), 1, Some("B".to_owned())))
    );
}
