use super::*;

fn path(database: &str, table: &str) -> Address {
    Address {
        database: database.into(),
        table: table.into(),
    }
}

#[test]
fn profiles_compare_the_scans_the_printer_will_quote() {
    let sqlite = SchemaProfile::Sqlite;
    let snowflake = SchemaProfile::Snowflake;
    assert_eq!(sqlite.key(&address("T")), sqlite.key(&path("DWH", "t")));
    assert_ne!(sqlite.key(&address("Ё")), sqlite.key(&address("ё")));
    assert_ne!(snowflake.key(&address("T")), snowflake.key(&address("t")));
    assert_eq!(
        snowflake.key(&path("DB.S", "T")),
        snowflake.key(&path("DB", "S.T"))
    );
    assert_eq!(
        snowflake.resolved_key(&path("S", "T"), "DB"),
        snowflake.resolved_key(&path("DB.S", "T"), "DB"),
    );
    assert_ne!(
        snowflake.resolved_key(&path("S", "T"), "OTHER"),
        snowflake.resolved_key(&path("DB.S", "T"), "OTHER"),
    );
    let owner = path("DB", "S.T");
    assert_eq!(owner.batches().scan(), "DB.S.T__typeql_batches");
    let registry = path("DB.S", "T__typeql_batches");
    assert!(snowflake
        .check_batch_addresses([&owner], [&registry])
        .is_err());
    let alias = path("db.s", "t__typeql_batches");
    assert!(sqlite.check_batch_addresses([&owner], [&alias]).is_err());
    snowflake.check_batch_addresses([&owner], [&alias]).unwrap();
}

