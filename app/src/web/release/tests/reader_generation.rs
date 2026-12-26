//! Saved Lua branches and the Snowflake SQL planner, without a connection.
//! The client has already selected the active release and its predecessors.
use super::*;

fn source(schema: &str) -> String {
    format!("{EVENTS}{TOTALS}").replace("database=\"dwh\"", &format!("database=\"{schema}\""))
}

fn release(branch: &Branch, id: &str, reader: &str) -> ReadManifest {
    let profile = SchemaProfile::Snowflake;
    let SavedReply::ReadBindings { mut bindings, .. } = branch
        .model
        .execute_saved(SavedRequest::ReadBindings { profile }, || false)
        .unwrap()
    else {
        panic!("missing read bindings")
    };
    for binding in bindings.iter_mut().filter(|b| b.managed) {
        binding.physical.database = format!("DB.{reader}");
    }
    let manifest = ReadManifest {
        version: VERSION,
        sdk: typeql_core::ENGINE_HASH.into(),
        scope: scope(),
        profile,
        release: id.into(),
        commit: format!("commit-{id}"),
        bindings,
    };
    manifest
        .validate(&scope(), profile, typeql_core::ENGINE_HASH, "DB")
        .unwrap();
    manifest
}

fn sql(
    branch: &Branch,
    current: &ReadManifest,
    previous: &[ReadManifest],
    limit: Option<u64>,
) -> Result<String, String> {
    let reply = branch
        .model
        .execute_saved(
            SavedRequest::CompileRelease {
                request: Box::new(branch.display(limit)),
                manifest: Box::new(current.clone()),
                predecessors: previous.to_vec(),
                database: "DB".into(),
            },
            || false,
        )?
        .wire()?;
    Ok(reply["sql"].as_str().expect("query").to_owned())
}

fn totals(m: &mut ReadManifest) -> &mut typeql_protocol::read_manifest::ReadBinding {
    m.bindings
        .iter_mut()
        .find(|b| b.name == "dwh.TOTALS")
        .unwrap()
}

#[test]
fn old_branch_uses_the_proven_new_location_and_never_scans_a_predecessor() {
    let before = Branch::new(&source("DATA_1"));
    let old = release(&before, FIRST, "READ_1");
    let after = Branch::new(&source("DATA_2"));
    let new = release(&after, SECOND, "READ_2");
    let pinned = sql(&before, &old, &[], Some(60)).unwrap();
    assert!(pinned.contains("READ_1"), "{pinned}");
    assert!(sql(&before, &new, &[], Some(60)).is_err());
    let mut previous = old.clone();
    // Two-part names and their explicit in-database spelling are aliases.
    for binding in &mut previous.bindings {
        binding.address.database = "DB.DATA_1".into();
    }
    let current = sql(&before, &new, &[previous], Some(60)).unwrap();
    assert!(
        current.contains("READ_2") && current.contains("TOTALS"),
        "{current}"
    );
    assert!(
        !current.contains("DATA_1") && !current.contains("READ_1"),
        "{current}"
    );
    assert_eq!(current, sql(&after, &new, &[old], Some(60)).unwrap());
}

#[test]
fn relocation_checks_the_demanded_projection_of_a_wider_generation() {
    let before = Branch::new(&source("DATA_1"));
    let old = release(&before, FIRST, "READ_1");
    let wider = source("DATA_2").replace(
        "dwh.TOTALS=totals",
        "totals.EXTRA=Buyers.total + 1\ndwh.TOTALS=totals",
    );
    let after = Branch::new(&wider);
    let new = release(&after, SECOND, "READ_2");
    let prior = std::slice::from_ref(&old);
    // EVENTS cannot satisfy this lag. Only the new TOTALS can answer.
    let projected = sql(&before, &new, prior, Some(60)).unwrap();
    assert!(
        projected.contains("READ_2") && projected.contains("TOTALS"),
        "{projected}"
    );
    for absent in ["DATA_1", "READ_1", "EXTRA", "EVENTS"] {
        assert!(!projected.contains(absent), "{projected}");
    }

    // A real release with an intact fingerprint but a changed requested
    // equation still cannot serve this projection.
    let changed = Branch::new(&wider.replace("amount + 2", "amount + 3"));
    let updated = release(&changed, SECOND, "READ_2");
    let issue = sql(&before, &updated, prior, Some(60)).unwrap_err();
    assert!(
        issue.contains("equation") && issue.contains(&updated.commit),
        "{issue}"
    );
}

#[test]
fn a_changed_formula_through_an_input_uses_only_equivalent_facts() {
    let before = Branch::new(&source("DATA_1"));
    let old = release(&before, FIRST, "READ_1");
    let after = Branch::new(&source("DATA_2").replace("amount + 2", "amount + 3"));
    let new = release(&after, SECOND, "READ_2");
    let issue = sql(&before, &new, std::slice::from_ref(&old), Some(60)).unwrap_err();
    assert!(
        issue.contains("equation") && issue.contains(&new.commit),
        "{issue}"
    );
    let alternative = sql(&before, &new, &[old], None).unwrap();
    assert!(
        alternative.contains("EVENTS") && alternative.contains("READ_2"),
        "{alternative}"
    );
    assert!(
        !alternative.contains("READ_1") && !alternative.contains("TOTALS"),
        "{alternative}"
    );
}

