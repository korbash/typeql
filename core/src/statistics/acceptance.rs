use super::*;
use std::collections::{BTreeSet, VecDeque};

type Counts = Result<Vec<u64>, Rejection>;

impl StatisticsManifest {
    /// Validate the complete owner reply before exposing jobs to a runner.
    /// Counter bindings and prerequisites may cross wire validation pages.
    pub fn validate_catalog(
        &self,
        scope: &AccessScope,
        slice: Option<&str>,
    ) -> Result<(), Rejection> {
        if self.version != FORMAT_VERSION || self.compiler != crate::ENGINE_HASH {
            return Err(Rejection::Version);
        }
        if self.model.trim().is_empty() {
            return Err(Rejection::Model);
        }
        if self.dialect.trim().is_empty() {
            return Err(Rejection::Dialect);
        }
        if &self.scope != scope || !self.valid_scope() {
            return Err(Rejection::Scope);
        }
        if self.slice.as_deref() != slice || slice.is_some_and(|id| id.trim().is_empty()) {
            return Err(Rejection::Slice);
        }
        self.check_schema().map(|_| ())
    }

    fn valid_scope(&self) -> bool {
        [&self.scope.connection, &self.scope.role, &self.scope.policy]
            .iter()
            .all(|id| !id.trim().is_empty())
    }

    /// Validate a completed cycle against the *current* manifest. Missing jobs
    /// mean an unfinished cycle. A job that ran unsuccessfully is instead an
    /// explicit result and blocks only its outputs and their dependants.
    pub fn accept(&self, run: &CompletedRun, context: &AcceptanceContext) -> AcceptanceReport {
        match self.validate(run, context, FORMAT_VERSION, Vec::new()) {
            Ok(report) => report,
            Err(reason) => AcceptanceReport {
                run_id: run.id(),
                rejection: Some(reason),
                jobs: BTreeMap::new(),
                checks: BTreeMap::new(),
                freshness: BTreeMap::new(),
                observations: Vec::new(),
                snapshot: StatisticsSnapshot::default(),
            },
        }
    }

    /// Reuse measurements from a complete, independently validated cycle.
    /// Never publish a check verdict for a different model. Even equal local
    /// revision numbers do not establish that the models are the same.
    pub fn planning_snapshot(
        &self,
        original: &StatisticsManifest,
        run: &CompletedRun,
        context: &AcceptanceContext,
    ) -> StatisticsSnapshot {
        if self.version != original.version
            || self.compiler != original.compiler
            || self.dialect != original.dialect
            || self.scope != original.scope
            || self.slice != original.slice
            || self.model.trim().is_empty()
        {
            return StatisticsSnapshot::default();
        }
        let Ok(mut report) = original.validate(run, context, FORMAT_VERSION, Vec::new()) else {
            return StatisticsSnapshot::default();
        };
        let Ok(order) = self.check_schema() else {
            return StatisticsSnapshot::default();
        };

        // The original validation bound the answers to their entire jobs.
        // Compare the current SQL, parameters, inputs and counter bindings
        // before allowing a logical count or a prerequisite from that job.
        let answers = run
            .results
            .iter()
            .filter(|answer| !report.jobs.contains_key(&answer.job))
            .map(|answer| (&answer.job, &answer.fingerprint))
            .collect::<BTreeMap<_, _>>();
        let mut jobs = BTreeSet::new();
        let mut witnessed = BTreeSet::<&String>::new();
        for job in &self.jobs {
            if answers.get(&job.id).copied() != Some(&job.fingerprint()) {
                continue;
            }
            jobs.insert(&job.id);
            for counter in &job.columns {
                if let CounterSource::Violations { checks } = &counter.source {
                    witnessed.extend(checks);
                }
            }
        }

        let previous = original
            .checks
            .iter()
            .map(|check| (&check.id, check))
            .collect::<BTreeMap<_, _>>();
        let mut passed = BTreeSet::<&String>::new();
        for check in order {
            let Some(before) = previous.get(&check.id) else {
                continue;
            };
            if matches!(report.checks.get(&check.id), Some(CheckResult::Pass { .. }))
                && (!matches!(check.evidence, Evidence::Sql { .. })
                    || witnessed.contains(&check.id))
                && check.prerequisites.iter().all(|id| passed.contains(id))
                && before.same_claim(check)
            {
                passed.insert(&check.id);
            }
        }
        // The consumer's executor is trusted to have measured the declared
        // full count. The current generator independently binds its key,
        // fingerprint and sole physical input. Changes to other counters in
        // that scan cannot affect R. Never execute saved SQL or reuse a check
        // verdict through this exception.
        let current = self
            .jobs
            .iter()
            .filter_map(Job::full_count)
            .collect::<BTreeSet<_>>();
        let counts = original
            .jobs
            .iter()
            .filter_map(|job| {
                let (key, fingerprint, input) = job.full_count()?;
                current
                    .contains(&(key, fingerprint, input))
                    .then_some((&job.id, key, fingerprint))
            })
            .collect::<BTreeSet<_>>();
        report.observations.retain(|item| {
            item.rejection.is_none()
                && (jobs.contains(&item.job)
                    || (item.origin == Origin::FullCount
                        && counts.contains(&(&item.job, &item.key, &item.fingerprint))))
                && item.prerequisites.iter().all(|id| passed.contains(id))
        });
        // New inclusions may expose contradictions even with identical jobs.
        self.reconcile(&mut report.observations, |id| passed.contains(id))
    }

