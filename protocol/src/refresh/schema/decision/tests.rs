use super::*;

#[test]
fn lossless_native_storage_keeps_numeric_observation_classes() {
    let lossless =
        |declared: &str, target: &str| SchemaProfile::Sqlite.lossless(declared, false, target);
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

fn schema() -> InputSchema {
    let columns = [
        ("_batch_id", "INTEGER"),
        ("_seq", "INTEGER"),
        ("_op", "TEXT"),
        ("ORDER_NO", "INTEGER"),
        ("REV", "INTEGER"),
        ("PRICE", "REAL"),
        ("COMMENT", "TEXT"),
    ]
    .into_iter()
    .map(|(name, ty)| {
        (
            name.to_owned(),
            SchemaColumn {
                ty: ty.into(),
                nullable: true,
            },
        )
    })
    .collect();
    let fields = [("ID", "ORDER_NO"), ("VERSION", "REV"), ("AMOUNT", "PRICE")]
        .into_iter()
        .map(|(name, from)| (name.to_owned(), SchemaField::Column(from.into())))
        .collect();
    InputSchema {
        address: Address {
            database: "raw".into(),
            table: "SALES_V2".into(),
        },
        columns,
        fields,
    }
}

fn source() -> Definition {
    let slots = [
        ("ID", "int", false),
        ("VERSION", "int", false),
        ("AMOUNT", "decimal", true),
        ("ARRIVAL", "timestamp", false),
    ]
    .into_iter()
    .map(|(name, ty, nullable)| Slot {
        name: name.into(),
        ty: ty.into(),
        nullable,
        formula: name.into(),
    })
    .collect();
    Definition {
        history: None,
        target: "dwh.SALES".into(),
        refresh_semantics: Some(RefreshSemantics::V2),
        address: Address {
            database: "dwh".into(),
            table: "SALES".into(),
        },
        key: vec!["ID".into()],
        fixed_key_role: None,
        key_proof: None,
        single_row: None,
        domain: "sales".into(),
        slots,
        contract: "immutable price".into(),
        catalogs: Default::default(),
        input: Some(Address {
            database: "raw".into(),
            table: "SALES".into(),
        }),
        on_schema_change: SchemaPolicy::Compatible,
        fact: Some(FactContract {
            fixed: None,
            identity: "sale".into(),
            key: vec!["ID".into()],
            version: "VERSION".into(),
            ingested_at: "ARRIVAL".into(),
            properties: Default::default(),
            declarations: Default::default(),
        }),
        mode: Mode::Ingest,
        every: None,
        max_lag: None,
    }
}

#[test]
fn snowflake_requires_typed_columns_and_exact_quoted_names() {
    let profile = SchemaProfile::try_from("snowflake").unwrap();
    let d = source();
    let mut layout = schema();
    for (name, column) in &mut layout.columns {
        column.ty = match name.as_str() {
            "PRICE" => "DECFLOAT",
            "_op" | "COMMENT" => "VARCHAR",
            _ => "NUMBER(38,0)",
        }
        .into();
    }
    d.validate_input_schema(&layout, false, profile).unwrap();
    let price = layout.columns["PRICE"].clone();
    layout.columns.insert("price".into(), price);
    d.validate_input_schema(&layout, false, profile).unwrap();
    layout.columns.remove("PRICE");
    let error = d
        .validate_input_schema(&layout, false, profile)
        .unwrap_err();
    assert!(error.contains("missing raw column PRICE"), "{error}");

    for direct in [true, false] {
        assert!(d.validate_input_schema(&schema(), direct, profile).is_err());
        for (declared, target) in [
            ("", "int"),
            ("INTEGER", "int"),
            ("NUMBER(38,1)", "int"),
            ("NUMBER(38,0)", "double"),
            ("DOUBLE", "decimal"),
            ("VARCHAR", "timestamp"),
            ("TIMESTAMP_NTZ", "timestamp"),
            ("BOOLEAN", "unknown"),
        ] {
            assert!(
                !profile.lossless(declared, direct, target),
                "{declared} / {target}"
            );
        }
    }
}

#[test]
fn mappings_cover_every_slot_but_never_supply_arrival_time() {
    let d = source();
    // Physical NULL remains possible in a delete. An update must still
    // supply every required field. Unmapped COMMENT is harmless.
    d.validate_input_schema(&schema(), false, SchemaProfile::Sqlite)
        .unwrap();
    for missing in ["ID", "VERSION", "AMOUNT"] {
        let mut s = schema();
        s.fields.remove(missing);
        assert!(d
            .validate_input_schema(&s, false, SchemaProfile::Sqlite)
            .unwrap_err()
            .contains(missing));
    }
    let mut s = schema();
    s.fields.insert("VERSION".into(), SchemaField::Version(1));
    s.fields.insert("AMOUNT".into(), SchemaField::Null);
    d.validate_input_schema(&s, false, SchemaProfile::Sqlite)
        .unwrap();
    for (name, invalid) in [
        ("VERSION", SchemaField::Version(0)),
        ("ID", SchemaField::Null),
        ("ID", SchemaField::Column("missing".into())),
        ("ID", SchemaField::Column("_seq".into())),
        ("ARRIVAL", SchemaField::Column("COMMENT".into())),
    ] {
        let mut copy = s.clone();
        copy.fields.insert(name.into(), invalid);
        assert!(d
            .validate_input_schema(&copy, false, SchemaProfile::Sqlite)
            .is_err());
    }
    for name in ["_batch_id", "_op", "_seq", "PRICE", "REV", "ORDER_NO"] {
        let mut s = schema();
        s.columns.remove(name);
        assert!(d
            .validate_input_schema(&s, false, SchemaProfile::Sqlite)
            .unwrap_err()
            .contains(name));
    }
}

#[test]
fn nullable_fact_key_roles_need_observed_values_even_under_a_separate_row_key() {
    let mut definition = source();
    definition.key = vec!["CODE".into()];
    definition.fact.as_mut().unwrap().key = vec!["ID".into(), "PART".into()];
    let mut layout = schema();
    for (name, nullable) in [("CODE", false), ("PART", true)] {
        definition.slots.push(Slot {
            name: name.into(),
            ty: "int".into(),
            nullable,
            formula: name.into(),
        });
        layout.columns.insert(
            name.into(),
            SchemaColumn {
                ty: "INTEGER".into(),
                nullable,
            },
        );
        layout
            .fields
            .insert(name.into(), SchemaField::Column(name.to_ascii_lowercase()));
    }
    // The role is present, and an individual row may contain NULL.
    definition
        .validate_input_schema(&layout, false, SchemaProfile::Sqlite)
        .unwrap();
    layout.fields.insert("PART".into(), SchemaField::Null);
    let error = definition
        .validate_input_schema(&layout, false, SchemaProfile::Sqlite)
        .unwrap_err();
    assert!(error.contains("invalid mapping for PART"), "{error}");
}

#[test]
fn changes_report_physical_columns_nullability_and_logical_mappings() {
    let old = schema();
    let mut new = old.clone();
    new.columns.remove("COMMENT");
    new.columns.get_mut("PRICE").unwrap().nullable = false;
    new.columns.get_mut("REV").unwrap().ty = "TEXT".into();
    new.fields.insert("AMOUNT".into(), SchemaField::Null);
    assert!(source()
        .validate_input_schema(&new, false, SchemaProfile::Sqlite)
        .unwrap_err()
        .contains("VERSION"));
    let changes = differences(&old, &new).join(" ");
    for part in [
        "COMMENT", "PRICE", "NOT NULL", "REV", "INTEGER", "TEXT", "AMOUNT", "NULL",
    ] {
        assert!(changes.contains(part), "{changes}");
    }
}
