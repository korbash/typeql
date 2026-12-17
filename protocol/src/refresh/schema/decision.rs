//! The planner and the executor use the same proof at a pinned schema
//! boundary. No observation about a particular batch establishes its type.
use super::*;

impl Definition {
    pub fn schema_changes(
        &self,
        discovery: &Discovery,
        dialect: &str,
    ) -> Result<Vec<SchemaChange>, String> {
        if self.history.is_some() {
            return self.history_changes(discovery, SchemaProfile::try_from(dialect)?);
        }
        require(
            discovery.history.is_none(),
            "unexpected history registry on a v1 plan",
        )?;
        Ok(vec![])
    }
}

pub(super) fn differences(old: &HistorySchema, new: &HistorySchema) -> Vec<String> {
    let mut result = Vec::new();
    if old.address != new.address {
        result.push(format!(
            "input table {}.{} -> {}.{}",
            old.address.database, old.address.table, new.address.database, new.address.table
        ));
    }
    let describe =
        |c: &SchemaColumn| format!("{} {}", c.ty, if c.nullable { "NULL" } else { "NOT NULL" });
    for (name, before) in &old.layout {
        match new.layout.get(name) {
            None => result.push(format!("removed column {name} {}", describe(before))),
            Some(after) if before != after => result.push(format!(
                "changed column {name} {} -> {}",
                describe(before),
                describe(after)
            )),
            _ => {}
        }
    }
    for (name, column) in &new.layout {
        if !old.layout.contains_key(name) {
            result.push(format!("added column {name} {}", describe(column)));
        }
    }
    let render = |mapping: Option<&String>| match mapping {
        Some(name) => format!("column {name}"),
        None => "absent".into(),
    };
    for name in old
        .columns
        .keys()
        .chain(new.columns.keys())
        .collect::<BTreeSet<_>>()
    {
        let (before, after) = (old.columns.get(name), new.columns.get(name));
        if before != after {
            result.push(format!(
                "mapping {name} {} -> {}",
                render(before),
                render(after)
            ));
        }
    }
    result
}

#[cfg(test)]
mod tests;