#[test]
fn neither_an_ordinary_alias_nor_an_unpublished_schema_can_move_by_name() {
    let before = Branch::new(&source("DATA_1"));
    let new = release(&Branch::new(&source("DATA_2")), SECOND, "READ_2");
    let old = release(&before, FIRST, "READ_1");
    for invalid in [
        source("DATA_1").replace(",refresh={mode=\"full\"}", ""),
        source("DATA_42"),
        source("OTHER.DATA_1"),
        source("READ_1"),
        source("DATA_1").replace("dwh.TOTALS=totals", "dwh.DIFFERENT=totals"),
    ] {
        let local = Branch::new(&invalid);
        assert!(
            sql(&local, &new, std::slice::from_ref(&old), Some(60)).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn exact_relocation_proof_covers_identity_equations_policy_and_unique_ownership() {
    let before = Branch::new(&source("DATA_1"));
    let old = release(&before, FIRST, "READ_1");
    let new = release(&Branch::new(&source("DATA_2")), SECOND, "READ_2");
    for change in [
        (|m: &mut ReadManifest| m.scope.policy = "different".into()) as fn(&mut ReadManifest),
        |m| m.sdk.push('!'),
        |m| m.version += 1,
        |m| totals(m).population = "other row key or coverage".into(),
        |m| totals(m).definition = "another declaration".into(),
        |m| totals(m).equations.clear(),
        |m| totals(m).max_lag = None,
        |m| totals(m).name = "dwh.OTHER".into(),
        |m| totals(m).address.database = "OTHER.DATA_1".into(),
        |m| totals(m).physical.database = "OTHER.READ_1".into(),
        |m| {
            let mut other = totals(m).clone();
            other.address.database = "CONFLICT".into();
            other.physical.database = "READ_CONFLICT".into();
            m.bindings.push(other);
        },
    ] {
        let mut prior = old.clone();
        change(&mut prior);
        assert!(sql(&before, &new, &[prior], Some(60)).is_err());
        let mut active = new.clone();
        change(&mut active);
        assert!(sql(&before, &active, std::slice::from_ref(&old), Some(60)).is_err());
    }
    let mut collision = old.clone();
    collision.release = "other".into();
    totals(&mut collision).name = "dwh.OTHER".into();
    assert!(sql(&before, &new, &[old, collision], Some(60)).is_err());
}

#[test]
fn a_retired_reader_or_writer_cannot_return_as_an_ordinary_binding() {
    let before = Branch::new(&source("DATA_1"));
    let old = release(&before, FIRST, "READ_1");
    let new = release(&Branch::new(&source("DATA_2")), SECOND, "READ_2");
    for schema in ["DATA_1", "DB.READ_1"] {
        for table in ["TOTALS", "TOTALS__typeql_batches", "TOTALS_CHANGES"] {
            let mut active = new.clone();
            let mut alias = totals(&mut active).clone();
            alias.name = "shop.ordinary".into();
            alias.managed = false;
            alias.address.database = schema.into();
            alias.address.table = table.into();
            alias.physical = alias.address.clone();
            active.bindings.push(alias);
            let error = sql(&before, &active, std::slice::from_ref(&old), Some(60)).unwrap_err();
            assert!(error.contains("historical generation"), "{error}");
        }
    }
}

// The web client obtains the complete set from the backend, never from a
// display request. Switching before execution must leave the first pin intact.
struct LocalBackend(std::sync::Mutex<Value>);
impl QueryBackend for LocalBackend {
    fn databases(&self) -> ApiResult<Value> {
        panic!("unexpected database lookup")
    }
    fn active_release<'a>(
        &'a self,
        reader: &'a AccessScope,
        _: CancellationToken,
    ) -> crate::web::BackendFuture<'a> {
        assert_eq!(*reader, scope());
        let release = self.0.lock().unwrap().clone();
        Box::pin(async move { Ok(release) })
    }
    fn execute<'a>(
        &'a self,
        _: String,
        preview: Value,
        _: Value,
        _: usize,
        _: CancellationToken,
    ) -> crate::web::BackendFuture<'a> {
        Box::pin(async move { Ok(json!({"executedSql":preview["sql"]})) })
    }
}

#[tokio::test]
async fn the_web_query_reuses_local_code_but_never_mixes_pinned_addresses() {
    let a = Branch::new(&source("DATA_1"));
    let first = release(&a, FIRST, "READ_1");
    let b = Branch::new(&source("DATA_2"));
    let second = release(&b, SECOND, "READ_2");
    let backend = Arc::new(LocalBackend(std::sync::Mutex::new(
        json!({"manifest":first,"predecessors":[]}),
    )));
    let settings = Settings::with_environment(
        &a.dir.0,
        HashMap::from([
            (
                "TYPEQL_READ_SCOPE".into(),
                serde_json::to_string(&scope()).unwrap(),
            ),
            ("SNOWFLAKE_DATABASE".into(), "DB".into()),
        ]),
    )
    .unwrap();
    let app = App::new(settings, backend.clone(), 4310, "1".repeat(64)).unwrap();
    let prior = app
        .compile_release(a.display(Some(60)), CancellationToken::new(), backend.clone())
        .await
        .unwrap();
    *backend.0.lock().unwrap() = json!({"manifest":second,"predecessors":[first]});
    let current = app
        .compile_release(a.display(Some(60)), CancellationToken::new(), backend.clone())
        .await
        .unwrap();
    for ((query, pin), id, reader, excluded) in [
        (prior, FIRST, "READ_1", "READ_2"),
        (current, SECOND, "READ_2", "READ_1"),
    ] {
        let reply = pin
            .unwrap()
            .execute(
                backend.clone(),
                "DB".into(),
                query,
                json!({}),
                20,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(reply["release"], id);
        let text = reply["executedSql"].as_str().unwrap();
        assert!(text.contains(reader) && !text.contains(excluded), "{text}");
    }
}