    pub(super) fn validate(
        &self,
        run: &CompletedRun,
        context: &AcceptanceContext,
        version: u32,
        observations: Vec<Measurement>,
    ) -> Result<AcceptanceReport, Rejection> {
        let estimated = self.check_context(run, context, version)?;
        let order = self.check_schema()?;
        run.check_sources(self)?;
        let jobs = self
            .jobs
            .iter()
            .map(|job| (job.id.as_str(), job))
            .collect::<BTreeMap<_, _>>();
        let mut answers = BTreeMap::new();
        for answer in &run.results {
            let id = answer.job.as_str();
            let Some(job) = jobs.get(id) else {
                return Err(Rejection::UnknownJob { job: id.to_owned() });
            };
            let counts = if answer.slice != self.slice {
                Err(Rejection::Slice)
            } else if job.fingerprint() != answer.fingerprint {
                Err(Rejection::Fingerprint)
            } else {
                job.counts(&answer.outcome).and_then(|counts| {
                    run.check_slice(job)?;
                    Ok(counts)
                })
            };
            let prior = answers.entry(id).or_insert_with(|| counts.clone());
            if *prior != counts {
                *prior = Err(Rejection::InconsistentRetry);
            }
        }

        let mut report = AcceptanceReport {
            run_id: run.id(),
            rejection: None,
            jobs: BTreeMap::new(),
            checks: BTreeMap::new(),
            freshness: BTreeMap::new(),
            observations,
            snapshot: StatisticsSnapshot::default(),
        };
        for check in &self.checks {
            if let Some(result) = run.evaluate(&check.evidence) {
                report.checks.insert(check.id.clone(), result);
            }
            if let Some(age) = run.freshness(&check.evidence) {
                report.freshness.insert(check.id.clone(), age);
            }
        }
        for job in &self.jobs {
            let Some(counts) = answers.get(job.id.as_str()) else {
                return Err(Rejection::MissingJob {
                    job: job.id.clone(),
                });
            };
            if let Err(reason) = counts {
                report.jobs.insert(job.id.clone(), reason.clone());
            }
            for (index, counter) in job.columns.iter().enumerate() {
                let value = counts.as_ref().map(|row| row[index]);
                match &counter.source {
                    CounterSource::Violations { checks } => {
                        let outcome = match value {
                            Ok(0) => CheckResult::Pass { violations: 0 },
                            Ok(violations) => CheckResult::Fail { violations },
                            Err(reason @ Rejection::NoEvidence { .. }) => CheckResult::NoEvidence {
                                reason: reason.clone(),
                            },
                            Err(reason) => CheckResult::Error {
                                reason: reason.clone(),
                            },
                        };
                        for check in checks {
                            report.checks.insert(check.clone(), outcome.clone());
                        }
                    }
                    CounterSource::Observation {
                        key,
                        fingerprint,
                        prerequisites,
                        origin,
                    } => {
                        report.observations.push(Measurement {
                            job: job.id.clone(),
                            column: counter.column.clone(),
                            key: key.clone(),
                            origin: *origin,
                            fingerprint: fingerprint.clone(),
                            prerequisites: prerequisites.clone(),
                            value: value.ok(),
                            estimated,
                            rejection: value.err().cloned(),
                        });
                    }
                }
            }
        }

        // All counters must be in before any prerequisite is evaluated.
        // Topological order makes the result independent of job order.
        for check in order {
            let reason = match &check.evidence {
                Evidence::NoEvidence { reason } => Some(Rejection::NoEvidence {
                    reason: reason.clone(),
                }),
                _ if matches!(report.checks.get(&check.id), Some(CheckResult::Pass { .. })) => {
                    blocked(&report.checks, &check.prerequisites)
                }
                _ if !report.checks.contains_key(&check.id) => Some(Rejection::NoEvidence {
                    reason: "missing check evidence".into(),
                }),
                _ => None,
            };
            if let Some(reason) = reason {
                report
                    .checks
                    .insert(check.id.clone(), CheckResult::NoEvidence { reason });
            }
        }
        for item in &mut report.observations {
            if item.rejection.is_none() {
                item.rejection = blocked(&report.checks, &item.prerequisites);
            }
        }
        report.snapshot = self.reconcile(&mut report.observations, |id| {
            matches!(report.checks.get(id), Some(CheckResult::Pass { .. }))
        });
        Ok(report)
    }

