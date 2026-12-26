//! Snowflake refresh runs on the consumer side of the process boundary.
//! The planner owns the SQL jobs, schema decisions and receipt rules.
pub(crate) mod data_tests;
mod db;
mod derived;
mod execute;
mod ingest;
pub(crate) mod inline;
mod inputs;
mod placement;
mod program;
pub(crate) mod provision;
pub mod publish;
pub(crate) mod queue;
pub mod registry;
pub(crate) mod reread;

pub use db::query;
use db::Db;
pub(crate) use inputs::ingest_heads;
use program::{lit, quote, Program};
use typeql_protocol::refresh::*;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// An exact lookup returned no row. Releasing a pending write still needs
/// the same absence check in the journal transaction.
pub(crate) const NO_COMMITTED_RUN: &str = "refresh: no committed run for the requested plan";

fn table(address: &Address) -> String {
    address
        .scan()
        .split('.')
        .map(quote)
        .collect::<Vec<_>>()
        .join(".")
}

fn journal(d: &Definition) -> String {
    table(&Address {
        database: d.address.database.clone(),
        table: format!("{}_CHANGES", d.address.table),
    })
}

fn batches(d: &Definition) -> String {
    table(&d.address.batches())
}

fn ty(slot: &Slot) -> Result<&'static str> {
    SchemaProfile::snowflake_type(&slot.ty)
        .ok_or_else(|| "refresh: unsupported Snowflake type".into())
}

fn check_addresses<'a>(db: &Db, addresses: impl IntoIterator<Item = &'a Address>) -> Result<()> {
    check_paths(&db.database, addresses)
}

fn check_paths<'a>(database: &str, addresses: impl IntoIterator<Item = &'a Address>) -> Result<()> {
    let mut resolved = std::collections::BTreeMap::new();
    for a in addresses {
        let path = SchemaProfile::Snowflake.resolved_key(a, database);
        let parts: Vec<_> = path.split('.').collect();
        if parts.len() != 3
            || parts
                .iter()
                .any(|part| part.is_empty() || part.contains('\0') || part.chars().count() > 255)
            || parts[2].starts_with("_tq_")
            || parts[2].to_ascii_lowercase().starts_with("_tq_server_")
            || parts[2].to_ascii_lowercase().starts_with("tq_server_")
            || matches!(
                parts[2],
                "_TQ_RUNS"
                    | "_TQ_ACCEPTED"
                    | "_TQ_SERVER"
                    | "_TQ_BATCH_LOG"
                    | "_TQ_GUARDS"
                    | "_TQ_FENCE"
                    | "_TQ_CHECKS"
                    | "_TQ_PUBLISH_REQUESTS"
                    | "_TQ_PUBLISH_LOCK"
            )
        {
            return Err("refresh: invalid or reserved Snowflake address".into());
        }
        if resolved.insert(path, a).is_some_and(|prior| prior != a) {
            return Err("refresh: aliases resolve to the same Snowflake table".into());
        }
    }
    Ok(())
}

fn check_companions<'a>(
    database: &str,
    managed: impl IntoIterator<Item = &'a Definition>,
    reads: impl IntoIterator<Item = &'a Address>,
) -> Result<()> {
    let mut reserved = std::collections::BTreeSet::new();
    for d in managed {
        let name = SchemaProfile::Snowflake.resolved_key(&d.address, database);
        reserved.insert(format!("{name}_CHANGES"));
        if d.history.is_some() {
            reserved.insert(SchemaProfile::Snowflake.resolved_key(&d.address.batches(), database));
            reserved
                .insert(SchemaProfile::Snowflake.resolved_key(&d.address.key_image(), database));
        }
    }
    for a in reads {
        if reserved.contains(&SchemaProfile::Snowflake.resolved_key(a, database)) {
            return Err("refresh: Snowflake input overlaps a journal or history manifest".into());
        }
    }
    Ok(())
}

fn check_plan(db: &Db, plan: &RefreshPlan, discovery: Option<&Discovery>) -> Result<()> {
    let d = &plan.definition;
    if d.view && (!db.trusted || db.named_slot().is_none()) {
        return Err("refresh: views require a trusted production slot".into());
    }
    let inputs = std::iter::once(&d.address)
        .chain(&plan.reads)
        .chain(
            discovery
                .into_iter()
                .flat_map(|x| x.intervals.iter())
                .flat_map(|i| i.ancestors.iter().map(|p| &p.address)),
        );
    check_addresses(db, inputs.clone())?;
    let managed = std::iter::once(d).chain(
        discovery
            .into_iter()
            .flat_map(|x| &x.intervals)
            .flat_map(|i| {
                i.definition
                    .iter()
                    .chain(i.publications.iter().map(|p| &p.definition))
            }),
    );
    check_companions(&db.database, managed, inputs.clone())?;
    for (a, b) in &plan.potential_aliases {
        let profile = SchemaProfile::Snowflake;
        if profile.resolved_key(a, &db.database) == profile.resolved_key(b, &db.database) {
            return Err("refresh: ambiguous Snowflake ownership in the current database".into());
        }
    }
    let target = SchemaProfile::Snowflake.resolved_key(&d.address, &db.database);
    for a in inputs.skip(1) {
        let path = SchemaProfile::Snowflake.resolved_key(a, &db.database);
        if path == target {
            return Err("refresh: Snowflake input overlaps publication".into());
        }
    }
    Ok(())
}

