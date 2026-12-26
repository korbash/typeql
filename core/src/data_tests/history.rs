//! History verification is recomputed from one immutable supplier prefix.
//! Pinning belongs to the consumer, not to the cache of a saved publication.
use super::{
    batch::{self, Batch},
    *,
};
use crate::{
    history::{self, Kind},
    sql::data_tests::history as sql,
    statistics::{AccessScope, Check, CheckKind, Evidence, HistoryInput, StatisticsManifest, Unit},
    storage::bindings::constraints::{identity, scan, ReadConstraint},
    PublishedModel,
};
use std::collections::BTreeSet;
use typeql_protocol::refresh::{Address, HistoryContract, SchemaProfile};

impl PublishedModel {
    /// Each input covers all deliveries through source.version in this slice.
    pub fn history_statistics_manifest(
        &self,
        scope: AccessScope,
        slice: Option<String>,
        registries: &[HistoryInput],
    ) -> Result<StatisticsManifest> {
        if registries.is_empty() {
            return self.statistics_manifest(scope, slice);
        }
        let Some(pin) = slice.as_deref().filter(|s| !s.trim().is_empty()) else {
            return Err(CoreError::Invalid(
                "history verification requires a pinned slice".into(),
            ));
        };
        let profile = registries[0].profile;
        if registries.iter().any(|r| r.profile != profile) {
            return Err(CoreError::Invalid("mixed history schema profiles".into()));
        }
        let inputs = Inputs {
            profile,
            scope: &scope,
            slice: pin,
            registries,
        };
        let batch = self
            .with_reader(|store| Batch::build_pinned(store, Default::default(), Some(&inputs)))?;
        Ok(batch.manifest(scope, slice))
    }
}

pub(super) struct Inputs<'a> {
    profile: SchemaProfile,
    scope: &'a AccessScope,
    slice: &'a str,
    registries: &'a [HistoryInput],
}

type Sources = BTreeMap<String, String>;

struct Record<'a, 'r> {
    store: &'a Store,
    rows: &'a TestRelation<'r>,
    inputs: Sources,
}

impl Record<'_, '_> {
    fn append(
        &self,
        batch: &mut Batch,
        claim: sql::Claim,
        prerequisites: Vec<String>,
    ) -> Result<String> {
        let sql::Claim {
            kind,
            unit,
            guarantee,
            queries: (violations, summary),
        } = claim;
        self.register(
            batch,
            kind,
            unit,
            guarantee,
            prerequisites,
            Evidence::Sql {
                sql: violations,
                parameters: vec![],
            },
            Some(summary),
        )
    }

    fn missing(&self, batch: &mut Batch, kind: CheckKind, reason: &str) -> Result<String> {
        self.register(
            batch,
            kind,
            Unit::Keys,
            reason.into(),
            vec![],
            Evidence::NoEvidence {
                reason: reason.into(),
            },
            None,
        )
    }

    fn register(
        &self,
        batch: &mut Batch,
        kind: CheckKind,
        unit: Unit,
        guarantee: String,
        prerequisites: Vec<String>,
        evidence: Evidence,
        summary: Option<String>,
    ) -> Result<String> {
        let guarantee = format!("{} — {guarantee}", self.rows.representation.name);
        let row_rule = (unit == Unit::Rows && kind != CheckKind::Reference).then_some(&evidence);
        let id = fingerprint(&(
            "history",
            self.rows.binding,
            &self.inputs,
            kind,
            unit,
            &guarantee,
            &prerequisites,
            row_rule,
        ))?;
        let declarations = origin(self.store, self.rows.binding)?
            .into_iter()
            .map(|o| crate::lua_boundary::DeclarationLocation {
                path: o.path,
                line: o.line,
            })
            .collect();
        let check = Check {
            id: id.clone(),
            kind,
            unit,
            guarantee,
            prerequisites,
            evidence,
            declarations,
        };
        if check.checks_population() {
            batch.coverage(
                self.store,
                self.rows,
                batch::Role::Definition,
                &id,
                &check.evidence,
            )?;
        }
        batch.comparison(
            batch::Plan::Recomputed,
            None,
            self.inputs.clone(),
            summary,
            check,
        )?;
        Ok(id)
    }
}

