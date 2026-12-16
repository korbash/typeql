//! Portable content_hash v2: hash typed cells in bytewise field-name
//! order, then rows, then groups of 4096 sorted row digests, then the
//! ordered group digests. All digests are 64 lowercase ASCII characters.
//! Fixed-width inner hashes frame variable-length values (including NUL).
//! The null marker is outside the alphabet. Empty input hashes the empty
//! string. Only the count and final digest leave the database.
use super::*;

fn cell(name: &str, ty: &str) -> Result<String> {
    let c = quote(name);
    // Hash the carrier shared with SQLite. Use explicit formats, never
    // session display settings or a floating-point epoch conversion.
    let (tag, value) = match ty {
        "DATE" => ("TEXT", format!("TO_VARCHAR({c}, 'YYYY-MM-DD')")),
        "TIME" => ("TEXT", format!("TO_VARCHAR({c}, 'HH24:MI:SS.FF9')")),
        "TIMESTAMP_TZ" => (
            "TEXT",
            format!(
                r#"TO_VARCHAR(CONVERT_TIMEZONE('UTC', {c}), 'YYYY-MM-DD"T"HH24:MI:SS.FF9"Z"')"#
            ),
        ),
        "VARCHAR" => ("TEXT", c),
        "BOOLEAN" => (
            "INTEGER",
            format!("CASE WHEN {c} THEN '1' WHEN NOT {c} THEN '0' END"),
        ),
        "NUMBER(38,0)" => ("INTEGER", format!("TO_VARCHAR({c})")),
        "DECFLOAT" => (ty, format!("TO_VARCHAR({c})")),
        "DOUBLE" => (ty, format!("TO_VARCHAR({c}, 'TME')")),
        // A JSON object has no canonical property order. Never attest
        // unsupported values via an implicit string cast.
        _ => return Err(format!("unsupported Snowflake fingerprint type {ty} for {name}").into()),
    };
    Ok(format!(
        "LOWER(SHA2({} || COALESCE(LOWER(SHA2({value}, 256)), '-'), 256))",
        lit(&format!("{tag}:"))
    ))
}

fn row(layout: &Layout) -> Result<String> {
    if layout.is_empty() {
        return Err("cannot fingerprint a zero-column relation".into());
    }
    let cells = layout
        .iter()
        .map(|(name, col)| cell(name, &col.ty))
        .collect::<Result<Vec<_>>>()?;
    Ok(format!("LOWER(SHA2({}, 256))", cells.join(" || ")))
}

pub(in super::super) fn digest_sql(relation: &str, layout: &Layout) -> Result<String> {
    digest(relation, layout, false)
}

pub(super) fn digest(relation: &str, layout: &Layout, by_batch: bool) -> Result<String> {
    let (key, column, partition, group) = if by_batch {
        (
            r#""_batch_id" AS b, "#,
            "b, ",
            "PARTITION BY b ",
            " GROUP BY b",
        )
    } else {
        ("", "", "", "")
    };
    Ok(format!(
        "SELECT {column}COALESCE(SUM(k),0) AS N,
                LOWER(SHA2(COALESCE(LISTAGG(chunk_hash,'') WITHIN GROUP (ORDER BY idx),''),256)) AS DIGEST
           FROM (
             SELECT {column}idx, COUNT(*) AS k,
                    LOWER(SHA2(LISTAGG(h,'') WITHIN GROUP (ORDER BY h),256)) AS chunk_hash
               FROM (
                 SELECT {column}h, FLOOR((ROW_NUMBER() OVER ({partition}ORDER BY h)-1)/4096) AS idx
                   FROM (SELECT {key}{} AS h FROM {relation})
               ) GROUP BY {column}idx
           ){group}", row(layout)?
    ))
}

// Scan each physical table once, including rows of previously attested
// batches. No unpublished tail participates, even in the digest sort.
pub(super) fn verify(db: &Db, registry: &HistoryRegistry, through: u64) -> Result<()> {
    let mut scans = BTreeMap::new();
    for batch in &registry.batches {
        for part in &batch.parts {
            let format = registry
                .formats
                .get(&part.schema_version)
                .ok_or("missing Snowflake format")?;
            if format.version != part.version {
                return Err(
                    format!("batch {} version differs from SCHEMAS", batch.batch_id).into(),
                );
            }
            let (_, expected) = scans
                .entry(&format.address)
                .or_insert_with(|| (&format.layout, BTreeMap::new()));
            if expected.insert(batch.batch_id, part).is_some() {
                return Err("multiple versions in one physical input table".into());
            }
        }
    }
    for (address, (layout, expected)) in scans {
        let relation = format!(
            r#"{} WHERE "_batch_id" BETWEEN 1 AND {through}"#,
            table(address)
        );
        verify_rows(
            address,
            expected,
            db.query(&digest(&relation, layout, true)?)?,
        )?;
    }
    Ok(())
}

