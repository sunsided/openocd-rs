//! Index of the elements of a parsed SVD file by path, for `derivedFrom`.
//!
//! The keys follow `svd-parser` 0.14: `PERIPH`, `PERIPH.CLUSTER`, `PERIPH.REG`,
//! `PERIPH.REG.FIELD` and `PERIPH.REG.FIELD.ENUM`. An array is in the index with its name
//! as written (`R%s`) and with the name of each element (`R0`, `R1`). The elements of an
//! array element are in the index under each name.

use std::collections::HashMap;

use svd_parser::svd::{
    self, Cluster, EnumeratedValues, Field, MaybeArray, Name, Peripheral, Register, RegisterCluster,
};

use super::Error;
use super::expand::Budget;

/// The elements of a device by path.
#[derive(Debug, Default)]
pub(super) struct Index<'a> {
    /// Peripherals by name.
    pub(super) peripherals: HashMap<String, &'a Peripheral>,

    /// Clusters by path.
    pub(super) clusters: HashMap<String, &'a Cluster>,

    /// Registers by path.
    pub(super) registers: HashMap<String, &'a Register>,

    /// Fields by path.
    pub(super) fields: HashMap<String, &'a Field>,

    /// Sets of enumerated values by path.
    pub(super) enums: HashMap<String, &'a EnumeratedValues>,

    /// Sets of enumerated values by the path of their register and their name. A
    /// `derivedFrom` with only a name searches the fields of the same register.
    /// The value has the path of the set and the set.
    pub(super) enums_by_register: HashMap<(String, String), (String, &'a EnumeratedValues)>,
}

impl<'a> Index<'a> {
    /// Makes the index of `device`.
    ///
    /// # Errors
    ///
    /// [`Error::TooManyElements`] when the index gets more entries than `budget` has.
    pub(super) fn new(device: &'a svd::Device, budget: &mut Budget) -> Result<Self, Error> {
        let mut index = Self::default();

        for peripheral in &device.peripherals {
            for name in names(peripheral, budget)? {
                for child in peripheral.registers.iter().flatten() {
                    index.add_child(&name, child, budget)?;
                }

                index.peripherals.insert(name, peripheral);
            }
        }

        Ok(index)
    }

    /// Adds a register or a cluster in the block `block`.
    ///
    /// The recursion depth is the cluster depth, which [`MAX_DEPTH`](super::MAX_DEPTH)
    /// bounds.
    fn add_child(
        &mut self,
        block: &str,
        child: &'a RegisterCluster,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        match child {
            RegisterCluster::Cluster(cluster) => {
                for name in names(cluster, budget)? {
                    let path = format!("{block}.{name}");
                    for child in &cluster.children {
                        self.add_child(&path, child, budget)?;
                    }

                    self.clusters.insert(path, cluster);
                }
            }
            RegisterCluster::Register(register) => {
                for name in names(register, budget)? {
                    let path = format!("{block}.{name}");
                    for field in register.fields() {
                        self.add_field(&path, field, budget)?;
                    }

                    self.registers.insert(path, register);
                }
            }
        }

        Ok(())
    }

    /// Adds a field of the register at `register` and its enumerated values.
    fn add_field(
        &mut self,
        register: &str,
        field: &'a Field,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        for name in names(field, budget)? {
            let path = format!("{register}.{name}");
            for set in &field.enumerated_values {
                if let Some(set_name) = &set.name {
                    budget.take(2)?;
                    let set_path = format!("{path}.{set_name}");
                    self.enums_by_register
                        .entry((register.to_owned(), set_name.clone()))
                        .or_insert((set_path.clone(), set));
                    self.enums.insert(set_path, set);
                }
            }

            self.fields.insert(path, field);
        }

        Ok(())
    }
}

/// Returns the names of an element: the name as written and, for an array, the name of
/// each array element.
///
/// # Errors
///
/// [`Error::TooManyElements`] when `budget` has fewer entries than the names.
pub(super) fn names<T: Name>(
    item: &MaybeArray<T>,
    budget: &mut Budget,
) -> Result<Vec<String>, Error> {
    let mut names = vec![item.name().to_owned()];

    if let MaybeArray::Array(info, dim) = item {
        budget.take(usize::try_from(dim.dim).unwrap_or(usize::MAX))?;
        names.extend(svd::array::names(info, dim));
    }

    budget.take(1)?;

    Ok(names)
}