/// Keep explicit diagnostics for violations of prerequisite checks. Lack
/// of evidence can block a pass, but cannot turn a counterexample into one.
fn schedule(
    claims: Vec<sql::Claim>,
    mut prerequisites: Vec<String>,
    mut register: impl FnMut(sql::Claim, Vec<String>) -> Result<String>,
) -> Result<Vec<String>> {
    let mut values = vec![];
    let mut population = None;
    let mut deliveries = vec![];
    let mut conflicts = vec![];
    for claim in claims {
        if matches!(
            claim.kind,
            CheckKind::Coverage | CheckKind::Image | CheckKind::Current
        ) {
            population = Some(claim);
        } else if claim.kind == CheckKind::HistoryConflict {
            conflicts.push(claim);
        } else if claim.unit == Unit::Facts {
            values.push(claim);
        } else {
            let delivery = claim.kind == CheckKind::HistoryDelivery;
            let id = register(claim, vec![])?;
            if delivery {
                deliveries.push(id.clone());
            }
            prerequisites.push(id);
        }
    }
    // A counterexample is conclusive on its own. Absence of conflicts
    // requires an independently verified prefix and all its deliveries.
    deliveries.sort();
    deliveries.dedup();
    for claim in conflicts {
        prerequisites.push(register(claim, deliveries.clone())?);
    }
    prerequisites.sort();
    prerequisites.dedup();
    // Values compare only keys having multiplicity one on both sides.
    // Certify the population before allowing any such comparison to pass.
    let coverage = register(
        population.ok_or("absent history coverage claim")?,
        prerequisites,
    )?;
    let mut verified = vec![coverage.clone()];
    for claim in values {
        verified.push(register(claim, vec![coverage.clone()])?);
    }
    Ok(verified)
}

struct History<'a> {
    rows: TestRelation<'a>,
    contract: HistoryContract,
    source: Address,
    domain: history::Domain,
}

impl History<'_> {
    fn verify(
        &self,
        store: &Store,
        batch: &mut Batch,
        inputs: Option<&Inputs<'_>>,
    ) -> Result<Vec<String>> {
        let rows = &self.rows;
        let mut record = Record {
            store,
            rows,
            inputs: batch::inputs(store, rows.binding, rows.representation)?,
        };
        let mut required = vec![];
        match sql::accepted(store, rows, &self.contract) {
            Ok(claims) => {
                for claim in claims {
                    required.push(record.append(batch, claim, vec![])?);
                }
            }
            // One column whose branches have unrelated scalar types cannot be
            // read by an independent query. The other tables still can.
            Err(error) => required.push(record.missing(
                batch,
                CheckKind::Coverage,
                &error.data_test_reason()?,
            )?),
        }
        let Some((pins, _)) = inputs.and_then(|pins| {
            pins.registries
                .iter()
                .find(|r| r.source.address == self.source)
                .map(|r| (pins, r))
        }) else {
            required.push(record.missing(
                batch,
                CheckKind::Coverage,
                "Для сверки всех состояний и их поставок нужен полный закреплённый реестр",
            )?);
            return Ok(required);
        };
        let profile = pins.profile;
        let mut definition =
            crate::refresh::history_definition(store, &rows.representation.name, profile.as_str())?;
        let family = pins
            .registries
            .iter()
            .filter(|r| r.family.as_ref().unwrap_or(&r.source.address) == &self.source)
            .collect::<Vec<_>>();
        let contract = fingerprint(&(profile, pins.scope, pins.slice, &family, &self.contract))?;
        for input in &family {
            definition.input = Some(input.source.address.clone());
            if let Err(reason) = definition.validate_prefix(&input.source, &input.batches) {
                required.push(record.missing(
                    batch,
                    CheckKind::Coverage,
                    &format!("Не подтверждён префикс поставок — {reason}"),
                )?);
                return Ok(required);
            }
            let (db, table) = rows
                .representation
                .storage
                .table()
                .ok_or("missing history table")?;
            let batches = format!("{table}{}", typeql_protocol::refresh::BATCHES_SUFFIX);
            let source = &input.source.address;
            ReadConstraint::excluding(rows.representation)?
                .verify_scan(&scan(&source.database, &source.table))?;
            for address in [
                batch::address(db, &batches),
                batch::address(&source.database, &source.table),
            ] {
                record.inputs.insert(address, contract.clone());
            }
        }
        let mut verified = required.clone();
        match sql::deliveries(store, rows, &definition, &family) {
            Ok(claims) => {
                verified.extend(schedule(claims, required, |claim, deps| {
                    record.append(batch, claim, deps)
                })?);
                // deliveries compares the full (ID, revision) population and
                // every remaining column with the decoded input.
                batch.pin_population(rows, rows.columns.keys().cloned().collect());
            }
            Err(error) => {
                verified.push(record.missing(
                    batch,
                    CheckKind::Coverage,
                    &error.data_test_reason()?,
                )?);
            }
        }
        Ok(verified)
    }
}

