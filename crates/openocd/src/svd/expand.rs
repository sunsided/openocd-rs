//! Expansion of a parsed SVD file into the model.
//!
//! The expansion resolves each `derivedFrom`, expands each `dim` array, gives each
//! register its absolute address and passes the register properties down from the device
//! to the registers.

use std::collections::HashMap;

use svd_parser::svd::{self, DeriveFrom, MaybeArray, Name, RegisterCluster, RegisterProperties};

use super::index::Index;
use super::{
    Access, Device, EnumeratedValue, Error, Field, MAX_DEPTH, MAX_DERIVE_HOPS, MAX_ELEMENTS,
    Peripheral, ReadAction, Register,
};

/// The register size in bits when no element gives one.
const DEFAULT_SIZE: u32 = 32;

/// A count of elements that the expansion can still make.
#[derive(Debug)]
pub(super) struct Budget {
    /// The number of elements left.
    left: usize,
}

impl Budget {
    /// Makes a budget of [`MAX_ELEMENTS`].
    pub(super) const fn new() -> Self {
        Self { left: MAX_ELEMENTS }
    }

    /// Takes `count` elements from the budget.
    ///
    /// # Errors
    ///
    /// [`Error::TooManyElements`] when fewer than `count` elements are left.
    pub(super) fn take(&mut self, count: usize) -> Result<(), Error> {
        self.left = self.left.checked_sub(count).ok_or(Error::TooManyElements {
            limit: MAX_ELEMENTS,
        })?;

        Ok(())
    }
}

/// Expands `raw` into the model.
///
/// # Errors
///
/// [`Error::TooManyElements`], [`Error::TooDeep`], [`Error::Derive`] or [`Error::Address`].
pub(super) fn device(raw: &svd::Device) -> Result<Device, Error> {
    let index = Index::new(raw, &mut Budget::new())?;
    let mut expander = Expander {
        index,
        budget: Budget::new(),
    };
    let mut peripherals = Vec::new();

    for peripheral in &raw.peripherals {
        expander.peripheral(
            peripheral,
            raw.default_register_properties,
            &mut peripherals,
        )?;
    }

    Ok(Device {
        name: raw.name.clone(),
        peripherals,
    })
}

/// The state of one expansion.
struct Expander<'a> {
    /// The elements of the file by path.
    index: Index<'a>,

    /// The elements that the model can still get.
    budget: Budget,
}

/// The place of a register or a cluster in its parent.
struct Scope {
    /// The path for the names of the registers, for example `SERCOM0.USART`.
    path: String,

    /// The path for `derivedFrom` names, as `svd-parser` resolves them. For an array or a
    /// derived element, it differs from `path`.
    block: String,

    /// The absolute address of the parent.
    address: u64,

    /// The register properties of the parent.
    properties: RegisterProperties,

    /// The number of clusters around the children. At most [`MAX_DEPTH`].
    depth: usize,
}

impl<'a> Expander<'a> {
    /// Expands one peripheral, or each element of a peripheral array, into `out`.
    fn peripheral(
        &mut self,
        raw: &svd::Peripheral,
        defaults: RegisterProperties,
        out: &mut Vec<Peripheral>,
    ) -> Result<(), Error> {
        let peripherals = &self.index.peripherals;
        let (merged, source) = derive(
            raw,
            "",
            |item| item.derived_from.as_deref(),
            |path, _| peripherals.get(path).map(|item| (*item, path.to_owned())),
        )?;
        let block = match (&raw.registers, source) {
            (None, Some(source)) => source,
            _ => raw.name.clone(),
        };
        let properties = merged.default_register_properties.derive_from(&defaults);

        for (name, base_address) in self.instances(&merged, merged.base_address)? {
            let scope = Scope {
                path: name.clone(),
                block: block.clone(),
                address: base_address,
                properties,
                depth: 0,
            };
            let mut registers = Vec::new();
            for child in merged.registers.iter().flatten() {
                self.child(&scope, child, &mut registers)?;
            }

            out.push(Peripheral {
                name,
                base_address,
                description: merged.description.clone(),
                group: merged.group_name.clone(),
                registers,
            });
        }

        Ok(())
    }

    /// Expands a register or a cluster into `out`.
    fn child(
        &mut self,
        scope: &Scope,
        raw: &RegisterCluster,
        out: &mut Vec<Register>,
    ) -> Result<(), Error> {
        match raw {
            RegisterCluster::Cluster(cluster) => self.cluster(scope, cluster, out),
            RegisterCluster::Register(register) => self.register(scope, register, out),
        }
    }

