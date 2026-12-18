//! The transport exposes only synthetic control rows and counters.
use super::super::db::Rows;
use super::*;
use std::cell::Cell;
use typeql_core::statistics::{
    Check, CheckKind, CheckResult, Counter, CounterSource, Evidence, Job, Outcome, Unit,
};
use typeql_protocol::refresh::{Address, AppliedInput, Interval, Position, SchemaProfile, VERSION};

fn row(values: &[&str]) -> Vec<Option<String>> {
    values.iter().map(|value| Some(value.to_string())).collect()
}

fn request(snapshot: &ReleaseSnapshot) -> ReleaseRequest {
    ReleaseRequest {
        version: VERSION,
        dialect: "snowflake".into(),
        compiler: typeql_core::ENGINE_HASH.into(),
        build: "test".into(),
        scope: snapshot.scope.clone(),
        targets: snapshot
            .heads
            .iter()
            .map(|h| (h.definition.target.clone(), h.definition.address.clone()))
            .collect(),
        ordinary: snapshot.heads[0]
            .positions
            .iter()
            .map(|p| p.address.clone())
            .collect(),
    }
}

fn fixture(revision_after: u64, counters: Rows) -> (Db, ReleaseSnapshot, StatisticsManifest) {
    fixture_with_input(revision_after, counters, None)
}

fn fixture_with_input(
    revision_after: u64,
    counters: Rows,
    stage: Option<Position>,
) -> (Db, ReleaseSnapshot, StatisticsManifest) {
    let (mut plan, mut head) = inputs::tests::publication();
    if let Some(position) = stage {
        plan.reads.push(position.address.clone());
        plan.request
            .discovery
            .as_mut()
            .unwrap()
            .intervals
            .push(Interval {
                from: None,
                to: position.clone(),
                ancestors: vec![],
                definition: None,
                publications: vec![],
                history: false,
                breaking: false,
                lag: None,
                volume: None,
                batches: vec![],
            });
        plan.seal();
        head.plan_id = plan.plan_id.clone();
        head.positions.push(position);
        plan.accept(&head).unwrap();
    }
    let hash = "a".repeat(64);
    let writes = vec![fingerprint(&vec![(&plan.plan_id, &hash, &head)])];
    let scope = head.scope.clone();
    let mut snapshot = ReleaseSnapshot {
        version: VERSION,
        scope: scope.clone(),
        pin: String::new(),
        request_id: "fixture".into(),
        publications: vec![AppliedInput {
            publication: head.publication.clone(),
            definition: head.definition.clone(),
            positions: head.positions.clone(),
            read_equations: head.read_equations.clone(),
            order_independent: head.order_independent,
        }],
        heads: vec![head.clone()],
    };
    snapshot.request_id = fingerprint(&request(&snapshot));
    let archive = row(&[
        "42",
        &head.definition.target,
        &SchemaProfile::Snowflake.resolved_key(&head.definition.address, "DB"),
        &head.publication.generation,
        "1",
        &head.plan_id,
        &serde_json::to_string(&plan).unwrap(),
        &serde_json::to_string(&head).unwrap(),
        "1",
        &hash,
    ]);
    let first = Cell::new(true);
    let db = Db::mock(
        scope.clone(),
        Box::new(move |sql| {
            if sql.starts_with("SELECT DATE_PART") {
                return Ok(vec![row(&["50000"])]);
            }
            if sql.contains("FROM _TQ_SERVER") {
                let rev = if first.replace(false) {
                    42
                } else {
                    revision_after
                };
                return Ok(vec![row(&[&rev.to_string()])]);
            }
            if sql.contains("FROM _TQ_RUNS") {
                if sql.contains("REFERENCE_CODES") {
                    return Ok(vec![]);
                }
                return Ok(vec![archive.clone()]);
            }
            if sql.contains("REFERENCE_CODES") {
                return codes(sql, 'b');
            }
            if sql.starts_with("SELECT CURRENT_DATABASE()") {
                return Ok(vec![row(&["DB", "CONTROL", "reader"])]);
            }
            if sql.starts_with("SHOW PARAMETERS") {
                return Ok(vec![row(&["QUOTED_IDENTIFIERS_IGNORE_CASE", "false"])]);
            }
            if sql.contains("INFORMATION_SCHEMA.TABLES") {
                return Ok(vec![row(&["1"])]);
            }
            if sql == r#"DESCRIBE TABLE "DWH"."Sales""# {
                return Ok(vec![
                    row(&["ID", "NUMBER(38,0)", "COLUMN", "N"]),
                    row(&["PRIVATE", "VARCHAR", "COLUMN", "Y"]),
                ]);
            }
            assert_eq!(sql, r#"SELECT COUNT(*) AS "C0" FROM "DWH"."Sales""#);
            Ok(counters.clone())
        }),
    );
    snapshot.pin = inputs::release_pin(&db, &request(&snapshot), &writes).unwrap();
    let check = |id: &str, kind, evidence| Check {
        id: id.into(),
        kind,
        evidence,
        declarations: vec![],
        prerequisites: vec![],
        unit: Unit::Rows,
        guarantee: "fixture".into(),
    };
    let manifest = StatisticsManifest {
        version: FORMAT_VERSION,
        compiler: typeql_core::ENGINE_HASH.into(),
        model: "test".into(),
        dialect: "snowflake".into(),
        scope,
        slice: Some(fingerprint(&snapshot)),
        checks: vec![
            check(
                "violation",
                CheckKind::RowKey,
                Evidence::Sql {
                    sql: "SELECT PRIVATE FROM DWH.Sales".into(),
                    parameters: vec![],
                },
            ),
            check(
                "schema",
                CheckKind::Schema,
                Evidence::Schema {
                    input: "DWH.Sales".into(),
                    columns: [("ID".into(), "integer".into())].into(),
                },
            ),
            check(
                "freshness",
                CheckKind::Freshness,
                Evidence::Freshness {
                    input: "DWH.Sales".into(),
                    max_lag: 30,
                },
            ),
        ],
        jobs: vec![Job {
            id: "counts".into(),
            sql: r#"SELECT COUNT(*) AS "C0" FROM "DWH"."Sales""#.into(),
            parameters: vec![],
            inputs: [("DWH.Sales".into(), "test".into())].into(),
            columns: vec![Counter {
                column: "C0".into(),
                source: CounterSource::Violations {
                    checks: vec!["violation".into()],
                },
            }],
        }],
        subsets: vec![],
        coverage: vec![],
    };
    (db, snapshot, manifest)
}

