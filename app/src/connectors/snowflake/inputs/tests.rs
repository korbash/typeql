use super::*;
use serde_json::json;

fn input(name: &str, lag: Option<u64>) -> Interval {
    Interval {
        from: None,
        to: Position {
            address: Address {
                database: "DWH".into(),
                table: name.into(),
            },
            generation: "gen".into(),
            version: 1,
        },
        history: false,
        ancestors: vec![],
        publications: vec![],
        volume: None,
        definition: None,
        breaking: false,
        lag,
        batches: vec![],
    }
}

#[test]
fn a_generation_cannot_restart_from_any_previously_accepted_address() {
    let (_, receipt) = publication();
    let db = Db::mock(receipt.scope, Box::new(|_| panic!("unexpected SQL")));
    let address = |database: &str, table: &str| Address {
        database: database.into(),
        table: table.into(),
    };
    let used = [address("raw", "A"), address("raw", "B")];
    assert!(fresh_generation(&db, &address("raw", "A"), used.iter()).is_err());
    assert!(fresh_generation(&db, &address("DB.raw", "A"), used.iter()).is_err());
    assert!(fresh_generation(&db, &address("raw", "C"), used.iter()).is_ok());
}

#[test]
fn check_only_and_unrelated_reads_require_coordination() {
    let a = input("a", Some(3));
    let mut b = input("b", Some(4));
    assert!(!needs_coordination(0, std::slice::from_ref(&a)));
    assert!(needs_coordination(1, std::slice::from_ref(&a)));
    assert!(needs_coordination(0, &[a.clone(), b.clone()]));
    b.ancestors.push(a.to.clone());
    assert!(!needs_coordination(0, &[a, b]));
}

pub(in super::super) fn publication() -> (RefreshPlan, RefreshReceipt) {
    let address = json!({"database":"DWH","table":"Sales"});
    let definition = json!({
        "target":"shop.Sales","address":address,"domain":"domain","contract":"contract",
        "key":["ID"],"slots":[{"name":"ID","ty":"int","formula":"id","nullable":false}],
        "mode":"full"
    });
    let scope = json!({"connection":"consumer","role":"reader","policy":"all"});
    let mut plan:RefreshPlan=serde_json::from_value(json!({
        "version":VERSION,"plan_id":"","compiler":"test",
        "request":{"target":"shop.Sales","dialect":"snowflake","scope":scope,
            "full":false,"reset":false,
            "discovery":{"version":VERSION,"plan_id":"proposal","scope":scope,
                "capabilities":{"transactions":true,"atomic_switch":false,"pinned_reads":true,"consistent_inputs":true},
                "pin":"cut","now":50,"intervals":[]}},
        "definition":definition,"reads":[],"check_reads":[],"migration":Migration::default(),
        "mode":"full","action":"initial","jobs":[{"id":"write","role":{"patch":{"batch":null}},"sql":"SELECT 1"}],
        "diagnostics":[],"estimates":{}
    })).unwrap();
    plan.seal();
    let receipt = serde_json::from_value(json!({
        "version":VERSION,"plan_id":plan.plan_id,"scope":scope,"definition":definition,
        "publication":{"address":address,"generation":"gen","version":1},"positions":[],
        "ancestors":[],"breaking":false,"completed_at":56,"counters":Counters::default(),
        "results":[{"id":"write","rows":0}]
    }))
    .unwrap();
    (plan, receipt)
}

#[test]
fn archive_binds_each_lookup_column_and_original_dialect() {
    let (mut plan, mut receipt) = publication();
    let row = |p: &RefreshPlan, r: &RefreshReceipt| {
        vec![
            Some("42".into()),
            Some(p.definition.target.clone()),
            Some(SchemaProfile::Snowflake.resolved_key(&p.definition.address, "DB")),
            Some("gen".into()),
            Some("1".into()),
            Some(p.plan_id.clone()),
            Some(serde_json::to_string(p).unwrap()),
            Some(serde_json::to_string(r).unwrap()),
            Some("1".into()),
            Some("a".repeat(64)),
        ]
    };
    let original = row(&plan, &receipt);
    let decode =
        |values: &[Option<String>]| archive::Run::decode(&receipt.scope, "DB", values, None);
    assert_eq!(decode(&original).unwrap().receipt, receipt);
    for column in 0..original.len() {
        let mut changed = original.clone();
        changed[column] = Some("wrong".into());
        assert!(decode(&changed).is_err(), "archive column {column}");
    }
    plan.request.dialect = "sqlite".into();
    plan.seal();
    receipt.plan_id.clone_from(&plan.plan_id);
    plan.accept(&receipt).unwrap();
    assert!(decode(&row(&plan, &receipt)).is_err());
}

#[test]
fn observed_age_preserves_unknown_clocks_and_overflow() {
    let (plan, _) = publication();
    let mut bound = plan.request.discovery.unwrap();
    bound.intervals = vec![input("A", Some(3)), input("B", Some(9))];
    assert_eq!(publication_age(&bound, 55), Some(14));
    assert_eq!(publication_age(&bound, 49), None);
    bound.intervals[0].lag = Some(u64::MAX);
    assert_eq!(publication_age(&bound, 55), None);
    bound.intervals[0].lag = None;
    assert_eq!(publication_age(&bound, 55), None);
}