    /// Expands the registers of a cluster, or of each element of a cluster array.
    ///
    /// The recursion stops at [`MAX_DEPTH`]. A `derivedFrom` can make a cluster that
    /// contains itself, thus the XML depth alone does not bound it.
    fn cluster(
        &mut self,
        scope: &Scope,
        raw: &svd::Cluster,
        out: &mut Vec<Register>,
    ) -> Result<(), Error> {
        let depth = scope.depth.saturating_add(1);
        if depth > MAX_DEPTH {
            return Err(Error::TooDeep { limit: MAX_DEPTH });
        }

        let (merged, source) = derive(
            raw,
            &scope.block,
            |item| item.derived_from.as_deref(),
            |path, block| lookup(&self.index.clusters, path, block),
        )?;
        let own = format!("{}.{}", scope.block, raw.name);
        let block = if raw.children.is_empty() {
            source.unwrap_or(own)
        } else {
            own
        };
        let properties = merged
            .default_register_properties
            .derive_from(&scope.properties);

        for (name, offset) in self.instances(&merged, u64::from(merged.address_offset))? {
            let inner = Scope {
                path: format!("{}.{name}", scope.path),
                block: block.clone(),
                address: add(scope.address, offset, &name)?,
                properties,
                depth,
            };
            for child in &merged.children {
                self.child(&inner, child, out)?;
            }
        }

        Ok(())
    }

    /// Expands a register, or each element of a register array, into `out`.
    fn register(
        &mut self,
        scope: &Scope,
        raw: &svd::Register,
        out: &mut Vec<Register>,
    ) -> Result<(), Error> {
        let (merged, source) = derive(
            raw,
            &scope.block,
            |item| item.derived_from.as_deref(),
            |path, block| lookup(&self.index.registers, path, block),
        )?;
        let own = format!("{}.{}", scope.block, raw.name);
        let block = match (&raw.fields, source) {
            (None, Some(source)) => source,
            _ => own,
        };
        let properties = merged.properties.derive_from(&scope.properties);
        let access = properties.access.map_or(Access::ReadWrite, access);
        let fields = self.fields(&merged, &block, access)?;
        let cost = fields.iter().fold(fields.len(), |sum, field| {
            sum.saturating_add(field.enumerated_values.len())
        });

        for (name, offset) in self.instances(&merged, u64::from(merged.address_offset))? {
            self.budget.take(cost)?;
            out.push(Register {
                path: format!("{}.{name}", scope.path),
                address: add(scope.address, offset, &name)?,
                size: properties.size.unwrap_or(DEFAULT_SIZE),
                access,
                reset_value: properties.reset_value,
                read_action: merged.read_action.map(read_action),
                description: merged.description.clone(),
                fields: fields.clone(),
            });
        }

        Ok(())
    }

    /// Expands the fields of a register. `block` is the register path for `derivedFrom`.
    fn fields(
        &mut self,
        register: &svd::RegisterInfo,
        block: &str,
        register_access: Access,
    ) -> Result<Vec<Field>, Error> {
        let mut out = Vec::new();

        for raw in register.fields() {
            let (merged, source) = derive(
                raw,
                block,
                |item| item.derived_from.as_deref(),
                |path, block| lookup(&self.index.fields, path, block),
            )?;
            let own = format!("{block}.{}", raw.name);
            let enum_block = if raw.enumerated_values.is_empty() {
                source.unwrap_or(own)
            } else {
                own
            };
            let values = self.enumerated_values(&merged, &enum_block)?;

            for (name, offset) in self.instances(&merged, u64::from(merged.bit_range.offset))? {
                self.budget.take(values.len())?;
                out.push(Field {
                    bit_offset: u32::try_from(offset)
                        .map_err(|_| Error::Address(format!("bit offset of {name}")))?,
                    name,
                    description: merged.description.clone(),
                    bit_width: merged.bit_range.width,
                    access: merged.access.map_or(register_access, access),
                    read_action: merged.read_action.map(read_action),
                    enumerated_values: values.clone(),
                });
            }
        }

        Ok(out)
    }

    /// Returns the enumerated values for reads of a field. `block` is the field path for
    /// `derivedFrom`.
    fn enumerated_values(
        &mut self,
        field: &svd::FieldInfo,
        block: &str,
    ) -> Result<Vec<EnumeratedValue>, Error> {
        let mut out = Vec::new();

        for raw in &field.enumerated_values {
            let (merged, _) = derive(
                raw,
                block,
                |item| item.derived_from.as_deref(),
                |path, block| self.enum_lookup(path, block),
            )?;
            if merged.usage == Some(svd::Usage::Write) {
                continue;
            }

            self.budget.take(merged.values.len())?;
            out.extend(merged.values.iter().map(|value| EnumeratedValue {
                name: value.name.clone(),
                description: value.description.clone(),
                value: value.value,
                is_default: value.is_default.unwrap_or(false),
            }));
        }

        Ok(out)
    }

