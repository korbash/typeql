//! A static proposal plus one raw manifest is enough to compile publication
//! checks, even at a high batch number.
use super::{accepted, refresh, Project};
use serde_json::json;
use typeql_protocol::refresh::{
    fingerprint, AccessScope, HistoryRegistry, JobRole, RefreshRequest, SchemaProfile,
};

mod documents;

fn request(dialect: SchemaProfile) -> RefreshRequest {
    RefreshRequest {
        target: "dwh.USER_HISTORY".into(),
        scope: Some(AccessScope {
            connection: "fixture".into(),
            role: "writer".into(),
            policy: "shop".into(),
        }),
        dialect: dialect.as_str().into(),
        full: false,
        reset: false,
        discovery: None,
    }
}

fn registry(dialect: SchemaProfile) -> HistoryRegistry {
    let (integer, text) = match dialect {
        SchemaProfile::Sqlite => ("INTEGER", "TEXT"),
        SchemaProfile::Snowflake => ("NUMBER(38,0)", "VARCHAR"),
    };
    serde_json::from_value(json!({
        "previous": {}, "confirmations": [],
        "formats": {"11": {
            "version": 1, "address":{"database":"raw","table":"LIVE"},
            "layout": {
                "_batch_id":{"ty":integer,"nullable":false},
                "id":{"ty":integer,"nullable":false},
                "revision":{"ty":integer,"nullable":false},
                "NAME":{"ty":text,"nullable":false}
            },
            "columns":{"id":"id","NAME":"NAME"}
        }},
        "batches":[{"batch_id":50000,"breaking":true,
            "published_at":1,"published_at_nanos":0,
            "parts":[{"version":1,"schema_version":11,"rows":1,"content_hash":"a".repeat(64)}]}]
    }))
    .unwrap()
}

fn source() -> String {
    let [schema, _] = refresh();
    schema
        .split_once("local Deal = shop.Deal")
        .unwrap()
        .0
        .replace(r#""buyer", identity.User"#, r#""buyer", shop.User"#)
}

#[test]
fn deliveries_read_only_their_own_family_in_both_dialects() {
    let mut p = Project::new();
    p.write("intake.lua", Some(&source()));
    for dialect in [SchemaProfile::Sqlite, SchemaProfile::Snowflake] {
        let preview = accepted(&mut p).refresh_plan(&request(dialect)).unwrap();
        assert_eq!(
            preview.reads,
            vec![preview.definition.input.clone().unwrap()]
        );
        let generation = fingerprint(preview.definition.input.as_ref().unwrap());
        let jobs = p
            .model()
            .history_delivery_jobs(&preview, &generation, &registry(dialect))
            .unwrap();
        assert!(matches!(
            jobs.last().map(|j| &j.role),
            Some(JobRole::Patch { batch: Some(50000) })
        ));
    }
}

#[test]
fn wrong_generation_extra_manifest_and_changed_model_are_rejected() {
    let dialect = SchemaProfile::Sqlite;
    let mut project = Project::new();
    let source = source();
    project.write("intake.lua", Some(&source));
    let preview = accepted(&mut project)
        .refresh_plan(&request(dialect))
        .unwrap();
    let generation = fingerprint(preview.definition.input.as_ref().unwrap());
    let mut registry = registry(dialect);
    let jobs = |p: &mut Project, g: &str, r: &HistoryRegistry| {
        p.model().history_delivery_jobs(&preview, g, r)
    };
    assert!(jobs(&mut project, "other", &registry).is_err());
    registry.batches.push(registry.batches[0].clone());
    assert!(jobs(&mut project, &generation, &registry).is_err());
    registry.batches.pop();
    assert!(jobs(&mut project, &generation, &registry).is_ok());
    // A change in the unrelated Deal history leaves this proposal valid.
    project.write(
        "intake.lua",
        Some(&source.replace("BUYER_ID", "CUSTOMER_ID")),
    );
    assert!(jobs(&mut project, &generation, &registry).is_ok());
    project.write(
        "intake.lua",
        Some(&source.replace("users.NAME", "users.FULL_NAME")),
    );
    assert!(jobs(&mut project, &generation, &registry).is_err());
}

#[test]
fn snowflake_acceptance_probes_pairs_and_checks_virtual_winners() {
    use sqlparser::{
        ast::{visit_expressions, visit_relations, BinaryOperator, Expr},
        dialect::SnowflakeDialect,
        parser::Parser,
    };
    use std::{collections::BTreeSet, ops::ControlFlow};
    use typeql_protocol::refresh::{PairScope, Stage};
    let mut p = Project::new();
    let source = source().replace(
        r#"UserV1:declare("name", tq.String)"#,
        r#"UserV1:declare("name", tq.String,{inverse=true})"#,
    );
    p.write("intake.lua", Some(&source));
    let dialect = SchemaProfile::Snowflake;
    let preview = accepted(&mut p).refresh_plan(&request(dialect)).unwrap();
    let generation = fingerprint(preview.definition.input.as_ref().unwrap());
    let jobs = p
        .model()
        .history_delivery_jobs(&preview, &generation, &registry(dialect))
        .unwrap();
    let table = &preview.definition.address;
    let mut validated = Vec::new();
    for job in &jobs {
        let mut relations = BTreeSet::new();
        let mut equality_keys = BTreeSet::new();
        for stmt in Parser::parse_sql(&SnowflakeDialect, &job.sql).unwrap() {
            let _ = visit_expressions(&stmt, |expr| {
                if let Expr::BinaryOp { left, op, right } = expr {
                    if let (Expr::CompoundIdentifier(l), Expr::CompoundIdentifier(r)) =
                        (&**left, &**right)
                    {
                        if let ([src, x], [dst, y]) = (l.as_slice(), r.as_slice()) {
                            if src != dst && op == &BinaryOperator::Eq {
                                equality_keys.extend([x.value.clone(), y.value.clone()]);
                            }
                        }
                    }
                }
                ControlFlow::<()>::Continue(())
            });
            let _ = visit_relations(&stmt, |name| {
                relations.insert(name.to_string().replace('"', ""));
                ControlFlow::<()>::Continue(())
            });
        }
        assert!(!relations.contains(&table.key_image().scan()));
        assert!(!relations.contains(&Stage::PairCandidates.name()));
        assert!(!relations.contains(&Stage::Old.name()));
        assert!(!relations.contains(&Stage::Before(table).name()));
        match job.role {
            JobRole::PairCheck(PairScope::Archive) => {
                assert!(relations.contains(&table.scan()));
                assert!(equality_keys.contains("id") && equality_keys.contains("revision"));
                validated.push("pair");
            }
            JobRole::Check if relations.contains(&Stage::Latest(table).name()) => {
                assert!(equality_keys.contains("NAME"));
                validated.push("unique");
            }
            _ => {}
        }
    }
    assert_eq!(validated, ["pair", "unique"]);
}
