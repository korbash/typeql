//! SCHEMAS records the supplier's physical layouts independently of the
//! consumer. Attest every physical column here, including unread payload.
//! The protocol checks the mapping against the contract during planning.
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(untagged)]
enum Field {
    Column(String),
    Version(i64),
    Null,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Column {
    #[serde(rename = "type")]
    ty: String,
    nullable: bool,
}

// serde_json's ordinary map decoder silently keeps the last duplicate.
pub(super) fn unique<T: serde::de::DeserializeOwned>(
    json: &str,
) -> serde_json::Result<BTreeMap<String, T>> {
    struct Fields<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Fields<T> {
        type Value = BTreeMap<String, T>;

        fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
            out.write_str("a mapping of delivery columns")
        }

        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> std::result::Result<Self::Value, M::Error> {
            let mut fields = BTreeMap::new();
            while let Some((name, field)) = map.next_entry()? {
                if fields.insert(name, field).is_some() {
                    return Err(serde::de::Error::custom("duplicate delivery column"));
                }
            }
            Ok(fields)
        }
    }
    use serde::Deserializer;
    let mut decoder = serde_json::Deserializer::from_str(json);
    let fields = decoder.deserialize_map(Fields::<T>(std::marker::PhantomData))?;
    decoder.end()?;
    Ok(fields)
}

pub(super) struct Format {
    pub wire: InputSchema,
    pub columns: Schema,
    pub digest: Option<String>,
    pub invalid_key: String,
    pub accepts_legacy: bool,
}

pub(super) fn versioned(db: &Connection, registry: &Address) -> Result<bool> {
    let mut fields = names(&schema(db, registry)?);
    let versioned = fields.remove("schema_version");
    if fields
        != [
            "source",
            "batch_id",
            "kind",
            "breaking",
            "rows",
            "published_at",
        ]
        .map(String::from)
        .into()
    {
        return Err("registry: invalid BATCHES schema".into());
    }
    if versioned {
        let schemas = Address {
            database: registry.database.clone(),
            table: "SCHEMAS".into(),
        };
        if !storage::exists(db, &schemas.database, &schemas.table)? {
            return Err("registry: missing schema registry SCHEMAS".into());
        }
        if names(&schema(db, &schemas)?)
            != [
                "source",
                "schema_version",
                "input_table",
                "columns",
                "layout",
            ]
            .map(String::from)
            .into()
        {
            return Err("registry: invalid SCHEMAS registry".into());
        }
    }
    Ok(versioned)
}

pub(super) fn check_layout(
    layout: &str,
    physical: &Physical,
    source: &str,
    version: u64,
) -> Result<()> {
    let layout = unique::<Column>(layout).map_err(|_| "registry: invalid SCHEMAS layout")?;
    if layout.len() != physical.layout.len()
        || !layout.iter().all(|(name, col)| {
            physical
                .layout
                .get(name)
                .is_some_and(|actual| actual.ty == col.ty && actual.nullable == col.nullable)
        })
    {
        return Err(format!(
            "registry: physical layout differs from SCHEMAS for {source} version {version}"
        )
        .into());
    }
    Ok(())
}

/// Read selected descriptions in one pass. NOCASE also detects aliases, but
/// the supplier's ordinary BINARY primary key cannot serve a NOCASE lookup
/// per version. Pass one typed set rather than generating a parameter list.
pub(super) fn load(
    db: &Connection,
    d: &Definition,
    versions: Option<&BTreeSet<u64>>,
) -> Result<BTreeMap<u64, Format>> {
    let input = d.input.as_ref().ok_or("registry: missing input address")?;
    let Some(versions) = versions else {
        // The accepted direct layout is fixed by the physical table. Added
        // slots must not enter its original mapping or change its digest.
        let physical = inspect(db, input)?;
        let actual = names(&physical.ordered);
        let fields = d
            .slots
            .iter()
            .filter(|s| actual.contains(&s.name.to_ascii_lowercase()))
            .map(|s| (s.name.clone(), SchemaField::Column(s.name.clone())))
            .collect();
        let direct = Format::new(d, 1, input.clone(), physical, fields, true)?;
        return Ok(BTreeMap::from([(1, direct)]));
    };
    let source = format!("{}.{}", input.database, input.table);
    let mut query = db.prepare(&format!(
        "SELECT source, schema_version, input_table, columns, layout FROM {}.SCHEMAS
         WHERE source COLLATE NOCASE = ?1 AND schema_version IN (SELECT value FROM json_each(?2))",
        quote(&input.database)
    ))?;
    let mut rows = query.query(params![source, serde_json::to_string(versions)?])?;
    let mut formats = BTreeMap::new();
    let mut schemas = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let version: u64 = row.get(1).map_err(|_| "registry: invalid schema_version")?;
        if row.get::<_, String>(0)? != source || !versions.contains(&version) {
            return Err("registry: invalid schema source or version".into());
        }
        let table: String = row
            .get(2)
            .map_err(|_| "registry: invalid schema input_table")?;
        if table.is_empty() || table.contains('\0') || formats.contains_key(&version) {
            return Err("registry: invalid or duplicate schema".into());
        }
        let address = Address {
            database: input.database.clone(),
            table,
        };
        let physical = match schemas.entry(address.clone()) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => e.insert(inspect(db, &address)?),
        };
        let invalid = "registry: invalid SCHEMAS layout";
        check_layout(
            &row.get::<_, String>(4).map_err(|_| invalid)?,
            physical,
            &source,
            version,
        )?;
        let invalid = "registry: invalid SCHEMAS column mapping";
        let fields = unique::<Field>(&row.get::<_, String>(3).map_err(|_| invalid)?)
            .map_err(|_| invalid)?
            .into_iter()
            .map(|(name, field)| {
                (
                    name,
                    match field {
                        Field::Column(col) => SchemaField::Column(col),
                        Field::Version(n) => SchemaField::Version(n),
                        Field::Null => SchemaField::Null,
                    },
                )
            })
            .collect();
        formats.insert(
            version,
            Format::new(d, version, address, physical.clone(), fields, false)?,
        );
    }
    if let Some(version) = versions.iter().find(|&v| !formats.contains_key(v)) {
        return Err(format!("registry: missing schema {version} for {source}").into());
    }
    Ok(formats)
}