    /// Finds the enumerated values that `path` names, from the field at `field`.
    ///
    /// As in `svd-parser` 0.14: `NAME` is a set in a field of the same register,
    /// `FIELD.NAME` a field of the same register, `REG.FIELD.NAME` a register of the same
    /// block, and a longer path is a full path.
    fn enum_lookup(&self, path: &str, field: &str) -> Option<(&'a svd::EnumeratedValues, String)> {
        let register = parent(field);
        let key = match path.matches('.').count() {
            0 => {
                let (key, set) = self
                    .index
                    .enums_by_register
                    .get(&(register.to_owned(), path.to_owned()))?;
                return Some((*set, key.clone()));
            }
            1 => format!("{register}.{path}"),
            2 => format!("{}.{path}", parent(register)),
            _ => path.to_owned(),
        };

        self.index.enums.get(&key).map(|set| (*set, key))
    }

    /// Returns the name and the start of an element, or of each array element.
    ///
    /// The start of array element `i` is `start + i * dimIncrement`.
    ///
    /// # Errors
    ///
    /// [`Error::TooManyElements`] or [`Error::Address`].
    fn instances<T: Name>(
        &mut self,
        item: &MaybeArray<T>,
        start: u64,
    ) -> Result<Vec<(String, u64)>, Error> {
        let MaybeArray::Array(info, dim) = item else {
            self.budget.take(1)?;
            return Ok(vec![(item.name().to_owned(), start)]);
        };

        self.budget
            .take(usize::try_from(dim.dim).unwrap_or(usize::MAX))?;

        svd::array::names(info, dim)
            .zip(0..dim.dim)
            .map(|(name, position)| {
                let offset = u64::from(position).checked_mul(u64::from(dim.dim_increment));
                let address = offset.and_then(|offset| start.checked_add(offset));

                address
                    .map(|address| (name.clone(), address))
                    .ok_or_else(|| Error::Address(format!("array element {name}")))
            })
            .collect()
    }
}

/// Merges `item` with the chain of elements that its `derivedFrom` names.
///
/// `lookup` finds the element for a `derivedFrom` text and the block of the element that
/// has the text. It returns the element and its path. Returns the merged element and the
/// path of the last element of the chain.
///
/// # Errors
///
/// [`Error::Derive`] when a name finds no element, or the chain has more than
/// [`MAX_DERIVE_HOPS`] steps. A cycle thus gives an error.
fn derive<'a, T, F, L>(
    item: &T,
    block: &str,
    derived_from: F,
    lookup: L,
) -> Result<(T, Option<String>), Error>
where
    T: DeriveFrom + Clone + 'a,
    F: Fn(&T) -> Option<&str>,
    L: Fn(&str, &str) -> Option<(&'a T, String)>,
{
    let mut merged = item.clone();
    let mut source = None;
    let mut block = block.to_owned();
    let mut next = derived_from(item).map(str::to_owned);
    let mut hops = 0_usize;

    while let Some(path) = next.take() {
        hops = hops.saturating_add(1);
        if hops > MAX_DERIVE_HOPS {
            return Err(Error::Derive(format!(
                "the chain at {path:?} has more than {MAX_DERIVE_HOPS} steps"
            )));
        }

        let (element, key) = lookup(&path, &block)
            .ok_or_else(|| Error::Derive(format!("{path:?} names no element")))?;
        merged = merged.derive_from(element);
        parent(&key).clone_into(&mut block);
        next = derived_from(element).map(str::to_owned);
        source = Some(key);
    }

    Ok((merged, source))
}

/// Finds a register, a cluster or a field for a `derivedFrom` text.
///
/// A text without `.` names an element in `block`. A text with `.` is a full path.
fn lookup<'a, T>(map: &HashMap<String, &'a T>, path: &str, block: &str) -> Option<(&'a T, String)> {
    let key = if path.contains('.') {
        path.to_owned()
    } else {
        format!("{block}.{path}")
    };

    map.get(&key).map(|item| (*item, key))
}

/// Returns the path without its last part. A path without `.` stays as it is.
fn parent(path: &str) -> &str {
    path.rsplit_once('.').map_or(path, |(parent, _)| parent)
}

/// Returns `address + offset`.
///
/// # Errors
///
/// [`Error::Address`] when the sum does not fit in 64 bits.
fn add(address: u64, offset: u64, name: &str) -> Result<u64, Error> {
    address
        .checked_add(offset)
        .ok_or_else(|| Error::Address(format!("address of {name}")))
}

/// Converts the access of `svd-rs` into the model.
const fn access(raw: svd::Access) -> Access {
    match raw {
        svd::Access::ReadOnly => Access::ReadOnly,
        svd::Access::WriteOnly => Access::WriteOnly,
        svd::Access::ReadWrite => Access::ReadWrite,
        svd::Access::WriteOnce => Access::WriteOnce,
        svd::Access::ReadWriteOnce => Access::ReadWriteOnce,
    }
}

/// Converts the read action of `svd-rs` into the model.
const fn read_action(raw: svd::ReadAction) -> ReadAction {
    match raw {
        svd::ReadAction::Clear => ReadAction::Clear,
        svd::ReadAction::Set => ReadAction::Set,
        svd::ReadAction::Modify => ReadAction::Modify,
        svd::ReadAction::ModifyExternal => ReadAction::ModifyExternal,
    }
}
