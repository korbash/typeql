//! SCHEMAS is supplier metadata. The planner owns compatibility decisions.
//! Here we attest physical names, nullability and types, even for unused
//! fields, and reject ambiguous table ownership before scanning a part.
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Column {
    #[serde(rename = "type")]
    ty: String,
    nullable: bool,
}

// Ordinary serde map decoding keeps only the last value of a repeated key.
pub(in super::super) fn unique<T: serde::de::DeserializeOwned>(
    json: &str,
) -> Result<BTreeMap<String, T>> {
    struct Fields<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Fields<T> {
        type Value = BTreeMap<String, T>;
        fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
            out.write_str("a mapping of Snowflake delivery columns")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> std::result::Result<Self::Value, M::Error> {
            let mut fields = BTreeMap::new();
            while let Some((name, field)) = map.next_entry::<String, T>()? {
                if name.trim().is_empty()
                    || name.contains('\0')
                    || fields.insert(name, field).is_some()
                {
                    return Err(serde::de::Error::custom(
                        "invalid or duplicate delivery column",
                    ));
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

// DESCRIBE emits widths even for default declarations. Preserve narrower
// numbers, timestamps and strings, so they cannot silently attest full width.
fn canonical(ty: &str) -> String {
    match ty.trim().to_ascii_uppercase().as_str() {
        "NUMBER" | "INT" | "INTEGER" | "BIGINT" | "NUMBER(38, 0)" => "NUMBER(38,0)",
        "TIMESTAMP_TZ(9)" => "TIMESTAMP_TZ",
        "TIME(9)" => "TIME",
        "VARCHAR(16777216)" | "TEXT" | "STRING" => "VARCHAR",
        "FLOAT" | "REAL" | "DOUBLE PRECISION" => "DOUBLE",
        "DECFLOAT(38)" => "DECFLOAT",
        other => other,
    }
    .to_owned()
}

pub(in super::super) fn parse_layout(json: &str) -> Result<Layout> {
    Ok(unique::<Column>(json)?
        .into_iter()
        .map(|(name, col)| {
            (
                name,
                SchemaColumn {
                    ty: canonical(&col.ty),
                    nullable: col.nullable,
                },
            )
        })
        .collect())
}

pub(in super::super) fn schema(db: &Db, address: &Address) -> Result<Layout> {
    let mut layout = Layout::new();
    for row in db.query(&format!("DESCRIBE TABLE {}", table(address)))? {
        let name = required(&row, 0)?;
        let ty = canonical(required(&row, 1)?);
        if required(&row, 2)? != "COLUMN" {
            return Err("unsupported Snowflake column kind".into());
        }
        let nullable = match required(&row, 3)? {
            "Y" => true,
            "N" => false,
            _ => return Err("invalid Snowflake column nullability".into()),
        };
        if layout
            .insert(name.into(), SchemaColumn { ty, nullable })
            .is_some()
        {
            return Err("duplicate Snowflake column".into());
        }
    }
    if layout.is_empty() {
        return Err("missing Snowflake input table".into());
    }
    Ok(layout)
}

pub(super) fn schemas(db: &Db) -> Address {
    Address {
        database: db.registry.database.clone(),
        table: "SCHEMAS".into(),
    }
}

pub(in super::super) const REGISTRIES: [(&str, &[(&str, &str)]); 2] = [
    (
        "BATCHES",
        &[
            ("SOURCE", "VARCHAR"),
            ("BATCH_ID", "NUMBER(38,0)"),
            ("BREAKING", "BOOLEAN"),
            ("PUBLISHED_AT", "TIMESTAMP_TZ"),
            ("ROWS", "NUMBER(38,0)"),
            ("CONTENT_HASH", "VARCHAR"),
        ],
    ),
    (
        "SCHEMAS",
        &[
            ("SOURCE", "VARCHAR"),
            ("SCHEMA_VERSION", "NUMBER(38,0)"),
            ("VERSION", "NUMBER(38,0)"),
            ("INPUT_TABLE", "VARCHAR"),
            ("LAYOUT", "VARCHAR"),
            ("COLUMNS", "VARCHAR"),
        ],
    ),
];

pub(super) fn check_registries(db: &Db) -> Result<Address> {
    let schemas = schemas(db);
    for (address, (_, fields)) in [&db.registry, &schemas].into_iter().zip(REGISTRIES) {
        let layout = schema(db, address)?;
        // Old input registries can keep historical hashes. In trusted mode
        // new rows omit this column, so it may be absent or nullable.
        let optional = db.trusted && address == &db.registry;
        let absent = optional && !layout.contains_key("CONTENT_HASH");
        if layout.len() + usize::from(absent) != fields.len()
            || !fields.iter().all(|(name, ty)| {
                if optional && *name == "CONTENT_HASH" {
                    return layout.get(*name).is_none_or(|c| c.ty == *ty && c.nullable);
                }
                layout.get(*name).is_some_and(|c| c.ty == *ty)
            })
        {
            return Err(format!(
                "invalid history v{HISTORY_VERSION} {} registry layout",
                address.table
            )
            .into());
        }
    }
    Ok(schemas)
}

pub(super) fn load(
    db: &Db,
    target: Option<&Address>,
    schemas: &Address,
    source: &str,
    input: &Address,
    batches: &[HistoryBatch],
) -> Result<BTreeMap<u64, HistorySchema>> {
    let selected: BTreeSet<_> = batches
        .iter()
        .flat_map(|b| b.parts.iter().map(|part| part.schema_version))
        .collect();
    load_selected(db, target, schemas, source, input, &selected)
}

pub(super) fn load_selected(
    db: &Db,
    target: Option<&Address>,
    schemas: &Address,
    source: &str,
    input: &Address,
    selected: &BTreeSet<u64>,
) -> Result<BTreeMap<u64, HistorySchema>> {
    let mut layouts = BTreeMap::new();
    let mut formats = BTreeMap::new();
    // Only fetch selected formats. A later delivery may rely on a new
    // carrier or branch that this consumer cannot yet interpret.
    // An INPUT_TABLE is a single identifier relative to the source
    // schema. Keep that schema even for ("DB", "S.T") address splits.
    let (namespace, _) = source.rsplit_once('.').ok_or("missing source schema")?;
    let canonical = SchemaProfile::Snowflake.resolved_key(input, &db.database);
    let (physical, _) = canonical
        .rsplit_once('.')
        .ok_or("missing resolved schema")?;
    let request = format!(
        "WITH registered AS (
           SELECT *, REGEXP_REPLACE(SOURCE,'[.][^.]+$','') AS ns FROM {}
         )
         SELECT s.SCHEMA_VERSION,s.VERSION,s.INPUT_TABLE,s.LAYOUT,s.\"COLUMNS\",
                IFF(other.INPUT_TABLE IS NULL,0,1)
         FROM registered s LEFT JOIN registered other
           ON other.INPUT_TABLE=s.INPUT_TABLE
          AND IFF(CONTAINS(other.ns,'.'),other.ns,{} || '.' || other.ns)={}
          AND (other.SOURCE IS DISTINCT FROM s.SOURCE OR other.SCHEMA_VERSION IS DISTINCT FROM s.SCHEMA_VERSION)
         WHERE s.SOURCE={} {}",
        table(schemas),
        lit(&db.database),
        lit(physical),
        lit(source),
if selected.is_empty(){String::new()}else{format!(" AND s.SCHEMA_VERSION IN ({})",selected.iter().map(u64::to_string).collect::<Vec<_>>().join(","))}
    );
    for row in db.query(&request)? {
        let schema_version = required(&row, 0)?.parse::<u64>()?;
        let version = required(&row, 1)?.parse::<u64>()?;
        let name = required(&row, 2)?;
        if name.trim().is_empty()
            || name.contains(['.', '\0'])
            || required(&row, 5)? != "0"
            || formats.contains_key(&schema_version)
            || !selected.is_empty() && !selected.contains(&schema_version)
        {
            return Err(format!("ambiguous SCHEMAS entry {schema_version} for {source}").into());
        }
        let address = Address {
            database: namespace.to_owned(),
            table: name.into(),
        };
        let profile = SchemaProfile::Snowflake;
        if target.is_some_and(|target| {
            profile.resolved_key(&address, &db.database)
                == profile.resolved_key(target, &db.database)
        }) {
            return Err("Snowflake input table aliases the refresh target".into());
        }
        let layout = parse_layout(required(&row, 3)?)?;
        let columns = unique::<String>(required(&row, 4)?)?;
        if !layouts.contains_key(&address) {
            layouts.insert(address.clone(), schema(db, &address)?);
        }
        if layouts[&address] != layout {
            return Err(format!(
                "physical layout differs from SCHEMAS for {source} format {schema_version}"
            )
            .into());
        }
        let schema = HistorySchema {
            version,
            address,
            layout,
            columns,
        };
        schema.validate_state_columns()?;
        formats.insert(schema_version, schema);
    }
    if formats.is_empty() || !selected.is_empty() && formats.len() != selected.len() {
        return Err(format!("missing SCHEMAS format for {source}").into());
    }
    Ok(formats)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_layout_and_names() {
        assert_eq!(canonical("TIMESTAMP_TZ(9)"), "TIMESTAMP_TZ");
        assert_ne!(canonical("TIMESTAMP_TZ(6)"), "TIMESTAMP_TZ");
        assert_ne!(canonical("NUMBER(37,0)"), "NUMBER(38,0)");
        assert_ne!(canonical("DECFLOAT(37)"), "DECFLOAT");
        let fields = unique::<String>(r#"{"x":"ID","X":"id"}"#).unwrap();
        assert_eq!(fields.len(), 2);
        for bad in [
            r#"{"x":"a","x":"b"}"#,
            r#"{"x":null}"#,
            r#"{"x":1}"#,
            r#"{} trailing"#,
        ] {
            assert!(unique::<String>(bad).is_err());
        }
    }
}
