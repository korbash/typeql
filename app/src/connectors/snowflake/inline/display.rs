//! Bind normalized SELECT operands only. The saved plan, not SQL spelling,
//! identifies each scan, its owner, registry role and required fields.
use super::{binding_key, placement::append, table, Demand, Mapping, ReadManifest, Result, Routes};
use std::collections::{BTreeMap, BTreeSet};
use typeql_core::read_model::RelationRead;
use typeql_protocol::{
    read_manifest::{stream_key, ReadBinding, HISTORY_DOMAIN},
    refresh::{Address, SchemaProfile},
};

pub(crate) fn cli_sql(
    sql: &str,
    reads: &[RelationRead],
    local: Option<(String, Vec<ReadBinding>)>,
) -> std::result::Result<String, String> {
    let Some(slot) = std::env::var_os("TYPEQL_SNOWFLAKE_SLOT") else {
        if reads.iter().any(|r| {
            r.scan
                .rsplit_once('.')
                .is_some_and(|(db, _)| db == HISTORY_DOMAIN)
        }) {
            return Err(
                "SQL for a managed input requires TYPEQL_SNOWFLAKE_SLOT and TYPEQL_SNOWFLAKE_OWNER"
                    .into(),
            );
        }
        return Ok(sql.into());
    };
    let slot = slot.to_str().ok_or("invalid Snowflake slot")?;
    let (build, bindings) = local.ok_or("missing saved read inventory")?;
    if build.is_empty() {
        return Err("missing saved build".into());
    }
    Routes::file(slot)
        .and_then(Routes::new)
        .and_then(|routes| routes.display(sql, reads, &bindings, false))
        .map_err(|e| e.to_string())
}

pub(crate) fn read_sql(
    owner: Option<&std::path::Path>,
    manifest: &ReadManifest,
    sql: &str,
    reads: &[RelationRead],
) -> std::result::Result<String, String> {
    let Some(file) = owner else {
        let used: BTreeSet<_> = reads.iter().map(|r| r.scan.as_str()).collect();
        if manifest
            .bindings
            .iter()
            .any(|b| stream_key(&b.address) && used.contains(b.physical.scan().as_str()))
        {
            return Err("missing pinned Snowflake input routes".into());
        }
        return Ok(sql.into());
    };
    Routes::from_path(file, &manifest.release)
        .and_then(Routes::new)
        .and_then(|routes| routes.display(sql, reads, &manifest.bindings, true))
        .map_err(|e| format!("Snowflake read plan: {e}"))
}

impl Routes {
    fn checked_mapping(&self, b: &ReadBinding, pinned: bool) -> Result<&Mapping> {
        let m = self
            .entries
            .get(&b.address.table)
            .ok_or("missing managed binding")?;
        if m.writer != b.address
            || pinned && m.reader != b.physical
            || m.binding.as_ref() != Some(&binding_key(b))
        {
            return Err(if pinned {
                "reader manifest differs from inline routes"
            } else {
                "local reader differs from the selected slot"
            }
            .into());
        }
        Ok(m)
    }

    pub(crate) fn display(
        &self,
        sql: &str,
        reads: &[RelationRead],
        bindings: &[ReadBinding],
        pinned: bool,
    ) -> Result<String> {
        // Release plans already use the immutable reader addresses. CLI
        // plans still use local declarations. Never cross the two inventories.
        let mut selected = BTreeMap::new();
        let used: BTreeSet<_> = reads.iter().map(|r| r.scan.as_str()).collect();
        let mut nested = false;
        let mut formulas = false;
        for b in bindings {
            let a = if pinned { &b.physical } else { &b.address };
            let scan = a.scan();
            if !used.contains(scan.as_str()) {
                continue;
            }
            let mapping = if b.managed {
                let m = self.checked_mapping(b, pinned)?;
                if let Some(v) = &m.view {
                    nested = true;
                    formulas |= v.recipe.definition.input.is_none();
                }
                Some(m)
            } else {
                let key =
                    SchemaProfile::Snowflake.resolved_key(a, self.tech.split('.').next().unwrap());
                if key != format!("{}.{}", self.input, a.table) {
                    return Err("relation outside pinned Snowflake locations".into());
                }
                None
            };
            if let Some((_, previous)) = selected.insert(scan, (a, mapping)) {
                if mapping.is_some() || previous.is_some() {
                    return Err("ambiguous managed read".into());
                }
            }
        }
        // Old stored formulas have no typed inventory of their own.
        if formulas {
            for b in bindings.iter().filter(|b| b.managed) {
                self.checked_mapping(b, pinned)?;
            }
        }
        let mut out = String::new();
        let mut cursor = 0;
        let mut budget = 4096;
        for read in reads {
            let &(address, mapping) = selected
                .get(&read.scan)
                .ok_or("missing saved read binding")?;
            append(
                &mut out,
                sql.get(cursor..read.start)
                    .ok_or("invalid SQL read range")?,
            )?;
            let name = operand(address, read.batches);
            if sql.get(read.start..read.end) != Some(name.as_str()) {
                return Err("saved SQL and read operand differ".into());
            }
            match mapping {
                None => append(&mut out, &name)?,
                Some(m) => match &m.view {
                    None => append(&mut out, &operand(&m.reader, read.batches))?,
                    Some(view) => {
                        let demand = Demand {
                            all: read.columns.is_none(),
                            names: read.columns.clone().unwrap_or_default(),
                        };
                        let body = self.projection(
                            &m.writer.table,
                            view,
                            read.batches,
                            &demand,
                            &mut Vec::new(),
                            &mut budget,
                        )?;
                        append(&mut out, &body)?;
                    }
                },
            }
            cursor = read.end;
        }
        append(&mut out, &sql[cursor..])?;
        if nested {
            super::scope::isolate(out)
        } else {
            Ok(out)
        }
    }
}

fn operand(address: &Address, batches: bool) -> String {
    if batches {
        table(&address.batches())
    } else {
        table(address)
    }
}