fn verify_rows(
    address: &Address,
    mut expected: BTreeMap<u64, &HistoryPart>,
    rows: Vec<Row>,
) -> Result<()> {
    for row in rows {
        let id = required(&row, 0)?.parse::<u64>()?;
        let part = expected
            .remove(&id)
            .ok_or_else(|| format!("batch {id}: undeclared part in {}", table(address)))?;
        if part.rows != required(&row, 1)?.parse::<u64>()?
            || part.content_hash != required(&row, 2)?
        {
            return Err(format!(
                "batch {id} version {}: rows or content_hash mismatch",
                part.version
            )
            .into());
        }
    }
    // GROUP BY has no row for an explicitly empty part.
    for (id, part) in expected {
        if part.rows != 0
            || part.content_hash
                != "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        {
            return Err(format!(
                "batch {id} version {}: missing part or invalid empty digest",
                part.version
            )
            .into());
        }
    }

    Ok(())
}

/// Compute the manifest fields for a fixture in the current Snowflake schema.
/// The table is one identifier. The layout is the supplier's SCHEMAS JSON.
pub fn fixture_hash_sql(
    table: &str,
    batch: u64,
    layout: &str,
) -> std::result::Result<String, String> {
    let layout = parse_layout(layout).map_err(|e| e.to_string())?;
    digest_sql(
        &format!(r#"{} WHERE "_batch_id"={batch}"#, quote(table)),
        &layout,
    )
    .map_err(|e| e.to_string())
}

pub(in super::super) fn table_fingerprint(db: &Db, address: &Address) -> Result<String> {
    let layout = schema(db, address)?;
    let rows = db.query(&digest_sql(&table(address), &layout)?)?;
    let [result] = rows.as_slice() else {
        return Err("invalid Snowflake table digest result".into());
    };
    let n: u64 = required(result, 0)?.parse()?;
    Ok(fingerprint(&(address, layout, n, required(result, 1)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorted_cells_preserve_precision_and_nulls() {
        let q = fixture_hash_sql(
            "A\"B",
            2,
            r#"{
            "Z":{"type":"TIMESTAMP_TZ(9)","nullable":false},
            "M":{"type":"DECFLOAT","nullable":true},
            "A":{"type":"NUMBER(38,0)","nullable":false}
        }"#,
        )
        .unwrap();
        assert!(q.contains(r#"FROM "A""B" WHERE "_batch_id"=2"#));
        assert!(q.contains(r#"CONVERT_TIMEZONE('UTC', "Z")"#));
        assert!(q.contains(r#"YYYY-MM-DD"T"HH24:MI:SS.FF9"Z""#));
        assert!(q.contains(r#"TO_VARCHAR("M")"#));
        assert!(q.find("'INTEGER:'").unwrap() < q.find("'DECFLOAT:'").unwrap());
        assert!(q.find("'DECFLOAT:'").unwrap() < q.find("'TEXT:'").unwrap());
        assert_eq!(q.matches("'-'").count(), 3);
        assert!(q.contains("LISTAGG(h,'') WITHIN GROUP (ORDER BY h)"));
        assert!(!q.contains("DISTINCT"));
    }

    #[test]
    fn portable_tags_and_block_order() {
        assert!(cell("A", "BOOLEAN")
            .unwrap()
            .contains(r#"CASE WHEN "A" THEN '1' WHEN NOT "A" THEN '0' END"#));
        let q = fixture_hash_sql(
            "V",
            7,
            r#"{
            "_batch_id":{"type":"NUMBER(38,0)","nullable":false},
            "id":{"type":"NUMBER(38,0)","nullable":false},
            "revision":{"type":"NUMBER(38,0)","nullable":false},
            "NOTE":{"type":"VARCHAR","nullable":true}
        }"#,
        )
        .unwrap();
        assert_eq!(q.matches("'INTEGER:'").count(), 3);
        assert_eq!(q.matches("'TEXT:'").count(), 1);
        assert!(q.contains(r#"SHA2("NOTE", 256)"#));
        assert!(q.contains("ROW_NUMBER() OVER (ORDER BY h)-1)/4096"));
        assert!(q.contains("LISTAGG(chunk_hash,'') WITHIN GROUP (ORDER BY idx)"));
    }

    #[test]
    fn verify_empty_nonempty_and_undeclared_parts() {
        let address = Address {
            database: "raw".into(),
            table: "T".into(),
        };
        let empty = HistoryPart {
            version: 1,
            schema_version: 1,
            rows: 0,
            content_hash: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
        };
        let full = HistoryPart {
            version: 1,
            schema_version: 1,
            rows: 2,
            content_hash: "a".repeat(64),
        };
        let verify = |rows| verify_rows(&address, BTreeMap::from([(1, &empty), (2, &full)]), rows);
        let row = |id: &str, n: &str, h: &str| {
            vec![Some(id.to_owned()), Some(n.to_owned()), Some(h.repeat(64))]
        };
        verify(vec![row("2", "2", "a")]).unwrap();
        assert!(verify(vec![]).is_err());
        assert!(verify(vec![row("2", "2", "b")]).is_err());
        assert!(verify(vec![row("2", "1", "a")]).is_err());
        assert!(verify(vec![row("2", "2", "a"), row("3", "2", "a")]).is_err());
    }
}
