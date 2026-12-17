use super::*;

#[test]
fn lossless_native_storage_keeps_numeric_observation_classes() {
    let lossless = |declared: &str, target: &str| SchemaProfile::Sqlite.lossless(declared, target);
    for declared in ["INTEGER", "int", "BIGINT", "INT(8)"] {
        for target in ["int", "bool", "decimal", "double"] {
            assert!(lossless(declared, target));
        }
        assert!(!lossless(declared, "text"));
    }
    for declared in ["REAL", "double precision", "FLOAT"] {
        assert!(lossless(declared, "decimal"));
        assert!(!lossless(declared, "int"));
    }
    for declared in ["TEXT", "varchar(200)", "CLOB"] {
        assert!(lossless(declared, "text"));
        assert!(!lossless(declared, "decimal"));
    }
    for declared in ["", "BLOB", "ANY", "STRING", "NUMERIC", "TEXT(INT)"] {
        for target in ["int", "decimal", "text"] {
            assert!(!lossless(declared, target));
        }
    }
}

#[test]
fn snowflake_requires_exact_carriers() {
    let profile = SchemaProfile::Snowflake;
    assert!(profile.lossless("NUMBER(38,0)", "int"));
    for (declared, target) in [
        ("", "int"),
        ("INTEGER", "int"),
        ("NUMBER(12,0)", "int"),
        ("NUMBER(38,1)", "int"),
        ("NUMBER(38,0)", "double"),
        ("DOUBLE", "decimal"),
        ("VARCHAR", "timestamp"),
        ("TIMESTAMP_NTZ", "timestamp"),
        ("BOOLEAN", "unknown"),
    ] {
        assert!(!profile.lossless(declared, target), "{declared} / {target}");
    }
}

fn history_schema() -> HistorySchema {
    let columns = [
        ("_batch_id", "INTEGER", false),
        ("id", "INTEGER", false),
        ("revision", "INTEGER", false),
        ("PRICE", "REAL", true),
        ("COMMENT", "TEXT", true),
    ]
    .into_iter()
    .map(|(name, ty, nullable)| {
        (
            name.to_owned(),
            SchemaColumn {
                ty: ty.into(),
                nullable,
            },
        )
    })
    .collect();
    HistorySchema {
        version: 1,
        address: Address {
            database: "raw".into(),
            table: "SALES_V2".into(),
        },
        layout: columns,
        columns: [("id", "id"), ("AMOUNT", "PRICE")]
            .into_iter()
            .map(|(name, from)| (name.to_owned(), from.to_owned()))
            .collect(),
    }
}

#[test]
fn changes_report_physical_columns_nullability_and_logical_mappings() {
    let old = history_schema();
    let mut new = old.clone();
    new.layout.remove("COMMENT");
    new.layout.get_mut("PRICE").unwrap().nullable = false;
    new.layout.get_mut("revision").unwrap().ty = "TEXT".into();
    new.columns.remove("AMOUNT");
    let changes = differences(&old, &new).join(" ");
    for part in [
        "COMMENT", "PRICE", "NOT NULL", "revision", "INTEGER", "TEXT", "AMOUNT", "absent",
    ] {
        assert!(changes.contains(part), "{changes}");
    }
}