    fn check_context(
        &self,
        run: &CompletedRun,
        context: &AcceptanceContext,
        version: u32,
    ) -> Result<bool, Rejection> {
        if self.version != version
            || self.compiler != crate::ENGINE_HASH
            || run.version != self.version
            || run.compiler != self.compiler
        {
            return Err(Rejection::Version);
        }
        if self.model.trim().is_empty() || self.model != run.model {
            return Err(Rejection::Model);
        }
        if self.dialect.trim().is_empty() || self.dialect != run.dialect {
            return Err(Rejection::Dialect);
        }
        if self.scope != run.scope || self.scope != context.scope || !self.valid_scope() {
            return Err(Rejection::Scope);
        }
        if self.slice != run.slice
            || self
                .slice
                .iter()
                .chain(&context.slice)
                .any(|s| s.trim().is_empty())
        {
            return Err(Rejection::Slice);
        }
        let age = context
            .now
            .checked_sub(run.observed_at)
            .ok_or(Rejection::Future)?;
        match (&run.slice, &context.slice) {
            (Some(a), Some(b)) if a == b => Ok(false),
            (Some(_), Some(_)) => Err(Rejection::Slice),
            _ => match context.max_age {
                Some(limit) if age <= limit => Ok(true),
                Some(_) => Err(Rejection::Expired),
                None => Err(Rejection::UnknownAgePolicy),
            },
        }
    }