fn validate(request: &AdapterRequest) -> Result<&AccessScope> {
    let (scope, dialect) = match request {
        AdapterRequest::ExecuteFamilies(_) => {
            return Err("refresh: joint delivery requires SQLite".into())
        }
        AdapterRequest::Execute(plan) | AdapterRequest::Discover(plan) => {
            plan.validate()?;
            let execute = matches!(request, AdapterRequest::Execute(_));
            if execute != plan.request.discovery.is_some() || (execute && !plan.action.executable())
            {
                return Err("refresh: expected static discovery or executable bound plan".into());
            }
            if plan.definition.input.is_some() && plan.definition.history.is_none() {
                return Err("refresh: Snowflake ingestion requires a history manifest".into());
            }
            if plan.jobs.iter().any(|job| !program::one_query(&job.sql)) {
                return Err("refresh: expected a single query per Snowflake job".into());
            }
            (
                plan.request
                    .scope
                    .as_ref()
                    .ok_or("refresh: scope required")?,
                &plan.request.dialect,
            )
        }
        AdapterRequest::Recover(lookup) => {
            if !matches!(lookup.version, VERSION | HISTORY_VERSION)
                || lookup.plan_id.len() != 64
                || !lookup.plan_id.bytes().all(|b| b.is_ascii_hexdigit())
                || lookup.target.is_empty()
            {
                return Err("refresh: invalid recovery lookup".into());
            }
            (&lookup.scope, &lookup.dialect)
        }
        AdapterRequest::InspectRelease(release) => {
            release.validate()?;
            (&release.scope, &release.dialect)
        }
    };
    if dialect != SchemaProfile::Snowflake.as_str() {
        return Err("refresh: Snowflake dialect required".into());
    }
    Ok(scope)
}

fn run(db: Db, request: AdapterRequest) -> Result<AdapterResponse> {
    match request {
        AdapterRequest::ExecuteFamilies(_) => {
            return Err("refresh: joint delivery requires SQLite".into())
        }
        AdapterRequest::Recover(lookup) => {
            let (plan, receipt) = inputs::replay(&db, &lookup)?.ok_or(NO_COMMITTED_RUN)?;
            lookup.accept(&plan, &receipt)?;
            Ok(AdapterResponse::Recovered {
                plan: Box::new(plan),
                receipt,
            })
        }
        AdapterRequest::InspectRelease(request) => {
            check_addresses(&db, request.targets.values().chain(&request.ordinary))?;
            let snapshot = inputs::inspect(&db, &request)?;
            request.accept(&snapshot)?;
            Ok(AdapterResponse::Release(snapshot))
        }
        AdapterRequest::Discover(plan) => {
            check_plan(&db, &plan, None)?;
            let now = db.now_ms()?;
            let result = inputs::discover(&db, &plan, now / 1000);
            match result {
                Ok(discovery) => {
                    check_plan(&db, &plan, Some(&discovery))?;
                    plan.accept_discovery(&discovery)?;
                    Ok(AdapterResponse::Discovered(discovery))
                }
                Err(error) => {
                    if let Some(&reason) = error.downcast_ref::<InputIssue>() {
                        plan.accept_unavailable(&plan.plan_id, &db.scope, reason)?;
                        return Ok(AdapterResponse::Unavailable {
                            plan_id: plan.plan_id,
                            scope: db.scope,
                            reason,
                        });
                    }
                    Err(error)
                }
            }
        }
        // Writes to a scope managed by TypeQL Server go through publish::refresh.
        AdapterRequest::Execute(plan) => {
            execute::publish(&db, &plan, &execute::Guard::standalone(&db))
                .map(AdapterResponse::Published)
        }
    }
}

/// The runner treats this bounded diagnostic as an interrupted Execute.
/// Only an exact archive lookup may then recover a receipt.
pub(crate) const UNCERTAIN: &str = "refresh: Snowflake publication outcome unknown ";
pub fn respond(request: AdapterRequest) -> std::result::Result<AdapterResponse, &'static str> {
    let db = validate(&request).and_then(Db::open);
    response(db.and_then(|db| run(db, request)))
}