fn codes(sql: &str, digest: char) -> DbResult<Rows> {
    if sql.starts_with("DESCRIBE TABLE ") {
        return Ok(vec![row(&["code", "VARCHAR", "COLUMN", "N"])]);
    }
    assert!(sql.contains(" AS DIGEST"));
    Ok(vec![row(&["7", &digest.to_string().repeat(64)])])
}

#[test]
fn ordinary_replaced_between_stage_and_inspect_prevents_sql_even_at_the_same_count() {
    let address = Address {
        database: "EXT".into(),
        table: "REFERENCE_CODES".into(),
    };
    for (digest, version, current) in [('a', 1, false), ('b', 1, true), ('b', 2, false)] {
        let (_, receipt) = inputs::tests::publication();
        let stage = Db::mock(receipt.scope, Box::new(move |sql| codes(sql, digest)));
        let position = Position {
            address: address.clone(),
            generation: super::super::registry::table_fingerprint(&stage, &address).unwrap(),
            version,
        };
        let (db, snapshot, _) = fixture_with_input(42, vec![], Some(position));
        let result = pinned(&db, &request(&snapshot), &snapshot, 42, |_, _| {
            assert!(current, "must not run jobs on a mismatched cut");
            Ok(())
        })
        .unwrap();
        assert_eq!(result.is_some(), current);
    }
}

#[test]
fn a_late_derived_head_alone_prevents_a_common_cut() {
    let (db, mut snapshot, _) = fixture(42, vec![]);
    let base = &mut snapshot.heads[0];
    base.positions.clear();
    base.ancestors.clear();
    base.publication.version = 2;
    let mut derived = base.clone();
    derived.publication.address.table = "SUMMARY".into();
    derived.definition.address = derived.publication.address.clone();
    derived.definition.target = "report.Summary".into();
    derived.positions = vec![base.publication.clone()];
    derived.positions[0].version = 1;
    snapshot.heads.push(derived);
    let current = |s: &ReleaseSnapshot| inputs::positions_current(&db, s, &Default::default());
    assert!(!current(&snapshot));
    snapshot.heads[1].positions[0].version = 2;
    assert!(current(&snapshot));
    snapshot.heads[1].positions[0].generation = "old-generation".into();
    assert!(!current(&snapshot));
}

#[test]
fn lagging_current_is_unverifiable_after_either_a_delete_or_a_late_revision() {
    let (db, mut snapshot, _) = fixture(42, vec![]);
    let raw = Address {
        database: "RAW".into(),
        table: "USERS".into(),
    };
    let mut history = snapshot.heads[0].clone();
    history.definition.input = Some(raw.clone());
    history.publication.address.table = "H".into();
    history.publication.version = 2;
    history.positions = vec![Position {
        generation: fingerprint(&raw),
        address: raw,
        version: 2,
    }];
    snapshot.heads[0].positions = vec![history.publication.clone()];
    snapshot.heads[0].ancestors = history.positions.clone();
    snapshot.heads.push(history);
    let current = |s: &ReleaseSnapshot| inputs::positions_current(&db, s, &Default::default());
    assert!(current(&snapshot));
    for deleted in [1, 0] {
        snapshot.heads[1].counters.deleted = deleted;
        snapshot.heads[0].positions[0].version = 1;
        snapshot.heads[0].ancestors[0].version = 1;
        assert!(!current(&snapshot));
        snapshot.heads[0].positions[0].version = 2;
        assert!(!current(&snapshot), "stale raw ancestor");
        snapshot.heads[0].ancestors[0].version = 2;
        assert!(current(&snapshot));
    }
    snapshot.heads[0].positions[0].generation = "other".into();
    assert!(!current(&snapshot));
    snapshot.heads[0].positions[0].address.table = "UNKNOWN".into();
    assert!(!current(&snapshot));
    snapshot.heads[0].positions[0] = snapshot.heads[1].publication.clone();
    snapshot.heads[1].positions[0].generation = "other".into();
    snapshot.heads[0].ancestors = snapshot.heads[1].positions.clone();
    assert!(!current(&snapshot));
}

