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
        assert!(!profile.lossless(declared, target), "{declared} / {target}");
    }
}
