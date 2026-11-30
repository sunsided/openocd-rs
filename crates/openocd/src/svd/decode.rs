//! Decode of a register value into field values.

use super::{EnumeratedValue, Field, Register};

/// The value of one field in a register value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldValue<'a> {
    /// The field.
    field: &'a Field,

    /// The bits of the field, shifted to bit 0.
    value: u64,

    /// The enumerated value that names `value`.
    enumerated: Option<&'a EnumeratedValue>,
}

impl<'a> FieldValue<'a> {
    /// Returns the field.
    #[must_use]
    pub const fn field(&self) -> &'a Field {
        self.field
    }

    /// Returns the bits of the field, shifted to bit 0.
    #[must_use]
    pub const fn value(&self) -> u64 {
        self.value
    }

    /// Returns the enumerated value that names the value, if the file has one.
    #[must_use]
    pub const fn enumerated(&self) -> Option<&'a EnumeratedValue> {
        self.enumerated
    }
}

impl Register {
    /// Splits `raw`, a value of this register, into the values of its fields.
    ///
    /// Each field value has the enumerated value that names it, if any. An entry with
    /// `isDefault` names each value that no other entry names. Bits of a field outside
    /// 64 bits read as zero.
    #[must_use]
    pub fn decode(&self, raw: u64) -> Vec<FieldValue<'_>> {
        self.fields
            .iter()
            .map(|field| {
                let value = field.extract(raw);

                FieldValue {
                    field,
                    value,
                    enumerated: field.name_of(value),
                }
            })
            .collect()
    }
}

impl Field {
    /// Returns the bits of this field in `raw`, shifted to bit 0.
    #[must_use]
    pub fn extract(&self, raw: u64) -> u64 {
        let shifted = raw.checked_shr(self.bit_offset).unwrap_or(0);
        let mask = 1_u64
            .checked_shl(self.bit_width)
            .map_or(u64::MAX, |bit| bit.wrapping_sub(1));

        shifted & mask
    }

    /// Returns the enumerated value for `value`: an exact entry first, else the default.
    fn name_of(&self, value: u64) -> Option<&EnumeratedValue> {
        self.enumerated_values
            .iter()
            .find(|entry| entry.value == Some(value))
            .or_else(|| self.enumerated_values.iter().find(|entry| entry.is_default))
    }
}
