//! Inspect the prepared file in one read transaction. No raw database,
//! pending deliveries, execution jobs or initialization are involved.
use super::*;

impl Settings {
    pub(super) fn inspect_release(&self, request: ReleaseRequest) -> Result<AdapterResponse> {
        request.validate()?;
        if request.dialect != "sqlite" {
            return Err("refresh: release profile does not match the SQLite executor".into());
        }
        let database = &request.targets.values().next().unwrap().database;
        if self.scope != request.scope
            || request.targets.values().any(|a| a.database != *database)
            || matches!(database.to_ascii_lowercase().as_str(), "temp" | "main")
        {
            return Err("refresh: release requires one managed database and scope".into());
        }
        let mut db = connection()?;
        db.execute(
            "ATTACH DATABASE ? AS ?",
            params![read_only(&self.path)?, database],
        )?;
        db.execute_batch("PRAGMA query_only = ON")?;
        let tx = db.transaction()?;
        if !storage::exists(&tx, database, "_tq_heads")? {
            return Err("refresh: no managed publications for release".into());
        }

        // Retired targets may keep their history. They cannot masquerade
        // as ordinary reads through a still-published physical address.
        for a in &request.ordinary {
            if a.database.eq_ignore_ascii_case(database) && storage::is_batch_table(&tx, a)? {
                return Err(
                    "refresh: ordinary table overlaps a reserved history batch registry".into(),
                );
            }
            if a.database.eq_ignore_ascii_case(database)
                && tx.query_row(
                    &format!(
                        "SELECT EXISTS(SELECT 1 FROM {}._tq_heads WHERE address=? COLLATE NOCASE)",
                        quote(database)
                    ),
                    [&a.table],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Err("refresh: ordinary table overlaps a managed publication".into());
            }
        }

        let mut heads = Vec::new();
        let mut publications = BTreeMap::new();
        let mut contents = Vec::new();
        for (target, address) in &request.targets {
            let receipt = storage::head(&tx, address, &self.scope)?
                .ok_or_else(|| format!("refresh: missing release head for {target}"))?;
            if receipt.definition.target != *target {
                return Err(format!("refresh: mismatched release head for {target}").into());
            }
            validate_layout(&tx, &receipt.definition)?;
            // Hash typed rows inside SQLite, preserving duplicates and storage
            // classes. A replacement with the same row count changes the pin.
            contents.push(discovery::table_fingerprint(&tx, address)?);
            if receipt.definition.history.is_some() {
                contents.push(discovery::table_fingerprint(&tx, &address.batches())?);
            }
            pins::collect_applied_inputs(&tx, &receipt, &mut publications)?;
            heads.push(receipt);
        }
        let snapshot = ReleaseSnapshot {
            version: VERSION,
            scope: self.scope.clone(),
            request_id: fingerprint(&request),
            pin: fingerprint(&contents),
            heads,
            publications: publications.into_values().collect(),
        };
        request.accept(&snapshot)?;
        Ok(AdapterResponse::Release(snapshot))
    }
}

fn validate_layout(db: &Connection, d: &Definition) -> Result<()> {
    storage::validate(d)?;
    let a = &d.address;
    let strict: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list
          WHERE schema=? AND name=? AND type='table' AND strict=1)",
        [&a.database, &a.table],
        |r| r.get(0),
    )?;
    // ALTER ADD COLUMN can put slots after updated_at and may leave a
    // mandatory slot physically nullable during backfill. Check the values.
    let mut columns = discovery::stored_columns(db, d)?;
    if !strict
        || columns
            .remove("updated_at")
            .is_none_or(|c| c.ty != "INTEGER")
        || columns.len() != d.slots.len()
    {
        return Err(format!("refresh: incompatible table layout for {}", d.target).into());
    }
    let mut nulls = vec!["updated_at IS NULL".to_owned()];
    for slot in &d.slots {
        let ty = storage::affinity(slot)?;
        if columns.remove(&slot.name).is_none_or(|c| c.ty != ty) {
            return Err(format!("refresh: incompatible column {}.{}", d.target, slot.name).into());
        }
        if !slot.nullable {
            nulls.push(format!("{} IS NULL", quote(&slot.name)));
        }
    }
    let state = table(a);
    let invalid: bool = db.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM {state} WHERE {})
                 OR EXISTS(SELECT 1 FROM {state} GROUP BY {} HAVING count(*) > 1)",
            nulls.join(" OR "),
            storage::unique_key(d, ""),
        ),
        [],
        |r| r.get(0),
    )?;
    if invalid {
        return Err(format!(
            "refresh: missing required value or duplicate key in {}",
            d.target
        )
        .into());
    }
    Ok(())
}