impl Format {
    fn new(
        d: &Definition,
        version: u64,
        address: Address,
        physical: Physical,
        fields: BTreeMap<String, SchemaField>,
        direct: bool,
    ) -> Result<Self> {
        let input = d.input.as_ref().ok_or("registry: missing input address")?;
        let actual = names(&physical.ordered);
        let mut required = BTreeSet::from(["_batch_id", "_seq", "_op"].map(String::from));
        if !required.is_subset(&actual) {
            return Err("registry: missing _batch_id, _seq or _op".into());
        }
        if actual.contains("_updated_at") {
            required.insert("_updated_at".into());
        }
        let mut invalid_key = String::new();
        let mut keys = d.key.iter().collect::<BTreeSet<_>>();
        if keys.len() != d.key.len() {
            return Err("registry: duplicate key column".into());
        }
        for slot in &d.slots {
            let name = &slot.name;
            let lower = name.to_ascii_lowercase();
            if matches!(lower.as_str(), "_updated_at" | "updated_at") || !required.insert(lower) {
                return Err("registry: reserved or duplicate SQLite column".into());
            }
            // Discovery can report a missing mapping to the planner. Never
            // emit a reference to a nonexistent column during that scan.
            if keys.remove(name) && (d.is_scalar_key() || !slot.nullable) {
                if let Some(SchemaField::Column(col)) = fields.get(name) {
                    if actual.contains(&col.to_ascii_lowercase()) {
                        invalid_key.push_str(&format!(" OR r.{} IS NULL", quote(col)));
                    }
                }
            }
        }
        if !keys.is_empty()
            || (direct
                && (!actual.is_subset(&required) || (d.fact.is_none() && actual != required)))
        {
            return Err("registry: raw columns do not match the definition".into());
        }
        // Only a registered exact reproduction of the old, direct non-fact
        // layout can be compared with its original six-column ledger entry.
        let accepts_legacy = d.fact.is_none()
            && version == 1
            && &address == input
            && actual == required
            && fields.len() == d.slots.len()
            && d.slots.iter().all(
                |s| matches!(fields.get(&s.name), Some(SchemaField::Column(col)) if col == &s.name),
            );
        let wire = InputSchema {
            address,
            columns: physical.layout,
            fields,
        };
        let digest = (!direct || d.fact.is_some()).then(|| wire.fingerprint(input, version));
        Ok(Self {
            wire,
            columns: physical.ordered,
            digest,
            invalid_key,
            accepts_legacy,
        })
    }

    /// Rechecking immutable history is the sole exception to complete
    /// mappings. Migrations fill old rows using a proven copy or NULL.
    pub fn check_history(&self, d: &Definition) -> Result<()> {
        for slot in &d.slots {
            if self.wire.fields.contains_key(&slot.name)
                || d.fact.as_ref().is_some_and(|f| f.ingested_at == slot.name)
            {
                continue;
            }
            if d.key.contains(&slot.name)
                || !(slot.nullable
                    || d.slots.iter().any(|source| {
                        self.wire.fields.contains_key(&source.name)
                            && d.same_fact_value(source, slot)
                    }))
            {
                return Err(
                    format!("registry: missing historical source for {}", slot.name).into(),
                );
            }
        }
        Ok(())
    }

    pub fn select(&self, d: &Definition, direct: bool, batch_id: u64) -> Result<String> {
        d.validate_input_schema(&self.wire, direct, SchemaProfile::Sqlite)?;
        let mut projection = String::from("r._batch_id, r._seq, r._op");
        for slot in &d.slots {
            if d.fact.as_ref().is_some_and(|f| f.ingested_at == slot.name) {
                continue;
            }
            let expr = match self
                .wire
                .fields
                .get(&slot.name)
                .ok_or("registry: missing mapping")?
            {
                SchemaField::Column(col) => format!("r.{}", quote(col)),
                SchemaField::Version(n) => n.to_string(),
                SchemaField::Null => "NULL".into(),
            };
            projection.push_str(&format!(", {expr} AS {}", quote(&slot.name)));
        }
        Ok(format!(
            "SELECT {projection} FROM {} AS r WHERE r._batch_id = {batch_id}",
            table(&self.wire.address)
        ))
    }
}