#[test]
fn contextual_aliases_cover_writers_and_history_companions_without_adding_reads() {
    let sqlite = SchemaProfile::Sqlite;
    let snowflake = SchemaProfile::Snowflake;
    let short = path("S", "T");
    let full = path("DB.S", "T");
    let journal = path("DB", "S.T_CHANGES");
    let registry = path("DB.S", "T__typeql_batches");
    let other = path("DB.S", "t");
    let scans = [&short, &full, &journal, &registry, &other];
    let pairs = snowflake
        .publication_aliases([&short], &[&short], &scans)
        .unwrap();
    assert_eq!(
        pairs,
        [
            (short.clone(), full.clone()),
            (path("S", "T_CHANGES"), journal),
            (short.batches(), registry)
        ]
    );
    assert!(sqlite
        .publication_aliases([&short], &[], &[&short, &full])
        .unwrap()
        .is_empty());
    assert!(snowflake
        .publication_aliases([&short], &[], &[&short, &path("S", "T_CHANGES")])
        .is_err());

    let (mut plan, _) = history::history(1);
    plan.request.discovery = None;
    plan.jobs.clear();
    plan.request.dialect = "snowflake".into();
    plan.seal();
    plan.validate().unwrap();
    let original = plan.plan_id.clone();
    plan.potential_aliases = pairs;
    plan.seal();
    plan.validate().unwrap();
    assert_ne!(original, plan.plan_id);
    plan.request.dialect = "sqlite".into();
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn the_update_marker_has_the_exact_case_of_the_executor_column() {
    let (mut plan, _) = history::history(1);
    plan.request.discovery = None;
    plan.jobs.clear();
    plan.request.dialect = "snowflake".into();
    plan.definition.slots.push(Slot {
        name: "UPDATED_AT".into(),
        ..plan.definition.slots[0].clone()
    });
    plan.seal();
    assert!(plan.validate().is_err());
    plan.definition.slots.last_mut().unwrap().name = "updated_at".into();
    plan.seal();
    plan.validate().unwrap();
    plan.request.dialect = "sqlite".into();
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn old_sqlite_release_keeps_its_exact_id_and_snowflake_requires_its_own_snapshot() {
    let original = r#"{"version":1,"compiler":"engine","build":"build","scope":{"connection":"consumer","role":"reader","policy":"all"},"targets":{"dwh.Deals":{"database":"dwh","table":"Deals"}},"ordinary":[]}"#;
    let mut request: ReleaseRequest = serde_json::from_str(original).unwrap();
    request.validate().unwrap();
    assert_eq!(request.dialect, "sqlite");
    assert_eq!(serde_json::to_string(&request).unwrap(), original);
    let (_, receipt) = history::history(1);
    let mut snapshot = ReleaseSnapshot {
        version: VERSION,
        request_id: fingerprint(&request),
        scope: request.scope.clone(),
        pin: "pinned".into(),
        publications: vec![AppliedInput {
            publication: receipt.publication.clone(),
            definition: receipt.definition.clone(),
            positions: receipt.positions.clone(),
            read_equations: receipt.read_equations.clone(),
            order_independent: receipt.order_independent,
        }],
        heads: vec![receipt],
    };
    request.accept(&snapshot).unwrap();
    let old_release = fingerprint(&snapshot);
    request.dialect = "snowflake".into();
    assert!(request.accept(&snapshot).is_err());
    snapshot.request_id = fingerprint(&request);
    request.accept(&snapshot).unwrap();
    assert_ne!(old_release, fingerprint(&snapshot));
    request.ordinary.insert(path("DWH", "deals"));
    request.validate().unwrap();
    request.dialect = "sqlite".into();
    assert!(request.validate().is_err());
    request.ordinary.clear();
    request.targets.insert("copy".into(), path("DWH", "deals"));
    assert!(request.validate().is_err());
    request.dialect = "snowflake".into();
    request.validate().unwrap();
    request.targets.insert("A".into(), path("DB.S", "T"));
    request.targets.insert("B".into(), path("DB", "S.T"));
    assert!(request.validate().is_err());
}

#[test]
fn a_static_plan_is_bound_to_its_profile_and_excludes_all_target_aliases() {
    let (mut plan, receipt) = history::history(1);
    let mut foreign = plan.clone();
    foreign.request.dialect = "snowflake".into();
    foreign.seal();
    assert!(foreign.validate().is_err());
    assert!(foreign.accept(&receipt).is_err());

    plan.request.discovery = None;
    plan.jobs.clear();
    plan.seal();
    plan.validate().unwrap();
    let sqlite_id = plan.plan_id.clone();
    plan.request.dialect = "snowflake".into();
    plan.seal();
    plan.validate().unwrap();
    assert_ne!(sqlite_id, plan.plan_id);
    let slot = Slot {
        name: "ID".into(),
        ..plan.definition.slots[0].clone()
    };
    plan.definition.slots.push(slot);
    plan.seal();
    plan.validate().unwrap();
    plan.request.dialect = "sqlite".into();
    plan.seal();
    assert!(plan.validate().is_err());
    plan.definition.slots.pop();
    plan.request.dialect = "snowflake".into();
    plan.definition.address = path("DB.S", "T");
    plan.reads[0] = path("DB", "S.T");
    plan.definition.input = Some(plan.reads[0].clone());
    plan.seal();
    assert!(plan.validate().is_err());
    plan.definition.address = path("dwh", "FK");
    plan.seal();
    plan.validate().unwrap();
    plan.request.dialect = "sqlite".into();
    plan.seal();
    assert!(plan.validate().is_err());
}

#[test]
fn hidden_shared_ancestors_must_have_one_position_even_across_path_splits() {
    let (plan, _) = history::history(1);
    let mut first = plan.request.discovery.unwrap().intervals.remove(0);
    first.to = position("left", 1);
    let mut common = position("shared", 7);
    common.address = path("DB.S", "T");
    first.ancestors.push(common);
    let mut second = first.clone();
    second.to = position("right", 3);
    let accepts = |other: &Interval| {
        Lineage::new(SchemaProfile::Snowflake).compatible(
            &address("result"),
            &[first.clone(), other.clone()],
            None,
        )
    };
    assert!(accepts(&second));
    second.ancestors[0].version += 1;
    second.ancestors[0].address = path("DB", "S.T");
    assert!(!accepts(&second));
    second.ancestors[0].address = path("DB", "S.t");
    assert!(accepts(&second));
    second.ancestors[0].address = address("result");
    assert!(!accepts(&second));
}