impl TestRelation<'_> {
    /// Direction matters here. One column can supply both a component of
    /// the stable key and one or more logical reference components.
    pub(crate) fn history_columns(&self, store: &Store) -> Result<BTreeMap<Vec<String>, String>> {
        let mut columns = BTreeMap::new();
        let mut fetch = store.fetch();
        for equation in &self.equations {
            let Some(name) = &equation.column else {
                continue;
            };
            if let Some((_, path)) = history::projection(equation.target, &mut fetch)? {
                columns.entry(path).or_insert_with(|| name.clone());
            }
        }
        Ok(columns)
    }
}

/// Pair physical slots by the exact projection on the resolved history.
/// Field names alone cannot determine a receiver or the order of ID roles.
fn projections(store: &Store, rows: &TestRelation<'_>) -> Result<BTreeMap<String, Vec<String>>> {
    let mut paths = BTreeMap::new();
    for slot in &rows.equations {
        let Some(column) = &slot.column else {
            continue;
        };
        if let Some((_, path)) = history::projection(slot.target, &mut store.fetch())? {
            if column == &slot.label {
                paths.insert(column.clone(), path);
            } else {
                paths.entry(column.clone()).or_insert(path);
            }
        }
    }
    Ok(paths)
}

fn snapshot(
    store: &Store,
    rows: &TestRelation<'_>,
    source: &History<'_>,
    current: bool,
    previous: &crate::sql::data_tests::scope::Previous,
) -> Result<(Vec<sql::Claim>, BTreeSet<String>)> {
    if rows.representation.optional || !rows.representation.row_conditions().is_empty() {
        return Err(CoreError::UnavailableReference(
            "для сверки нужно полное перечисление множества".into(),
        ));
    }
    let base = projections(store, &source.rows)?;
    let target = projections(store, rows)?;
    let mut keys = Vec::with_capacity(source.contract.key.len());
    for column in &source.contract.key {
        let path = base.get(column).ok_or("missing history id component")?;
        let name = target
            .iter()
            .filter(|(_, projection)| *projection == path)
            .map(|(name, _)| name)
            .min_by_key(|name| !rows.key.contains(name))
            .ok_or_else(|| {
                CoreError::UnavailableReference(format!(
                    "не удалось независимо восстановить {}",
                    path.join(".")
                ))
            })?;
        keys.push(name.clone());
    }
    let mut values = vec![];
    if current {
        for (name, path) in &target {
            if keys.contains(name) {
                continue;
            }
            if let Some((column, _)) = base.iter().find(|(_, p)| p == &path) {
                if !source.contract.key.contains(column) {
                    values.push((name.clone(), column.clone()));
                }
            } else {
                return Err(CoreError::UnavailableReference(format!(
                    "нет независимого значения для {name}"
                )));
            }
        }
    }
    let claims = sql::snapshot(
        rows,
        &source.rows,
        &source.contract,
        &keys,
        &values,
        current,
        previous,
    )?;
    let columns = keys
        .into_iter()
        .chain(values.into_iter().map(|(name, _)| name))
        .collect();
    Ok((claims, columns))
}

