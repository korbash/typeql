use super::super::{check_addresses, check_companions, registry};
use super::{Archives, Db, DbResult, HistoryInput, ReleaseSnapshot};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{fingerprint, SchemaProfile};

const PROFILE: SchemaProfile = SchemaProfile::Snowflake;

pub(super) fn read(
    db: &Db,
    snapshot: &ReleaseSnapshot,
    mut archives: Archives,
) -> DbResult<Vec<HistoryInput>> {
    let targets = snapshot
        .heads
        .iter()
        .map(|h| PROFILE.resolved_key(&h.definition.address, &db.database))
        .collect::<BTreeSet<_>>();
    let mut inputs = BTreeMap::new();
    let mut checked = false;
    for head in snapshot
        .heads
        .iter()
        .filter(|h| h.definition.history.is_some())
    {
        let d = &head.definition;
        let [source] = head.positions.as_slice() else {
            return Err("data tests: expected a single history source".into());
        };
        if d.input.as_ref() != Some(&source.address)
            || source.generation != fingerprint(&source.address)
            || source.version == 0
        {
            return Err("data tests: inconsistent Snowflake source position".into());
        }
        let generations = archives
            .remove(&d.address)
            .ok_or("missing history archive")?;
        if generations.get(&source.address).map(|p| &p.0) != Some(source) {
            return Err("data tests: missing active generation".into());
        }
        for (address, (source, accepted)) in &generations {
            let mut prior = d.clone();
            prior.input = Some(address.clone());
            if !checked {
                registry::check_registry(db)?;
                checked = true;
            }
            let batches = registry::prefix(db, &prior, source)?;
            prior.validate_prefix(source, &batches)?;
            if accepted.len() != batches.len()
                || batches
                    .iter()
                    .any(|b| accepted.get(&b.batch_id) != Some(b))
            {
                return Err("data tests: deliveries differ from the accepted archive".into());
            }
            let managed = snapshot.heads.iter().map(|h| &h.definition);
            check_addresses(db, managed.clone().map(|d| &d.address).chain([address]))?;
            check_companions(&db.database, managed, [address])?;
            if targets.contains(&PROFILE.resolved_key(address, &db.database)) {
                return Err("data tests: a history input aliases a managed target".into());
            }
            let value = HistoryInput {
                profile: PROFILE,
                family: d.input.clone().filter(|a| a != address),
                source: source.clone(),
                batches,
            };
            if let Some(prior) = inputs.insert(source.address.clone(), value) {
                if prior.source != *source {
                    return Err("data tests: inconsistent source boundaries".into());
                }
            }
        }
    }
    Ok(inputs.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::super::inputs;
    use super::*;
    use typeql_protocol::refresh::{Address, Batch, HistoryContract, Position, Slot};

    #[test]
    fn a_registry_prefix_must_equal_the_archive_of_accepted_deliveries() {
        let (_, mut receipt) = inputs::tests::publication();
        let input = Address {
            database: "raw".into(),
            table: "S".into(),
        };
        let source = Position {
            generation: fingerprint(&input),
            address: input.clone(),
            version: 1,
        };
        let d = &mut receipt.definition;
        d.input = Some(input.clone());
        d.key = vec!["id".into(), "revision".into()];
        d.slots = ["id", "revision", "B", "G", "V"]
            .map(|name| Slot {
                name: name.into(),
                ty: if name == "G" { "text" } else { "int" }.into(),
                nullable: name == "V",
                formula: name.into(),
            })
            .to_vec();
        d.history = Some(HistoryContract {
            family: false,
            targets: Vec::new(),
            identity: "family".into(),
            key: vec!["id".into()],
            revision: "revision".into(),
            batch_id: "B".into(),
            generation: "G".into(),
            version: "V".into(),
            branches: [(1, BTreeMap::new())].into(),
            branch_formulas: [(1, BTreeMap::new())].into(),
            decoding: "in declaration order".into(),
        });
        receipt.positions = vec![source.clone()];
        let snapshot = ReleaseSnapshot {
            version: receipt.version,
            scope: receipt.scope.clone(),
            request_id: "check".into(),
            pin: "cut".into(),
            heads: vec![receipt.clone()],
            publications: vec![],
        };
        let run = |registered: &'static str| {
            let db = Db::mock(
                receipt.scope.clone(),
                Box::new(move |sql| {
                    let columns = |fields: &[(&str, &str)]| {
                        fields
                            .iter()
                            .map(|(name, ty)| {
                                let nullable = if *name == "params" { "Y" } else { "N" };
                                [*name, *ty, "COLUMN", nullable]
                                    .map(|s| Some(s.to_owned()))
                                    .to_vec()
                            })
                            .collect()
                    };
                    if sql.starts_with("DESCRIBE TABLE ") && sql.contains("BATCHES") {
                        return Ok(columns(registry::BATCHES));
                    }
                    if sql.starts_with("DESCRIBE TABLE ") {
                        return Ok(columns(&[
                            ("_batch_id", "NUMBER(38,0)"),
                            ("id", "NUMBER(38,0)"),
                            ("revision", "NUMBER(38,0)"),
                            ("version", "NUMBER(38,0)"),
                            ("params", "VARIANT"),
                        ]));
                    }
                    if sql.starts_with("SELECT SOURCE,BATCH_ID") {
                        return Ok(vec![["raw.S", "1", "false", "20000000000", registered]
                            .map(|s| Some(s.to_owned()))
                            .to_vec()]);
                    }
                    Ok(vec![])
                }),
            );
            let batch = Batch::registered(&input, 1, false, 20, 0, 3);
            let accepted = BTreeMap::from([(1, batch)]);
            let generations = BTreeMap::from([(input.clone(), (source.clone(), accepted))]);
            let archives = [(receipt.definition.address.clone(), generations)].into();
            read(&db, &snapshot, archives)
        };
        let inputs = run("3").unwrap();
        assert_eq!(inputs[0].batches.len(), 1);
        let changed = run("4").unwrap_err().to_string();
        assert!(changed.contains("accepted archive"), "{changed}");
    }
}
