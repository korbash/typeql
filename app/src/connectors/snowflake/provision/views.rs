//! Slot-local views never use the public active route as an input. An old
//! reader must see its own accepted prefix even after another release opens.
use super::super::program;
use super::{Address, Definition, Result};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::{
    read_manifest::generation_table,
    refresh::{fingerprint, RefreshPlan},
};

#[derive(Default)]
pub(crate) struct Catalog {
    checks: BTreeMap<String, String>,
    projections: BTreeMap<String, (Vec<Address>, Option<String>)>,
}

impl Catalog {
    pub fn observe(&mut self, plan: &RefreshPlan) -> Result<()> {
        let d = &plan.definition;
        if !d.view {
            self.projections
                .insert(d.target.clone(), (plan.reads.clone(), None));
        } else {
            if plan
                .view_query
                .as_deref()
                .is_none_or(|sql| !program::one_query(sql.trim().trim_end_matches(';')))
            {
                return Err(format!(
                    "server: no independent view projection for {}",
                    d.target
                ));
            }
            if let Some(sql) = &plan.view_check {
                if !program::one_query(sql.trim().trim_end_matches(';')) {
                    return Err("server: invalid view validation".into());
                }
                self.checks.insert(d.target.clone(), sql.clone());
            }
            self.projections.insert(
                d.target.clone(),
                (plan.reads.clone(), plan.view_query.clone()),
            );
        }
        Ok(())
    }

    pub fn reads(&self, d: &Definition) -> &[Address] {
        self.projections
            .get(&d.target)
            .map_or(&[], |p| p.0.as_slice())
    }
    pub fn query(&self, d: &Definition) -> Option<&String> {
        self.projections.get(&d.target)?.1.as_ref()
    }
    // Only edges between views affect creation order. Physical tables have
    // already been provisioned and are independent of their refresh order.
    pub fn ordered<'a>(
        &self,
        definitions: impl Iterator<Item = &'a Definition>,
    ) -> Result<Vec<&'a Definition>> {
        let (mut pending, mut done): (Vec<_>, Vec<_>) = definitions.partition(|d| d.view);
        while !pending.is_empty() {
            let addresses: BTreeSet<_> = pending.iter().map(|d| &d.address).collect();
            let (later, ready): (Vec<_>, Vec<_>) = pending
                .into_iter()
                .partition(|d| self.reads(d).iter().any(|a| addresses.contains(a)));
            if ready.is_empty() {
                return Err("server: cycle in selected view projections".into());
            }
            done.extend(ready);
            pending = later;
        }
        Ok(done)
    }

    pub fn check(&self, d: &Definition) -> Option<&String> {
        self.checks.get(&d.target)
    }
}
pub(crate) fn check_address(physical: &Address, slot: &str, logical: &Address) -> Result<Address> {
    Ok(Address {
        database: physical.database.clone(),
        table: generation_table(slot, &format!("_TQ_CHECK_{}", fingerprint(logical)))?,
    })
}
