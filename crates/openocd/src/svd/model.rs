//! The device model: peripherals, registers, fields and enumerated values.

/// A chip as its SVD file describes it, with all arrays expanded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// The name of the chip, for example `ATSAMD21G18A`.
    pub(super) name: String,

    /// The peripherals in the order of the file.
    pub(super) peripherals: Vec<Peripheral>,
}

impl Device {
    /// Returns the name of the chip.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the peripherals in the order of the file.
    #[must_use]
    pub fn peripherals(&self) -> &[Peripheral] {
        &self.peripherals
    }

    /// Returns the peripheral with the name `name`. The names are case-sensitive.
    #[must_use]
    pub fn peripheral(&self, name: &str) -> Option<&Peripheral> {
        self.peripherals
            .iter()
            .find(|peripheral| peripheral.name == name)
    }

    /// Returns the register with the path `path`, for example `DSU.DID` or
    /// `SERCOM0.USART.BAUD`.
    #[must_use]
    pub fn register(&self, path: &str) -> Option<&Register> {
        let (peripheral, _) = path.split_once('.')?;

        self.peripheral(peripheral)?
            .registers
            .iter()
            .find(|register| register.path == path)
    }

    /// Returns the registers that start at `address`.
    ///
    /// There can be more than one: clusters for different modes of a peripheral (for
    /// example `SERCOM0.USART` and `SERCOM0.SPI`) use the same addresses.
    pub fn registers_at(&self, address: u64) -> impl Iterator<Item = &Register> {
        self.peripherals
            .iter()
            .flat_map(|peripheral| &peripheral.registers)
            .filter(move |register| register.address == address)
    }
}

/// A peripheral of a chip, for example `PORT` or `SERCOM0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peripheral {
    /// The name, unique in the device.
    pub(super) name: String,

    /// The start address of the peripheral.
    pub(super) base_address: u64,

    /// The description from the file.
    pub(super) description: Option<String>,

    /// The group, for example `SERCOM` for each SERCOM peripheral.
    pub(super) group: Option<String>,

    /// The registers in the order of the file, clusters expanded.
    pub(super) registers: Vec<Register>,
}

impl Peripheral {
    /// Returns the name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the start address of the peripheral.
    #[must_use]
    pub const fn base_address(&self) -> u64 {
        self.base_address
    }

    /// Returns the description from the file.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// Returns the group name, for example `SERCOM`.
    #[must_use]
    pub fn group(&self) -> Option<&str> {
        self.group.as_deref()
    }

    /// Returns the registers in the order of the file. The registers of a cluster come
    /// at the position of the cluster.
    #[must_use]
    pub fn registers(&self) -> &[Register] {
        &self.registers
    }
}

/// A register of a peripheral.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Register {
    /// The path: the names of the peripheral, of the clusters and of the register, with
    /// `.` between them.
    pub(super) path: String,

    /// The absolute address.
    pub(super) address: u64,

    /// The size in bits.
    pub(super) size: u32,

    /// The access after inheritance.
    pub(super) access: Access,

    /// The reset value, if the file or a parent element gives one.
    pub(super) reset_value: Option<u64>,

    /// The side effect of a read of the register.
    pub(super) read_action: Option<ReadAction>,

    /// The description from the file.
    pub(super) description: Option<String>,

    /// The fields in the order of the file.
    pub(super) fields: Vec<Field>,
}

impl Register {
    /// Returns the path, for example `SERCOM0.USART.BAUD`.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns the name of the register: the last part of the path.
    #[must_use]
    pub fn name(&self) -> &str {
        self.path
            .rsplit_once('.')
            .map_or(self.path.as_str(), |(_, name)| name)
    }

    /// Returns the absolute address.
    #[must_use]
    pub const fn address(&self) -> u64 {
        self.address
    }

    /// Returns the size in bits.
    #[must_use]
    pub const fn size(&self) -> u32 {
        self.size
    }

    /// Returns the access.
    #[must_use]
    pub const fn access(&self) -> Access {
        self.access
    }

    /// Returns the reset value.
    #[must_use]
    pub const fn reset_value(&self) -> Option<u64> {
        self.reset_value
    }

