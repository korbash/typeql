//! Fingerprint the rows of a table: hash typed cells in bytewise field-name
//! order, then rows, then groups of 4096 sorted row digests, then the
//! ordered group digests. All digests are 64 lowercase ASCII characters.
//! Fixed-width inner hashes frame variable-length values (including NUL).
//! The null marker is outside the alphabet. Empty input hashes the empty
//! string. Only the count and final digest leave the database.
use super::*;

fn cell(name: &str, ty: &str) -> Result<String> {
    let c = quote(name);
    // Use explicit formats, never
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
        // Document contents are outside the digest. Layout, row count,
        // multiplicity and every scalar cell are still covered.
        .filter(|(_, col)| !matches!(col.ty.as_str(), "VARIANT" | "ARRAY" | "OBJECT"))
        .map(|(name, col)| cell(name, &col.ty))
        .collect::<Result<Vec<_>>>()?;
    let payload = if cells.is_empty() {
        "''".to_owned()
    } else {
        cells.join(" || ")
    };
    Ok(format!("LOWER(SHA2({payload}, 256))"))
}

pub(in super::super) fn digest_sql(relation: &str, layout: &Layout) -> Result<String> {
    Ok(format!(
        "SELECT COALESCE(SUM(k),0) AS N,
                LOWER(SHA2(COALESCE(LISTAGG(chunk_hash,'') WITHIN GROUP (ORDER BY idx),''),256)) AS DIGEST
           FROM (
             SELECT idx, COUNT(*) AS k,
                    LOWER(SHA2(LISTAGG(h,'') WITHIN GROUP (ORDER BY h),256)) AS chunk_hash
               FROM (
                 SELECT h, FLOOR((ROW_NUMBER() OVER (ORDER BY h)-1)/4096) AS idx
                   FROM (SELECT {} AS h FROM {relation})
               ) GROUP BY idx
           )", row(layout)?
    ))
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

    fn columns(fields: &[(&str, &str)]) -> Layout {
        fields
            .iter()
            .map(|(name, ty)| {
                let ty = ty.to_string();
                (name.to_string(), InputColumn { ty, nullable: true })
            })
            .collect()
    }

    #[test]
    fn documents_do_not_affect_scalar_digests_or_multiplicity() {
        let scalar = columns(&[("id", "NUMBER(38,0)")]);
        let mixed = columns(&[
            ("id", "NUMBER(38,0)"),
            ("DOC", "VARIANT"),
            ("X", "OBJECT"),
            ("Y", "ARRAY"),
        ]);
        assert_eq!(
            digest_sql("T", &scalar).unwrap(),
            digest_sql("T", &mixed).unwrap()
        );
        assert_eq!(row(&columns(&[("D", "VARIANT")])).unwrap(), "LOWER(SHA2('', 256))");
    }

    #[test]
    fn sorted_cells_preserve_precision_and_nulls() {
        let q = digest_sql(
            "T",
            &columns(&[
                ("Z", "TIMESTAMP_TZ"),
                ("M", "DECFLOAT"),
                ("A", "NUMBER(38,0)"),
            ]),
        )
        .unwrap();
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
        let q = digest_sql(
            "V",
            &columns(&[
                ("_batch_id", "NUMBER(38,0)"),
                ("id", "NUMBER(38,0)"),
                ("revision", "NUMBER(38,0)"),
                ("NOTE", "VARCHAR"),
            ]),
        )
        .unwrap();
        assert_eq!(q.matches("'INTEGER:'").count(), 3);
        assert_eq!(q.matches("'TEXT:'").count(), 1);
        assert!(q.contains(r#"SHA2("NOTE", 256)"#));
        assert!(q.contains("ROW_NUMBER() OVER (ORDER BY h)-1)/4096"));
        assert!(q.contains("LISTAGG(chunk_hash,'') WITHIN GROUP (ORDER BY idx)"));
    }
}