pub(super) fn append(store: &Store, batch: &mut Batch, pins: Option<&Inputs<'_>>) -> Result<()> {
    let published = store.published_bindings(BindingKind::Table)?;
    let mut sources = vec![];
    let mut tables = vec![];
    let mut scans = BTreeSet::new();
    for (binding, entry) in &published {
        let Contract::Representation(rep) = &entry.contract else {
            continue;
        };
        scans.insert(identity(rep)?);
        let cell = rep.domain.cell(store)?;
        let Some(domain) = history::domain(cell, &mut store.fetch())? else {
            continue;
        };
        let rows = TestRelation::new(store, binding, rep)?;
        if let (Kind::History, crate::refresh::Fill::Changes(changes)) = (&domain.kind, &rep.fill) {
            let Some(contract) = crate::storage::bindings::history::contract(store, rep)? else {
                return Err(CoreError::Internal("missing history contract".into()));
            };
            scans.insert(format!(
                "{}{}",
                identity(rep)?,
                typeql_protocol::refresh::BATCHES_SUFFIX
            ));
            sources.push(History {
                rows,
                contract,
                source: changes.input.clone(),
                domain,
            });
        } else if matches!(domain.kind, Kind::Identity | Kind::Current) {
            tables.push((domain, rows));
        }
    }
    if let Some(inputs) = pins {
        let profile = inputs.profile;
        let scans = scans
            .iter()
            .map(|name| profile.scan_key(name))
            .collect::<BTreeSet<_>>();
        let mut seen = BTreeSet::new();
        for input in inputs.registries {
            if !seen.insert(profile.key(&input.source.address))
                || !sources
                    .iter()
                    .any(|h| &h.source == input.family.as_ref().unwrap_or(&input.source.address))
            {
                return Err(CoreError::Invalid(
                    "unknown or duplicate supplier registry".into(),
                ));
            }
            if scans.contains(&profile.key(&input.source.address)) {
                return Err(CoreError::Invalid(
                    "aliased supplier table cannot verify history independently".into(),
                ));
            }
        }
    }
    let mut verified = BTreeMap::new();
    for source in &sources {
        verified.insert(source.rows.binding, source.verify(store, batch, pins)?);
    }
    for source in &sources {
        reference(
            store,
            batch,
            &source.rows,
            &sources,
            &verified,
            &verified[source.rows.binding],
        )?;
    }
    for (domain, rows) in tables {
        let current = matches!(domain.kind, Kind::Current);
        let kind = if current {
            CheckKind::Current
        } else {
            CheckKind::Image
        };
        let mut record = Record {
            store,
            rows: &rows,
            inputs: batch::inputs(store, rows.binding, rows.representation)?,
        };
        let input = history::source_history(domain.cell, &mut store.fetch())?;
        let source = sources
            .iter()
            .find(|h| input.as_ref().is_some_and(|d| d.cell == h.domain.cell));
        let independent = ReadConstraint::excluding(rows.representation)?;
        let Some(source) = source.filter(|h| independent.allows(h.rows.representation)) else {
            record.missing(
                batch,
                kind,
                "Нет независимой истории для проверки этого среза",
            )?;
            continue;
        };
        record.inputs.extend(batch::inputs(
            store,
            source.rows.binding,
            source.rows.representation,
        )?);
        let proved = match snapshot(store, &rows, source, current, &batch.previous) {
            Ok((claims, columns)) => {
                let sources = verified[source.rows.binding].clone();
                let proved = schedule(claims, sources, |claim, deps| {
                    record.append(batch, claim, deps)
                })?;
                if batch.pinned.contains_key(source.rows.binding) {
                    batch.pin_population(&rows, columns);
                }
                proved
            }
            Err(error) => {
                vec![record.missing(batch, kind, &error.data_test_reason()?)?]
            }
        };
        reference(store, batch, &rows, &sources, &verified, &proved)?;
    }
    Ok(())
}

/// The sets that the branches of a field promise, each with the versions of
/// its branches. One set for all of them needs no versions.
fn promised(
    store: &Store,
    domain: &history::Domain,
    field: &str,
    metric: CellId,
) -> Result<Vec<(history::Domain, Vec<i64>)>> {
    let mut fetch = store.fetch();
    if domain.contract.is_none() {
        if let Some(target) = history::reference(metric, &mut fetch)? {
            return Ok(vec![(target, vec![])]);
        }
    }
    let mut targets = BTreeMap::new();
    for (&label, fields) in &domain.branches {
        let Some(&declared) = fields.get(field) else {
            continue;
        };
        if let Some(target) = history::reference(declared, &mut fetch)? {
            targets
                .entry(target.cell)
                .or_insert_with(|| (target, vec![]))
                .1
                .push(label);
        }
    }
    Ok(targets.into_values().collect())
}

