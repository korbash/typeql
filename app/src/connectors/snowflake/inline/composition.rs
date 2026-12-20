use super::*;
use serde_json::json;
use sqlparser::{dialect::SnowflakeDialect, parser::Parser};
use typeql_core::read_model::RelationRead;
use typeql_protocol::read_manifest::ReadBinding;

const CHECK: &str = r#"WITH "value" AS (
  SELECT "t"."value" FROM "D"."M"."F" AS "t"
)
SELECT "value"."value" FROM "value" WHERE "value"."value" IS NULL"#;

fn fixture(query: &str) -> (Routes, ReadBinding) {
    let slot = "a".repeat(32);
    let definition: Definition = serde_json::from_value(json!({
        "address":{"database":"D.M","table":"F"}, "view":true, "target":"result",
        "domain":"items","contract":"required","key":["value"],"mode":"full",
        "slots":[{"name":"value","ty":"text","nullable":false,"formula":"label"}]
    }))
    .unwrap();
    let binding = ReadBinding {
        name: definition.target.clone(),
        address: definition.address.clone(),
        physical: Address {
            database: "D.T".into(),
            table: generation_table(&slot, "F").unwrap(),
        },
        managed: true,
        definition: fingerprint(&definition),
        population: "items".into(),
        equations: BTreeMap::new(),
        readers: BTreeMap::new(),
        max_lag: None,
    };
    let entry = serde_json::from_value(json!({
        "generation":slot, "layout":{"slot":slot,
            "input":{"database":"D","schema":"I"},
            "models":{"database":"D","schema":"M"},
            "tech":{"database":"D","schema":"T"}},
        "bindings":[{"writer":binding.address,"reader":binding.physical,
            "binding":binding_key(&binding),
            "view":{"recipe":{"definition":definition,"formats":{},"query":query,"check":CHECK},
                    "definition":binding.definition,"formats":{},
                    "query":fingerprint(&query),"check":fingerprint(&CHECK)}}]
    }))
    .unwrap();
    (Routes::new(entry).unwrap(), binding)
}