    /// Reject ambiguous bindings, dangling dependencies and cycles before
    /// evaluating any results. The manifest itself comes from the generator.
    fn check_schema(&self) -> Result<Vec<&Check>, Rejection> {
        let mut checks = BTreeMap::new();
        for check in &self.checks {
            if check.id.trim().is_empty() || checks.insert(&check.id, check).is_some() {
                return Err(invalid(&format!("empty or duplicate check ID: {}", check.guarantee)));
            }
            match &check.evidence {
                Evidence::NoEvidence { reason } if reason.trim().is_empty() => {
                    return Err(invalid("missing evidence reason"))
                }
                Evidence::Sql { sql, .. } if sql.trim().is_empty() => {
                    return Err(invalid("empty violations SQL"))
                }
                _ => {}
            }
        }
        for claim in &self.coverage {
            if claim.database.trim().is_empty()
                || claim.table.trim().is_empty()
                || claim.population.trim().is_empty()
                || claim.prerequisites.is_empty()
                || claim.prerequisites.iter().any(|id| {
                    !checks
                        .get(id)
                        .is_some_and(|check| check.checks_population())
                })
            {
                return Err(invalid("invalid population coverage prerequisite"));
            }
        }
        let mut bound = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for job in &self.jobs {
            if job.id.trim().is_empty()
                || !ids.insert(&job.id)
                || job.sql.trim().is_empty()
                || job.columns.is_empty()
                || job.inputs.is_empty()
                || job
                    .inputs
                    .iter()
                    .any(|(key, value)| key.trim().is_empty() || value.trim().is_empty())
            {
                return Err(invalid("invalid job identity, SQL, inputs or columns"));
            }
            let mut columns = BTreeSet::new();
            let has_check = job
                .columns
                .iter()
                .any(|column| matches!(column.source, CounterSource::Violations { .. }));
            for counter in &job.columns {
                if counter.column.trim().is_empty() || !columns.insert(&counter.column) {
                    return Err(invalid("empty or duplicate column"));
                }
                match &counter.source {
                    CounterSource::Violations { checks: targets } => {
                        if targets.is_empty()
                            || targets.iter().any(|id| {
                                !checks.get(id).is_some_and(|check| {
                                    matches!(check.evidence, Evidence::Sql { .. })
                                }) || !bound.insert(id)
                            })
                        {
                            return Err(invalid("invalid or duplicate check binding"));
                        }
                    }
                    CounterSource::Observation {
                        key,
                        fingerprint,
                        prerequisites,
                        origin,
                    } => {
                        if fingerprint.trim().is_empty()
                            || prerequisites.iter().any(|id| !checks.contains_key(id))
                        {
                            return Err(invalid("missing observation fingerprint or prerequisite"));
                        }
                        match key {
                            ObservationKey::Logical { population }
                                if population.trim().is_empty()
                                    || *origin != Origin::Summary
                                    || !has_check =>
                            {
                                return Err(invalid(
                                    "a logical size must be part of a check summary",
                                ));
                            }
                            ObservationKey::Physical { database, table }
                                if database.trim().is_empty()
                                    || table.trim().is_empty()
                                    || !prerequisites.is_empty() =>
                            {
                                return Err(invalid("a physical size counts all visible rows"));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        let mut ready = VecDeque::new();
        let mut remaining = BTreeMap::new();
        let mut downstream = BTreeMap::<_, Vec<_>>::new();
        for check in &self.checks {
            if matches!(check.evidence, Evidence::Sql { .. }) && !bound.contains(&check.id) {
                return Err(invalid("missing check counter"));
            }
            if check.prerequisites.is_empty() {
                ready.push_back(check);
            }
            remaining.insert(&check.id, check.prerequisites.len());
            for id in &check.prerequisites {
                if !checks.contains_key(id) {
                    return Err(invalid("unknown prerequisite"));
                }
                downstream.entry(id).or_default().push(check);
            }
        }
        let mut order = Vec::new();
        while let Some(check) = ready.pop_front() {
            order.push(check);
            for next in downstream.remove(&check.id).unwrap_or_default() {
                let left = remaining.get_mut(&next.id).unwrap();
                *left -= 1;
                if *left == 0 {
                    ready.push_back(next);
                }
            }
        }
        if order.len() != self.checks.len() {
            return Err(invalid("cyclic check prerequisites"));
        }
        Ok(order)
    }

    fn reconcile(
        &self,
        measurements: &mut [Measurement],
        passed: impl Fn(&String) -> bool,
    ) -> StatisticsSnapshot {
        let mut accepted = BTreeMap::new();
        let mut conflicts = BTreeSet::new();
        for item in measurements.iter().filter(|item| item.rejection.is_none()) {
            let Some(value) = item.value else { continue };
            let identity = (&self.scope, &self.slice, &self.dialect, &item.fingerprint);
            let bytes = rmp_serde::to_vec(&identity).expect("serializable observation identity");
            let observation = Observation {
                value,
                estimated: item.estimated,
                conditions: Sha256::digest(bytes).into(),
                uncovered: Default::default(),
            };
            if let Some(first) = accepted.insert(item.key.clone(), observation.clone()) {
                if first != observation {
                    conflicts.insert(item.key.clone());
                }
            }
        }

        // Do not pick a provider for a disputed object. For compatible
        // providers check inclusions even through unmeasured intermediates.
        accepted.retain(|key, _| !conflicts.contains(key));
        let mut parents = BTreeMap::<_, Vec<_>>::new();
        for edge in &self.subsets {
            parents.entry(&edge.child).or_default().push(&edge.parent);
        }
        for (key, observation) in &accepted {
            let mut pending = vec![key];
            let mut seen = BTreeSet::new();
            while let Some(node) = pending.pop() {
                if !seen.insert(node) {
                    continue;
                }
                if let Some(parent) = accepted.get(node) {
                    if parent.value < observation.value {
                        conflicts.insert(node.clone());
                        conflicts.insert(key.clone());
                    }
                }
                if let Some(next) = parents.get(node) {
                    pending.extend(next.iter().copied());
                }
            }
        }
        for item in measurements {
            if item.rejection.is_none() && conflicts.contains(&item.key) {
                item.rejection = Some(Rejection::Conflict);
            }
        }
        accepted.retain(|key, _| !conflicts.contains(key));
        // Use the current proof obligations even when only a compatible full
        // count survived from an older run. A table may cover several domains.
        for claim in &self.coverage {
            if !claim.prerequisites.iter().all(&passed) {
                let key = ObservationKey::Physical {
                    database: claim.database.clone(),
                    table: claim.table.clone(),
                };
                if let Some(rows) = accepted.get_mut(&key) {
                    rows.uncovered.insert(claim.population.clone());
                }
            }
        }
        StatisticsSnapshot(Arc::new(accepted))
    }
}

impl Check {
    pub(crate) fn checks_population(&self) -> bool {
        self.unit == Unit::Keys
            && matches!(
                self.evidence,
                Evidence::Sql { .. } | Evidence::NoEvidence { .. }
            )
            && matches!(
                self.kind,
                CheckKind::Coverage | CheckKind::Subset | CheckKind::Image | CheckKind::Current
            )
    }

    /// Declaration locations support navigation and may move independently.
    fn same_claim(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.unit == other.unit
            && self.guarantee == other.guarantee
            && self.prerequisites == other.prerequisites
            && rmp_serde::to_vec_named(&self.evidence).is_ok_and(|bytes| {
                rmp_serde::to_vec_named(&other.evidence).is_ok_and(|other| other == bytes)
            })
    }
}

fn invalid(reason: &str) -> Rejection {
    Rejection::InvalidManifest {
        reason: reason.into(),
    }
}

fn blocked(checks: &BTreeMap<String, CheckResult>, prerequisites: &[String]) -> Option<Rejection> {
    prerequisites
        .iter()
        .find(|id| !matches!(checks.get(*id), Some(CheckResult::Pass { .. })))
        .map(|id| Rejection::Prerequisite { check: id.clone() })
}

impl Job {
    fn full_count(&self) -> Option<(&ObservationKey, &String, &String)> {
        if self.inputs.len() != 1 {
            return None;
        }
        let input = self.inputs.keys().next()?;
        self.columns
            .iter()
            .find_map(|counter| match &counter.source {
                CounterSource::Observation {
                    key: key @ ObservationKey::Physical { .. },
                    fingerprint,
                    origin: Origin::FullCount,
                    ..
                } => Some((key, fingerprint, input)),
                _ => None,
            })
    }

    fn counts(&self, outcome: &Outcome) -> Counts {
        match outcome {
            Outcome::Error { reason } => Err(Rejection::Error {
                reason: reason.clone(),
            }),
            Outcome::NoEvidence { reason } => Err(Rejection::NoEvidence {
                reason: reason.clone(),
            }),
            Outcome::Summary { columns, rows } => {
                let [row] = rows.as_slice() else {
                    return Err(Rejection::Shape);
                };
                if row.len() != self.columns.len()
                    || !columns
                        .iter()
                        .eq(self.columns.iter().map(|counter| &counter.column))
                {
                    return Err(Rejection::Shape);
                }
                row.iter()
                    .map(|number| match number {
                        Datum::Unsigned(value) => Ok(*value),
                        Datum::Integer(value) => {
                            u64::try_from(*value).map_err(|_| Rejection::InvalidCount)
                        }
                        _ => Err(Rejection::InvalidCount),
                    })
                    .collect()
            }
        }
    }
}