#[test]
fn pinned_scalar_answers_preserve_failures_and_unknown_watermarks() {
    for count in ["0", "7"] {
        let (db, snapshot, manifest) = fixture(42, vec![row(&[count])]);
        validate(&manifest, &snapshot).unwrap();
        let mut run = pinned(&db, &request(&snapshot), &snapshot, 42, |archives, now| {
            assert!(history::read(&db, &snapshot, archives)?.is_empty());
            jobs::run(&db, &manifest, now)
        })
        .unwrap()
        .expect("common cut");
        assert_eq!(run.observed_at, 50);
        assert_eq!(
            run.sources["DWH.Sales"]
                .schema
                .as_ref()
                .unwrap()
                .columns
                .len(),
            1
        );
        assert!(!serde_json::to_string(&run).unwrap().contains("PRIVATE"));
        let report = crate::data_test_runner::accept(&manifest, &mut run).unwrap();
        assert!(matches!(report.checks["schema"], CheckResult::Pass { .. }));
        assert!(matches!(
            report.checks["freshness"],
            CheckResult::NoEvidence { .. }
        ));
        assert!(match count {
            "0" => matches!(report.checks["violation"], CheckResult::Pass { .. }),
            _ => matches!(
                report.checks["violation"],
                CheckResult::Fail { violations: 7 }
            ),
        });
    }
}

#[test]
fn stale_or_mismatched_cuts_cannot_return_answers() {
    let (db, snapshot, mut manifest) = fixture(43, vec![row(&["0"])]);
    assert!(
        pinned(&db, &request(&snapshot), &snapshot, 42, |_, now| jobs::run(
            &db, &manifest, now
        ))
        .is_err()
    );
    manifest.dialect = "sqlite".into();
    assert!(validate(&manifest, &snapshot).is_err());
    manifest.dialect = "snowflake".into();
    manifest.scope.policy = "other".into();
    assert!(validate(&manifest, &snapshot).is_err());
    manifest.scope = snapshot.scope.clone();
    manifest.slice = Some("old".into());
    assert!(validate(&manifest, &snapshot).is_err());
    let (db, mut snapshot, _) = fixture(42, vec![]);
    let mut wrong = request(&snapshot);
    wrong.ordinary.insert(Address {
        database: "DB.DWH".into(),
        table: "CODES".into(),
    });
    assert!(pinned::<()>(&db, &wrong, &snapshot, 42, |_, _| panic!("wrong cut")).is_err());
    assert!(
        pinned::<()>(&db, &request(&snapshot), &snapshot, 41, |_, _| panic!(
            "stale revision"
        ))
        .is_err()
    );
    snapshot.pin = "another generation".into();
    assert!(
        pinned::<()>(&db, &request(&snapshot), &snapshot, 42, |_, _| panic!(
            "wrong generation"
        ))
        .is_err()
    );
}

#[test]
fn malformed_results_never_escape_as_rows_or_pass() {
    for rows in [
        vec![],
        vec![row(&["0"]), row(&["0"])],
        vec![row(&["0", "1"])],
        vec![row(&["PRIVATE"])],
        vec![row(&["0.5"])],
        vec![row(&["-1"])],
        vec![vec![None]],
    ] {
        let (db, _, manifest) = fixture(42, rows);
        let mut run = jobs::run(&db, &manifest, 50).unwrap();
        assert!(matches!(run.results[0].outcome, Outcome::Error { .. }));
        assert!(!serde_json::to_string(&run).unwrap().contains("PRIVATE"));
        let report = crate::data_test_runner::accept(&manifest, &mut run).unwrap();
        assert!(matches!(
            report.checks["violation"],
            CheckResult::Error { .. }
        ));
    }
}

#[test]
fn only_single_bound_summary_queries_are_submitted() {
    let (db, _, mut manifest) = fixture(42, vec![]);
    manifest.jobs[0].sql = "SELECT 0; SELECT 1".into();
    assert!(matches!(
        jobs::run(&db, &manifest, 50).unwrap().results[0].outcome,
        Outcome::Error { .. }
    ));
    manifest.jobs[0].parameters = serde_json::from_value(serde_json::json!([{
        "name":"n","binding":"n","value_type":"integer","role":"value","parameter":"?"
    }]))
    .unwrap();
    assert!(matches!(
        jobs::run(&db, &manifest, 50).unwrap().results[0].outcome,
        Outcome::NoEvidence { .. }
    ));
    manifest.jobs[0]
        .inputs
        .insert(r"DB\.DWH.Sales".into(), "alias".into());
    assert!(jobs::run(&db, &manifest, 50).is_err());
}
