//! A static proposal plus one raw manifest is enough to compile publication
//! checks, even far ahead of the last materialized position.
use super::{accepted, refresh, Project};
use serde_json::json;
use typeql_protocol::refresh::{
    fingerprint, AccessScope, BatchKind, HistoryRegistry, JobRole, RefreshRequest, SchemaProfile,
    Stage,
};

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
        "batches":[{"batch_id":50000,"kind":"delta","breaking":true,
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
fn filtering_before_current_preserves_all_selected_revisions_of_the_touched_id() {
    let mut project = Project::new();
    let model = source().replace(
        "shop.User = history.User:current()",
        "shop.User = history.User:filter(history.User.revision:lte(18)):current()",
    );
    project.write("intake.lua", Some(&model));
    let dialect = SchemaProfile::Sqlite;
    let preview = accepted(&mut project)
        .refresh_plan(&request(dialect))
        .unwrap();
    let generation = fingerprint(preview.definition.input.as_ref().unwrap());
    let jobs = project
        .model()
        .history_delivery_jobs(&preview, &generation, &registry(dialect))
        .unwrap();
    let check = jobs
        .iter()
        .find(|j| j.id.starts_with("batch_50000_reference_"))
        .unwrap();
    let address = &preview.definition.address;
    let all = Stage::Before(address).name();
    let changed = Stage::Changed(address).name();
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(&format!(
        r#"ATTACH ':memory:' AS dwh;
           CREATE TABLE dwh.DEAL_HISTORY(id,revision,BUYER_ID);
           INSERT INTO dwh.DEAL_HISTORY VALUES (10,1,7),(11,1,99);
           CREATE TEMP TABLE "{all}"(id,revision,VERSION,GENERATION,BATCH_ID,NAME);
           INSERT INTO "{all}" VALUES (7,1,1,'g',1,'member'),(7,20,NULL,'g',2,NULL);
           CREATE TEMP TABLE "{changed}"(id,revision);
           INSERT INTO "{changed}" VALUES (7,20);"#
    ))
    .unwrap();
    let mut statement = db
        .prepare(&check.sql)
        .unwrap_or_else(|e| panic!("{e}\n{}", check.sql));
    assert!(!statement.exists([]).unwrap());
    db.execute_batch(&format!(
        r#"UPDATE "{all}" SET revision=16 WHERE revision=20;
           UPDATE "{changed}" SET revision=16;"#
    ))
    .unwrap();
    assert!(statement.exists([]).unwrap());
}

#[test]
fn one_manifest_compiles_with_bound_reverse_probes_in_both_dialects() {
    let mut project = Project::new();
    project.write("intake.lua", Some(&source()));
    for dialect in [SchemaProfile::Sqlite, SchemaProfile::Snowflake] {
        let preview = accepted(&mut project)
            .refresh_plan(&request(dialect))
            .unwrap();
        let generation = fingerprint(preview.definition.input.as_ref().unwrap());
        let typeql_core::refresh::HistoryDelivery {
            jobs,
            lookups,
            probes,
        } = project
            .model()
            .history_delivery(&preview, &generation, &registry(dialect))
            .unwrap();
        assert!(jobs.iter().all(|j| j.id.starts_with("batch_50000_")));
        assert_eq!(
            jobs.iter()
                .filter(|j| matches!(j.role, JobRole::Patch { .. }))
                .count(),
            1
        );
        let patch = jobs
            .iter()
            .position(|j| matches!(j.role, JobRole::Patch { .. }))
            .unwrap();
        let external = &preview.check_reads[0].0;
        let pending = &jobs[patch + 1];
        assert_eq!(
            pending.id,
            format!(
                "batch_50000_pending_reference_{}_0",
                external.stage_suffix()
            )
        );
        assert!(pending.sql.contains(&Stage::Before(external).name()));
        let check = jobs
            .iter()
            .find(|j| j.id.starts_with("batch_50000_reference_"))
            .unwrap();
        let address = &preview.definition.address;
        assert!(
            check.sql.contains(&Stage::Before(address).name()),
            "{}",
            check.sql
        );
        assert!(
            check.sql.contains(&Stage::Changed(address).name()),
            "{}",
            check.sql
        );
        assert!(!check.sql.contains(&Stage::Old.name()));
        assert!(lookups.contains(&(address.clone(), vec!["id".into()])));
        assert!(lookups.contains(&(external.clone(), vec!["BUYER_ID".into()])));
        assert!(probes.iter().any(|probe| {
            &probe.address == external
                && probe.columns == ["BUYER_ID"]
                && probe.local_fields == ["id"]
                && probe.changed
                && !probe.null_safe
                && probe.version.is_none()
        }));
    }
}

#[test]
fn wrong_generation_incomplete_snapshot_extra_manifest_and_changed_model_are_rejected() {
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
    registry.batches[0].kind = BatchKind::Snapshot;
    assert!(jobs(&mut project, &generation, &registry).is_err());
    registry.batches[0].kind = BatchKind::Delta;
    registry.batches.push(registry.batches[0].clone());
    assert!(jobs(&mut project, &generation, &registry).is_err());
    registry.batches.pop();
    assert!(jobs(&mut project, &generation, &registry).is_ok());
    project.write(
        "intake.lua",
        Some(&source.replace("BUYER_ID", "CUSTOMER_ID")),
    );
    assert!(jobs(&mut project, &generation, &registry)
        .unwrap_err()
        .contains("changed history delivery proposal"));
}