#[test]
fn contract_and_display_isolate_the_inner_cte_without_changing_column_references() {
    let query = r#"WITH "seed" AS (SELECT 'FROM "value"' AS "value"),
"value" AS (SELECT "seed"."value" FROM "seed"),
"next" AS (
  SELECT "value"."value" FROM "value"
  LEFT JOIN "value" AS "other" ON "other"."value" IS NOT DISTINCT FROM "value"."value"
)
SELECT "next"."value" FROM "next""#;
    let (routes, binding) = fixture(query);
    let [guard]: [String; 1] = routes.guards().unwrap().try_into().unwrap();
    assert_eq!(guard.matches(r#""value" AS ("#).count(), 1, "{guard}");
    assert!(guard.contains(r#"SELECT 'FROM "value"' AS "value""#));
    assert!(guard.ends_with(r#"FROM "value" WHERE "value"."value" IS NULL)"#));
    let inner = guard
        .split_once(r#" AS (SELECT "seed"."value""#)
        .unwrap()
        .0
        .split_whitespace()
        .last()
        .unwrap();
    assert_ne!(inner, r#""value""#);
    assert!(
        guard.contains(&format!(r#"FROM {inner} AS "value""#)),
        "{guard}"
    );
    assert!(guard.contains(&format!(
        r#"JOIN {inner} AS "other" ON "other"."value" IS NOT DISTINCT FROM "value"."value""#
    )));
    let sql = format!("SELECT COUNT(*) = 0 FROM (SELECT 1 FROM {guard} LIMIT 1)");
    Parser::parse_sql(&SnowflakeDialect {}, &sql).unwrap();

    for pinned in [false, true] {
        let address = if pinned {
            &binding.physical
        } else {
            &binding.address
        };
        let name = table(address);
        let sql = CHECK.replace(&table(&binding.address), &name);
        let start = sql.find(&name).unwrap();
        let read = RelationRead {
            start,
            end: start + name.len(),
            scan: address.scan(),
            columns: None,
            batches: false,
        };
        let shown = routes
            .display(&sql, &[read], std::slice::from_ref(&binding), pinned)
            .unwrap();
        assert_eq!(format!("({shown})"), guard);
    }
    assert_eq!(routes.guards().unwrap(), [guard]);
}

#[test]
fn genuine_formula_cycles_still_fail() {
    let (routes, _) = fixture(r#"SELECT "f"."value" FROM "D"."M"."F" AS "f""#);
    assert!(routes
        .guards()
        .unwrap_err()
        .to_string()
        .contains("recursive or excessive"));
}

#[test]
fn nested_and_sibling_scopes_bind_only_their_own_sources() {
    let sql = r#"WITH "a""b" AS (
  SELECT * FROM (
    WITH "a""b" AS (SELECT * FROM "a""b"."I"."a""b")
    SELECT * FROM (
      WITH "a""b" AS (SELECT 'WITH "a""b"' AS "x")
      SELECT "a""b"."x" FROM "a""b"
    ) AS "n" JOIN "a""b" AS "s" ON TRUE
  ) AS "q"
  UNION ALL
  SELECT * FROM (
    WITH "a""b" AS (SELECT 2 AS "x")
    SELECT "a""b"."x" FROM "a""b"
  ) AS "r"
), "A""B_2" AS (SELECT * FROM "a""b")
SELECT * FROM "A""B_2""#;
    let bound = scope::isolate(sql.into()).unwrap();
    assert!(bound.contains(r#""a""b_3" AS (SELECT * FROM "a""b"."I"."a""b")"#));
    assert!(bound.contains(r#"JOIN "a""b_3" AS "s" ON TRUE"#));
    assert!(bound.contains(r#""a""b_4" AS (SELECT 'WITH "a""b"' AS "x")"#));
    assert!(bound.contains(r#"FROM "a""b_4" AS "a""b""#));
    assert!(bound.contains(r#"FROM "a""b_5" AS "a""b""#));
    assert!(bound.contains(r#""A""B_2" AS (SELECT * FROM "a""b")"#));
    assert_eq!(scope::isolate(bound.clone()).unwrap(), bound);
    Parser::parse_sql(&SnowflakeDialect {}, &bound).unwrap();
}

#[test]
fn unrelated_queries_keep_their_bytes() {
    let sql = r#"WITH "a" AS (SELECT * FROM (WITH "b" AS (SELECT 1) SELECT * FROM "b") AS "a") SELECT * FROM "a""#;
    assert_eq!(scope::isolate(sql.into()).unwrap(), sql);
}

#[test]
fn transaction_keeps_the_reader_check_and_rollback_before_commit() {
    use super::super::Db;
    use typeql_protocol::refresh::AccessScope;
    let (routes, binding) = fixture(
        r#"WITH "value" AS (SELECT 'x' AS "value")
SELECT "value"."value" FROM "value""#,
    );
    let check =
        provision::check_address(&binding.physical, &routes.slot, &binding.address).unwrap();
    let mut db = Db::mock(
        AccessScope {
            connection: "fixture".into(),
            role: "writer".into(),
            policy: "isolated".into(),
        },
        Box::new(|_| panic!("SQL generation only")),
    );
    db.trusted = true;
    db.database = "D".into();
    db.schema = "T".into();
    db.registry.database = "D.I".into();
    db.set_runs_schema(Some(&format!("D.M.{}", routes.slot)))
        .unwrap();
    db.inline = Some(routes);
    let mut p = Program::default();
    p.check_views(&[check]);
    p.bind_tables(&db).unwrap();
    let sql = p
        .render_for_runs(
            "runs",
            "plan",
            0,
            program::Commit {
                counters: program::Accounting::History(&[]),
                archive: "INSERT INTO runs SELECT 1",
                deadline: None,
            },
        )
        .unwrap();
    assert_eq!(sql.matches(r#""value" AS ("#).count(), 1);
    let mut rest = sql.as_str();
    for fragment in [
        "INSERT INTO runs",
        "SELECT COUNT(*)=0 FROM (SELECT 1 FROM (WITH",
        r#""value_2" AS ("#,
        r#"FROM "value_2" AS "value""#,
        r#"FROM "value" WHERE "value"."value" IS NULL"#,
        "ROLLBACK; RETURN ''check: read_contracts view''",
        "COMMIT;",
    ] {
        rest = rest
            .split_once(fragment)
            .unwrap_or_else(|| panic!("missing {fragment}"))
            .1;
    }
}

#[test]
fn a_new_qualifier_cannot_exceed_the_message_budget() {
    let sql = r#"WITH "r" AS (SELECT * FROM (WITH "r" AS (SELECT 1) SELECT * FROM "r") AS "t") SELECT * FROM "r""#;
    let limit = typeql_protocol::protocol::MAX_MESSAGE_BYTES;
    let at_limit = format!("{sql}{}", " ".repeat(limit - sql.len()));
    assert!(scope::isolate(at_limit)
        .unwrap_err()
        .to_string()
        .contains("byte message limit"));
}