fn reference(
    store: &Store,
    batch: &mut Batch,
    rows: &TestRelation<'_>,
    sources: &[History<'_>],
    verified: &BTreeMap<&str, Vec<String>>,
    origin: &[String],
) -> Result<()> {
    let Some(domain) =
        history::domain(rows.representation.domain.cell(store)?, &mut store.fetch())?
    else {
        return Ok(());
    };
    let columns = rows.history_columns(store)?;
    for (field, metric) in &domain.fields {
        if history::structural_role(field)
            || (domain.contract.is_none()
                && !columns.keys().any(|path| path.first() == Some(field)))
        {
            continue;
        }
        for (target, labels) in promised(store, &domain, field, *metric)? {
            // Each group of versions has a check of its own.
            let subject = match labels.as_slice() {
                [] => field.clone(),
                labels => {
                    let labels = labels.iter().map(ToString::to_string).collect::<Vec<_>>();
                    format!("{field} в версиях {}", labels.join(", "))
                }
            };
            let family_promise = target.kind == Kind::Known && domain.contract.is_some();
            if target.kind == Kind::Known && !family_promise {
                // A direct field is evidence. A narrower target is verified by
                // the logical reference assertion over its exact population.
                continue;
            }
            let input = match target.kind {
                Kind::Known => {
                    let history =
                        crate::storage::bindings::history::family_history(store, &target)?;
                    if history
                        .contract
                        .as_ref()
                        .is_some_and(|c| c.allows_waiting())
                    {
                        continue;
                    }
                    Some(history)
                }
                Kind::Current | Kind::Identity => {
                    history::source_history(target.cell, &mut store.fetch())?
                }
                Kind::History => Some(target.clone()),
                _ => None,
            };
            let mut record = Record {
                store,
                rows,
                inputs: batch::inputs(store, rows.binding, rows.representation)?,
            };
            let independent = ReadConstraint::excluding(rows.representation)?;
            let Some(base) = sources.iter().find(|h| {
                input.as_ref().is_some_and(|d| d.same_states(&h.domain))
                    && (independent.allows(h.rows.representation)
                        // For self references the physical state keys and
                        // reference fields are independent roles of one bag.
                        || family_promise && rows.binding == h.rows.binding)
            }) else {
                record.missing(
                    batch,
                    CheckKind::Reference,
                    &format!("{subject} — нет независимой истории цели ссылки"),
                )?;
                continue;
            };
            let mut probes = vec![];
            for mut path in crate::storage::bindings::history::key_paths(&target)? {
                path.insert(0, field.clone());
                if let Some(column) = columns.get(&path) {
                    probes.push(column.clone());
                }
            }
            record.inputs.extend(batch::inputs(
                store,
                base.rows.binding,
                base.rows.representation,
            )?);
            let version = columns
                .get(["version".to_owned()].as_slice())
                .map(String::as_str);
            let promise = match (labels.is_empty(), version) {
                (true, _) => None,
                (false, Some(version)) => Some((version, labels.as_slice())),
                (false, None) => {
                    record.missing(
                        batch,
                        CheckKind::Reference,
                        &format!(
                            "{subject} — ветви обещают разные множества, а колонки версии нет"
                        ),
                    )?;
                    continue;
                }
            };
            match sql::reference(
                rows,
                promise,
                &probes,
                &base.rows,
                &base.contract,
                target.kind,
                &batch.previous,
            ) {
                Ok(claim) => {
                    let mut prerequisites = origin.to_vec();
                    prerequisites.extend_from_slice(&verified[base.rows.binding]);
                    prerequisites.sort();
                    prerequisites.dedup();
                    record.append(batch, claim, prerequisites)?;
                    // A single-key image can also witness the generic reference
                    // obligation. Do not elide subset or joint identity checks.
                    if let [column] = probes.as_slice() {
                        // The selected base already proves same_states (same
                        // family and complete set of branches). A filter over
                        // an image/current, however, requires a separate proof.
                        let exact = history::domain(target.cell, &mut store.fetch())?.is_some_and(
                            |resolved| resolved.kind == target.kind && resolved.cell == target.cell,
                        );
                        if exact
                            && promise.is_none()
                            && batch.pinned.contains_key(base.rows.binding)
                        {
                            if let Some(checked) = batch.pinned.get_mut(rows.binding) {
                                let domain = store
                                    .cell_dimension_domain(&target.cell)?
                                    .ok_or("missing history reference domain")?
                                    .key()?;
                                for slot in &rows.equations {
                                    if slot.column.as_ref() == Some(column)
                                        && checked.slots.contains(&slot.label)
                                    {
                                        checked.references.insert(slot.label.clone(), domain);
                                    }
                                }
                            }
                        }
                    }
                }
                Err(error) => {
                    record.missing(
                        batch,
                        CheckKind::Reference,
                        &format!("{subject} — {}", error.data_test_reason()?),
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn list(
    store: &Store,
    rows: &TestRelation<'_>,
    tests: &mut Vec<DataTest>,
) -> Result<()> {
    if !matches!(&rows.representation.fill, crate::refresh::Fill::Changes(_)) {
        return Ok(());
    }
    let Some(history) = crate::storage::bindings::history::contract(store, rows.representation)?
    else {
        return Ok(());
    };
    let (database, storage) = rows
        .representation
        .storage
        .table()
        .ok_or("missing history table")?;
    let table = &rows.representation.name;
    for claim in sql::accepted(store, rows, &history)? {
        let kind = match claim.kind {
            CheckKind::FactVersion => "fact_version",
            CheckKind::NotNull => "not_null",
            CheckKind::ValueType => "value_type",
            CheckKind::When => "when",
            CheckKind::HistoryState => "history_state",
            _ => return Err(CoreError::Internal("unexpected history row check".into())),
        };
        let fingerprint = fingerprint(&(
            rows.binding,
            &history,
            kind,
            &claim.guarantee,
            &claim.queries.0,
        ))?;
        let result_columns =
            sql::key_columns(rows, &history, claim.kind == CheckKind::HistoryState)?;
        tests.push(DataTest {
            id: format!("{kind}:{table}:history:{fingerprint}"),
            fingerprint,
            check: kind.into(),
            table: table.clone(),
            storage: TestStorage {
                database: database.into(),
                table: storage.into(),
            },
            columns: rows.columns.keys().cloned().collect(),
            subject: None,
            premises: vec![],
            description: claim.guarantee,
            origin: origin(store, rows.binding)?,
            outcome: QUERY.into(),
            reason: None,
            sql: Some(claim.queries.0),
            result_columns,
            error: None,
        });
    }
    Ok(())
}

#[test]
fn value_comparisons_require_independent_coverage_on_both_sides() -> Result<()> {
    for population in [CheckKind::Coverage, CheckKind::Current, CheckKind::Image] {
        let claim = |kind, unit, name: &str| sql::Claim {
            kind,
            unit,
            guarantee: name.into(),
            queries: Default::default(),
        };
        let claims = vec![
            claim(CheckKind::HistoryBatch, Unit::Facts, "first"),
            claim(population, Unit::Keys, "both"),
            claim(CheckKind::HistoryConflict, Unit::Keys, "conflict"),
            claim(CheckKind::HistoryDelivery, Unit::Groups, "rows"),
            claim(CheckKind::HistoryDelivery, Unit::Groups, "catalog"),
            claim(CheckKind::StoredFormula, Unit::Facts, "payload"),
        ];
        let mut graph = BTreeMap::new();
        let proved = schedule(claims, vec!["independent".into()], |claim, deps| {
            graph.insert(claim.guarantee.clone(), deps);
            Ok(claim.guarantee)
        })?;
        assert!(graph["catalog"].is_empty());
        assert!(graph["rows"].is_empty());
        assert_eq!(graph["conflict"], ["catalog", "rows"]);
        assert_eq!(
            graph["both"],
            ["catalog", "conflict", "independent", "rows"]
        );
        assert_eq!(graph["first"], ["both"]);
        assert_eq!(graph["payload"], ["both"]);
        assert_eq!(proved, ["both", "first", "payload"]);
    }
    Ok(())
}