    /// Returns the `readAction` of the register itself. See also
    /// [`Register::has_read_side_effects`].
    #[must_use]
    pub const fn read_action(&self) -> Option<ReadAction> {
        self.read_action
    }

    /// Reports if a read changes the register: the register or one of its fields has a
    /// `readAction`.
    #[must_use]
    pub fn has_read_side_effects(&self) -> bool {
        self.read_action.is_some() || self.fields.iter().any(|field| field.read_action.is_some())
    }

    /// Returns the description from the file.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// Returns the fields in the order of the file.
    #[must_use]
    pub fn fields(&self) -> &[Field] {
        &self.fields
    }
}

/// A bit field of a register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// The name, unique in the register.
    pub(super) name: String,

    /// The description from the file.
    pub(super) description: Option<String>,

    /// The position of the lowest bit.
    pub(super) bit_offset: u32,

    /// The number of bits.
    pub(super) bit_width: u32,

    /// The access: the field access, or the register access if the field has none.
    pub(super) access: Access,

    /// The side effect of a read of the field.
    pub(super) read_action: Option<ReadAction>,

    /// The names of values for reads.
    pub(super) enumerated_values: Vec<EnumeratedValue>,
}

impl Field {
    /// Returns the name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the description from the file.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// Returns the position of the lowest bit.
    #[must_use]
    pub const fn bit_offset(&self) -> u32 {
        self.bit_offset
    }

    /// Returns the number of bits.
    #[must_use]
    pub const fn bit_width(&self) -> u32 {
        self.bit_width
    }

    /// Returns the access.
    #[must_use]
    pub const fn access(&self) -> Access {
        self.access
    }

    /// Returns the side effect of a read of the field.
    #[must_use]
    pub const fn read_action(&self) -> Option<ReadAction> {
        self.read_action
    }

    /// Returns the names of values for reads.
    #[must_use]
    pub fn enumerated_values(&self) -> &[EnumeratedValue] {
        &self.enumerated_values
    }
}

/// A name for a value of a field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumeratedValue {
    /// The name.
    pub(super) name: String,

    /// The description from the file.
    pub(super) description: Option<String>,

    /// The value. `None` for the default entry (`isDefault`).
    pub(super) value: Option<u64>,

    /// Reports if the entry names all values that no other entry names.
    pub(super) is_default: bool,
}

impl EnumeratedValue {
    /// Returns the name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the description from the file.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// Returns the value, or `None` for the default entry.
    #[must_use]
    pub const fn value(&self) -> Option<u64> {
        self.value
    }

    /// Reports if the entry names all values that no other entry names (`isDefault`).
    #[must_use]
    pub const fn is_default(&self) -> bool {
        self.is_default
    }
}

/// The access to a register or a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Access {
    /// Reads only. A write has no defined effect.
    ReadOnly,

    /// Writes only. A read gives no defined value.
    WriteOnly,

    /// Reads and writes.
    ReadWrite,

    /// One write after each reset. Reads give no defined value.
    WriteOnce,

    /// Reads, and one write after each reset.
    ReadWriteOnce,
}

impl Access {
    /// Reports if a read gives a defined value.
    #[must_use]
    pub const fn is_readable(self) -> bool {
        matches!(self, Self::ReadOnly | Self::ReadWrite | Self::ReadWriteOnce)
    }

    /// Returns the name that SVD uses, for example `read-write`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WriteOnly => "write-only",
            Self::ReadWrite => "read-write",
            Self::WriteOnce => "writeOnce",
            Self::ReadWriteOnce => "read-writeOnce",
        }
    }
}

/// The side effect of a read (`readAction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ReadAction {
    /// A read sets the bits to zero.
    Clear,

    /// A read sets the bits to one.
    Set,

    /// A read changes the bits in some other way.
    Modify,

    /// A read changes the state of something outside the register.
    ModifyExternal,
}

impl ReadAction {
    /// Returns the name that SVD uses, for example `clear`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Set => "set",
            Self::Modify => "modify",
            Self::ModifyExternal => "modifyExternal",
        }
    }
}