impl Settings {
    /// Read the precise release prefix, including all physical columns
    /// and repetitions. The observed digests come directly from the SQL
    /// hash aggregate, independently of the supplier's manifest.
    pub fn history_inputs(
        &self,
        snapshot: &ReleaseSnapshot,
    ) -> std::result::Result<Vec<typeql_core::statistics::HistoryInput>, String> {
        self.read_inputs(snapshot).map_err(|e| e.to_string())
    }

    fn read_inputs(
        &self,
        snapshot: &ReleaseSnapshot,
    ) -> Result<Vec<typeql_core::statistics::HistoryInput>> {
        if self.scope != snapshot.scope {
            return Err("refresh: release scope mismatch".into());
        }
        let mut inputs = BTreeMap::new();
        let mut db = connection()?;
        let mut heads = snapshot
            .heads
            .iter()
            .filter(|h| h.definition.history.is_some())
            .peekable();
        let Some(first) = heads.peek() else {
            return Ok(vec![]);
        };
        let managed = first.definition.address.database.clone();
        db.execute(
            "ATTACH DATABASE ? AS ?",
            params![read_only(&self.path)?, managed],
        )?;
        let raw = self
            .raw
            .as_deref()
            .ok_or("refresh: missing SQLite source")?;
        db.execute(
            "ATTACH DATABASE ? AS ?",
            params![read_only(raw)?, self.registry.database],
        )?;
        let tx = db.transaction()?;
        for head in heads {
            let [source] = head.positions.as_slice() else {
                return Err("refresh: missing history position".into());
            };
            if source.address.database != self.registry.database
                || source.generation != fingerprint(&source.address)
                || Some(&source.address) != head.definition.input.as_ref()
            {
                return Err("refresh: inconsistent history position".into());
            }
            let address = &head.definition.address;
            if address.database != managed {
                return Err("refresh: expected a single managed SQLite database".into());
            }
            // Reset keeps all earlier observations in the relational catalogue.
            // One source prefix cannot prove the other generations' contents.
            let history = head
                .definition
                .history
                .as_ref()
                .ok_or("missing history contract")?;
            let foreign_generation: bool = tx.query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM {} WHERE GENERATION IS NOT ?1)
                         OR EXISTS(SELECT 1 FROM {} WHERE {} IS NOT ?1)",
                    table(&address.batches()),
                    table(address),
                    quote(&history.generation)
                ),
                [&source.generation],
                |row| row.get(0),
            )?;
            if foreign_generation {
                return Err("refresh: SQLite verification requires the authenticated prefixes of all retained history generations, earlier generation evidence is unavailable".into());
            }
            let prefix = discovery::states::discover(
                &tx,
                &self.registry,
                &head.definition,
                discovery::Window {
                    after: 0,
                    through: source.version,
                    recheck: true,
                },
            )?;
            if prefix.registry.batches.last().map(|b| b.batch_id) != Some(source.version) {
                return Err("registry: missing history prefix".into());
            }
            let value = typeql_core::statistics::HistoryInput {
                profile: SchemaProfile::Sqlite,
                source: source.clone(),
                registry: prefix.registry,
                observed: prefix.observed,
            };
            if let Some(prior) = inputs.insert(source.address.clone(), value) {
                if prior.source != *source {
                    return Err("refresh: inconsistent history boundaries".into());
                }
            }
        }
        Ok(inputs.into_values().collect())
    }
}