/// Server reads use the archive selected by the trusted generation binding.
/// Writes must use the server's fenced refresh path, even in the default schema.
pub(crate) fn respond_for_generation(
    request: AdapterRequest,
    runs_schema: Option<&str>,
) -> std::result::Result<AdapterResponse, &'static str> {
    if matches!(request, AdapterRequest::Execute(_)) {
        return Ok(AdapterResponse::Error(
            "refresh: server writes require a fenced refresh".into(),
        ));
    }
    let db = validate(&request).and_then(|scope| Db::open_for_generation(scope, runs_schema));
    response(db.and_then(|db| run(db, request)))
}

fn response(result: Result<AdapterResponse>) -> std::result::Result<AdapterResponse, &'static str> {
    match result {
        Ok(response) => Ok(response),
        Err(error) if error.is::<execute::Interrupted>() => {
            match error
                .downcast_ref::<execute::Interrupted>()
                .and_then(|e| e.0.as_ref())
            {
                Some(detail) => Ok(AdapterResponse::Error(format!("{UNCERTAIN}{detail}"))),
                None => Err("Snowflake publication response lost"),
            }
        }
        Err(error) => {
            let message = error.to_string();
            let safe = message.len() <= 1024
                && !message.chars().any(char::is_control)
                && ["refresh: ", "stale: ", "registry: ", "check: "]
                    .iter()
                    .any(|p| message.starts_with(p));
            Ok(AdapterResponse::Error(if safe {
                message
            } else {
                "refresh: invalid Snowflake refresh metadata".into()
            }))
        }
    }
}

#[cfg(test)]
mod generation_tests;

#[cfg(test)]
mod tests {
    use super::*;
    fn address(database: &str, table: &str) -> Address {
        Address {
            database: database.into(),
            table: table.into(),
        }
    }
    #[test]
    fn distinguishes_quoted_paths_and_rejects_contextual_aliases() {
        let lower = address("s", "t");
        let upper = address("s", "T");
        assert!(check_paths("DB", [&lower, &upper, &lower]).is_ok());
        assert!(check_paths("DB", [&lower, &address("DB.s", "t")]).is_err());
        assert!(check_paths("DB", [&lower, &address("DB", "s.t")]).is_err());
        for name in [
            "_TQ_CHECKS",
            "_TQ_PUBLISH_REQUESTS",
            "_TQ_PUBLISH_LOCK",
            "TQ_SERVER_ACTIVE",
            "tq_server_releases",
            "_Tq_Server_Future",
        ] {
            assert!(check_paths("DB", [&address("DB.s", name)]).is_err());
        }
        assert_eq!(table(&address("DB.s", "T\"x")), r#""DB"."s"."T""x""#);
    }
    #[test]
    fn two_writers_in_the_current_database_fail_before_any_queries() {
        let (mut plan, receipt) = inputs::tests::publication();
        let db = Db::mock(receipt.scope, Box::new(|_| panic!("unexpected SQL")));
        plan.potential_aliases = vec![(address("DWH", "Other"), address("DB.DWH", "Other"))];
        assert!(check_plan(&db, &plan, None).is_err());
        plan.potential_aliases = vec![(address("DWH", "Other"), address("ANOTHER.DWH", "Other"))];
        assert!(check_plan(&db, &plan, None).is_ok());
    }

    #[test]
    fn companion_names_are_reserved_even_through_contextual_aliases() {
        assert!(check_paths("DB", [&address("DWH", "_TQ_ACCEPTED")]).is_err());
        let (plan, _) = inputs::tests::publication();
        let journal = address("DB.DWH", "Sales_CHANGES");
        assert!(check_companions("DB", [&plan.definition], [&journal]).is_err());
        let other = address("OTHER.DWH", "Sales_CHANGES");
        assert!(check_companions("DB", [&plan.definition], [&other]).is_ok());
    }

    #[test]
    fn rejects_foreign_or_short_recovery_before_loading_any_settings() {
        let mut lookup = RecoveryRequest {
            version: VERSION,
            plan_id: "a".repeat(64),
            target: "d.T".into(),
            scope: AccessScope {
                connection: "C".into(),
                role: "R".into(),
                policy: "P".into(),
            },
            dialect: "sqlite".into(),
        };
        assert!(validate(&AdapterRequest::Recover(lookup.clone())).is_err());
        lookup.dialect = "snowflake".into();
        assert!(validate(&AdapterRequest::Recover(lookup.clone())).is_ok());
        lookup.plan_id.truncate(10);
        assert!(validate(&AdapterRequest::Recover(lookup)).is_err());
    }
}
