//! Row-work policy v1. The input is the validated, pruned relation DAG.
//! Named producers are evaluated once, while each independent scan is paid
//! for separately. No estimates feed back into translation or SQL rewrites.
use super::{
    Clause, Expression, From, JoinClause, NativeOp, Node, Plan, Query, RelationRef, Select,
};
use crate::statistics::{
    bounds::Bounds,
    cost::{OperationCost, PlanCost},
    ObservationKey,
};
use crate::storage::CellId;
use crate::CoreError;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    hash::{Hash, Hasher},
    sync::Arc,
};

type Result<T> = std::result::Result<T, CoreError>;

/// Decorations on a row body are evidence only. They must never change
/// interning, CTE sharing, or the SQL emitted with the policy disabled.
/// Equal bodies enumerate exactly the same rows, so either proof suffices.
#[derive(Clone, Debug, Default)]
pub(in crate::sql) struct Origin(Option<Arc<Proof>>);

#[derive(Debug)]
enum Proof {
    Population {
        cell: CellId,
        key: CellId,
    },
    Scan {
        database: String,
        table: String,
        key_only: bool,
        population: Origin,
    },
}

impl PartialEq for Origin {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for Origin {}
impl PartialOrd for Origin {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Origin {
    fn cmp(&self, _: &Self) -> Ordering {
        Ordering::Equal
    }
}
impl Hash for Origin {
    fn hash<H: Hasher>(&self, _: &mut H) {}
}

impl Origin {
    pub(in crate::sql) fn population(cell: CellId, key: CellId) -> Self {
        Self(Some(Arc::new(Proof::Population { cell, key })))
    }
    pub(in crate::sql) fn scan(
        database: &str,
        table: &str,
        key_only: bool,
        origin: Option<&Self>,
    ) -> Self {
        Self(Some(Arc::new(Proof::Scan {
            database: database.into(),
            table: table.into(),
            key_only,
            population: origin.cloned().unwrap_or_default(),
        })))
    }
    pub(super) fn weight(&self) -> usize {
        let Some(proof) = self.0.as_deref() else {
            return 0;
        };
        std::mem::size_of::<Proof>()
            + 2 * std::mem::size_of::<usize>()
            + match proof {
                Proof::Scan {
                    database,
                    table,
                    population,
                    ..
                } => database.capacity() + table.capacity() + population.weight(),
                _ => 0,
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Rows {
    Known(u64),
    Unknown(String),
    Overflow,
}
use Rows::{Known, Overflow, Unknown};

impl Rows {
    fn value(&self) -> Option<u64> {
        if let Known(n) = self {
            Some(*n)
        } else {
            None
        }
    }

    fn bounded(&self, upper: Option<u64>) -> Self {
        match (self.value(), upper) {
            (Some(n), Some(m)) => Known(n.min(m)),
            (_, Some(m)) => Known(m),
            _ => self.clone(),
        }
    }

    // Hash only terms in the cardinality expression. In particular a
    // generated alias, CTE index or traversal position is never evidence
    // that two unknown contributions are equal (or different).
    fn symbolic(&self, operation: &str, right: &Self) -> Self {
        let key = format!("{operation}:{self:?}:{right:?}");
        Unknown(format!("{operation}:{}", CellId::digest(key.as_bytes())))
    }
    fn add(&self, right: &Self) -> Self {
        match (self, right) {
            (Overflow, _) | (_, Overflow) => Overflow,
            (Known(0), x) | (x, Known(0)) => x.clone(),
            (Known(a), Known(b)) => a.checked_add(*b).map_or(Overflow, Known),
            _ => self.symbolic("sum", right),
        }
    }
    fn product(&self, right: &Self) -> Self {
        match (self, right) {
            (Known(0), _) | (_, Known(0)) => Known(0),
            (Overflow, _) | (_, Overflow) => Overflow,
            (Known(1), x) | (x, Known(1)) => x.clone(),
            (Known(a), Known(b)) => a.checked_mul(*b).map_or(Overflow, Known),
            _ => self.symbolic("product", right),
        }
    }
    fn sort(&self) -> Self {
        match self {
            Known(0 | 1) => Known(0),
            Known(n) => self.product(&Known((u64::BITS - (n - 1).leading_zeros()).into())),
            Overflow => Overflow,
            Unknown(_) => self.symbolic("sort", &Known(0)),
        }
    }
}

struct Bound {
    population: String,
    upper: Option<u64>,
    basis: &'static str,
}

trait Evidence {
    fn table(&self, database: &str, table: &str) -> (Option<u64>, bool);
    fn bound(&mut self, cell: &CellId, key: &CellId) -> Result<Bound>;
}

impl Evidence for Bounds<'_> {
    fn table(&self, database: &str, table: &str) -> (Option<u64>, bool) {
        let key = ObservationKey::Physical {
            database: database.into(),
            table: table.into(),
        };
        let observed = self.observation(&key);
        (
            observed.map(|o| o.value),
            observed.is_some_and(|o| o.estimated),
        )
    }

    fn bound(&mut self, cell: &CellId, key: &CellId) -> Result<Bound> {
        let estimate = self.estimate(cell, key)?;
        Ok(Bound {
            population: estimate.population,
            upper: estimate.upper,
            basis: if estimate.overflow && estimate.upper.is_none() {
                "bound_overflow"
            } else if estimate.upper.is_none() {
                "input_bound"
            } else if estimate.estimated {
                "previous_slice_bound"
            } else if estimate.measured {
                "logical_measurement"
            } else {
                "derived_bound"
            },
        })
    }
}

impl Plan {
    pub(crate) fn cost(&self, mut bounds: Bounds<'_>) -> Result<PlanCost> {
        evaluate(&self.reversed_ctes, &self.output, &mut bounds)
    }
}

fn evaluate(
    reversed_ctes: &[(String, Query)],
    output: &Query,
    evidence: &mut dyn Evidence,
) -> Result<PlanCost> {
    let mut walk = Walk {
        evidence,
        inputs: HashMap::new(),
        plan: PlanCost::default(),
    };
    for (name, producer) in reversed_ctes.iter().rev() {
        let rows = walk.query(producer)?;
        walk.inputs.insert(name.clone(), rows);
    }
    walk.query(output)?;
    walk.plan.total =
        (walk.plan.unknown.is_empty() && !walk.plan.overflow).then_some(walk.plan.known);
    Ok(walk.plan)
}

struct Walk<'a> {
    evidence: &'a mut dyn Evidence,
    inputs: HashMap<String, Rows>,
    plan: PlanCost,
}

impl Walk<'_> {
    // Decompose additions before cancellation, e.g. a shared unknown scan
    // and a known lookup input remain comparable with a different lookup.
    fn charge(&mut self, terms: &[Rows]) -> Option<u64> {
        let mut price = Known(0);
        for term in terms {
            price = price.add(term);
            match term {
                Known(n) => match self.plan.known.checked_add(*n) {
                    Some(total) => self.plan.known = total,
                    None => self.plan.overflow = true,
                },
                Unknown(key) => {
                    let count = self.plan.unknown.entry(key.clone()).or_default();
                    match count.checked_add(1) {
                        Some(n) => *count = n,
                        None => self.plan.overflow = true,
                    }
                }
                Overflow => self.plan.overflow = true,
            }
        }
        price.value()
    }

    fn operation(
        &mut self,
        kind: &str,
        left: &Rows,
        right: Option<&Rows>,
        output: Rows,
        terms: &[Rows],
        basis: &str,
    ) -> Rows {
        let cost = self.charge(terms);
        self.plan.overflow |= output == Overflow;
        self.plan.operations.push(OperationCost {
            kind: kind.into(),
            table: None,
            population: None,
            left: left.value(),
            right: right.and_then(Rows::value),
            output: output.value(),
            cost,
            basis: basis.into(),
        });
        output
    }

    fn unary(&mut self, kind: &str, input: &Rows, output: Rows) -> Rows {
        self.operation(
            kind,
            input,
            None,
            output,
            std::slice::from_ref(input),
            "input_rows",
        )
    }

    fn query(&mut self, query: &Query) -> Result<Rows> {
        crate::interrupt::planning_charge(1)?;
        match query.0.as_ref() {
            Node::Select(select) => self.select(select),
            Node::Union { inputs, all } => {
                let mut terms = Vec::with_capacity(inputs.len());
                for input in inputs {
                    terms.push(self.query(input)?);
                }
                let n = terms.iter().fold(Known(0), |n, t| n.add(t));
                self.operation("union_all", &n, None, n.clone(), &terms, "branches");
                Ok(if *all {
                    n
                } else {
                    self.unary("distinct", &n, n.clone())
                })
            }
        }
    }

    fn source(&mut self, from: &From, origin: Option<&Proof>) -> Result<Rows> {
        match &from.relation {
            RelationRef::Cte(name) => self
                .inputs
                .get(name)
                .cloned()
                .ok_or_else(|| CoreError::Internal(format!("cost of unavailable input {name}"))),
            RelationRef::Table(name) => {
                let (size, previous) = match origin {
                    Some(Proof::Scan {
                        database, table, ..
                    }) => self.evidence.table(database, table),
                    _ => (None, false),
                };
                let n = size.map_or_else(|| Unknown(format!("read:{name}")), Known);
                let basis = if previous {
                    "previous_slice"
                } else if size.is_some() {
                    "physical_measurement"
                } else {
                    "unknown"
                };
                self.operation("read", &n, None, n.clone(), std::slice::from_ref(&n), basis);
                self.plan.operations.last_mut().unwrap().table = Some(name.clone());
                self.plan.reads += 1;
                Ok(n)
            }
            RelationRef::Batches(owner) => {
                let name = format!("{owner}{}", typeql_protocol::refresh::BATCHES_SUFFIX);
                let n = Unknown(format!("read:{name}"));
                self.operation(
                    "read",
                    &n,
                    None,
                    n.clone(),
                    std::slice::from_ref(&n),
                    "unknown",
                );
                self.plan.operations.last_mut().unwrap().table = Some(name);
                self.plan.reads += 1;
                Ok(n)
            }
            RelationRef::Flatten(input) => {
                let Expression::Parameter { name, .. } = input.0.as_ref() else {
                    return Err(CoreError::Internal(
                        "flatten input must be a set parameter".into(),
                    ));
                };
                let n = Unknown(format!("flatten:{name}"));
                Ok(self.unary("flatten", &n, n.clone()))
            }
        }
    }

    fn join(&mut self, left: Rows, join: &JoinClause) -> Result<Rows> {
        let right = self.source(join.target(), None)?;
        let mut terms = vec![left.clone(), right.clone()];
        let (kind, output, basis) = match join {
            JoinClause::Equal { inner, .. } => (
                if *inner {
                    "inner_lookup"
                } else {
                    "left_lookup"
                },
                left.clone(),
                "unique_target",
            ),
            JoinClause::Temporal { .. } => ("temporal_lookup", left.clone(), "unique_target"),
            JoinClause::Role(_) | JoinClause::Cross(_) => {
                let n = left.product(&right);
                terms = vec![n.clone()];
                ("product", n, "cartesian")
            }
            JoinClause::On { .. } => {
                let n = left.product(&right);
                let excess = match (&n, &left) {
                    (Known(o), Known(l)) => Known(o.saturating_sub(*l)),
                    (Overflow, _) => Overflow,
                    _ if n == left => Known(0),
                    _ => n.symbolic("excess", &left),
                };
                terms.push(excess);
                ("join", n, "cartesian_bound")
            }
        };
        Ok(self.operation(kind, &left, Some(&right), output, &terms, basis))
    }

    fn select(&mut self, select: &Select) -> Result<Rows> {
        let origin = select.cost_origin.0.as_deref();
        let mut rows = match &select.from {
            Some(from) => self.source(from, origin)?,
            None => Known(1),
        };
        let population = match origin {
            Some(Proof::Scan { population, .. }) => population.0.as_deref(),
            _ => origin,
        };
        let bound = match population {
            Some(Proof::Population { cell, key }) => Some(self.evidence.bound(cell, key)?),
            _ => None,
        };
        let filter = select.clauses.iter().find_map(|clause| match clause {
            Clause::Where(terms) if !terms.is_empty() => Some(terms),
            _ => None,
        });
        // A left lookup preserves the rows it extends. Only when no
        // predicates remain here is the input already the proved set.
        let already_filtered = filter.is_none()
            && select.joins.iter().all(|join| {
                matches!(
                    join,
                    JoinClause::Equal { inner: false, .. } | JoinClause::Temporal { .. }
                )
            });
        let start = self.plan.operations.len();
        if already_filtered {
            if let Some(proof) = &bound {
                rows = rows.bounded(proof.upper);
            }
        }
        for join in &select.joins {
            rows = self.join(rows, join)?;
        }
        let guard_only = matches!(origin, Some(Proof::Scan { key_only: true, .. }));
        if let Some(terms) = filter.filter(|_| !guard_only) {
            let empty = terms.iter().any(|term| term.constant_bool() == Some(false));
            let out = if empty { Known(0) } else { rows.clone() };
            rows = self.unary("filter", &rows, out);
        }
        if let Some(proof) = bound {
            let prior = rows.clone();
            rows = rows.bounded(proof.upper);
            // Explain the bound on the operation where it becomes valid.
            // A plain projection does not add a synthetic operation.
            let mark = if already_filtered && !select.joins.is_empty() {
                self.plan.operations.get_mut(start)
            } else if self.plan.operations.len() > start
                || matches!(origin, Some(Proof::Scan { .. }))
            {
                self.plan.operations.last_mut()
            } else {
                None
            };
            if let Some(op) = mark {
                op.population = Some(proof.population);
                op.basis.push_str(" + ");
                op.basis.push_str(proof.basis);
                if prior != rows || op.kind == "filter" {
                    op.output = rows.value();
                }
            }
        }

        let mut grouped = false;
        for clause in &select.clauses {
            match clause {
                Clause::Group(keys) => {
                    let output = if keys.is_empty() {
                        Known(1)
                    } else {
                        rows.clone()
                    };
                    rows = self.unary("group", &rows, output);
                    grouped = true;
                }
                Clause::GroupingSets { sizes, .. } => {
                    let mut output = Known(0);
                    for &size in sizes {
                        let group = if size == 0 { Known(1) } else { rows.clone() };
                        output = output.add(&self.unary("grouping_set", &rows, group));
                    }
                    rows = output;
                    grouped = true;
                }
                _ => {}
            }
        }

        let mut seen = HashSet::new();
        let mut aggregates = false;
        let mut windows = HashSet::new();
        let mut orders = HashSet::new();
        // Window arguments do not affect compatibility. Partition, order,
        // frame and direction do; the same ordering is paid for only once.
        for value in select
            .projection
            .iter()
            .chain(select.clauses.iter().flat_map(Clause::expressions))
        {
            value.visit_nodes(false, &mut seen, &mut |node| match node.0.as_ref() {
                Expression::GroupAggregate(_) => aggregates = true,
                Expression::Native(
                    NativeOp::Window {
                        arguments,
                        partition,
                        running,
                        ..
                    },
                    args,
                ) => {
                    let keys = args[*arguments..]
                        .iter()
                        .map(|arg| arg.1)
                        .collect::<Vec<_>>();
                    if !keys.is_empty() {
                        orders.insert((*partition, keys.clone()));
                    }
                    windows.insert((*partition, *running, keys));
                }
                _ => {}
            });
        }
        if aggregates && !grouped {
            rows = self.unary("aggregate", &rows, Known(1));
        }
        for _ in 0..orders.len() {
            self.sort(&rows);
        }
        for _ in 0..windows.len() {
            self.unary("window", &rows, rows.clone());
        }
        if select.distinct {
            rows = self.unary("distinct", &rows, rows.clone());
            orders.clear();
        }
        for clause in &select.clauses {
            match clause {
                Clause::Order(keys) if !keys.is_empty() => {
                    if !orders.contains(&(0, keys.iter().map(|key| key.1).collect())) {
                        self.sort(&rows);
                    }
                }
                Clause::Limit(limit) => {
                    rows = self.operation(
                        "limit",
                        &rows,
                        None,
                        rows.bounded(Some(*limit)),
                        &[],
                        "limit",
                    );
                }
                _ => {}
            }
        }
        Ok(rows)
    }

    fn sort(&mut self, rows: &Rows) {
        self.operation(
            "sort",
            rows,
            None,
            rows.clone(),
            &[rows.sort()],
            "ceil_log2",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Sql;
    use crate::sql::scalar::PhysicalType;
    use crate::statistics::cost::ComparisonMode;

    struct Data(Option<u64>);
    impl Evidence for Data {
        fn table(&self, database: &str, table: &str) -> (Option<u64>, bool) {
            assert_eq!(database, "dwh");
            let size = match table {
                "deals" => Some(1_000_000),
                "users" => Some(100_000),
                "events" => Some(1_500_000),
                "huge" => Some(u64::MAX),
                "empty" => Some(0),
                _ => None,
            };
            (size, false)
        }
        fn bound(&mut self, _: &CellId, key: &CellId) -> Result<Bound> {
            Ok(Bound {
                population: key.to_string(),
                upper: self.0,
                basis: "logical_measurement",
            })
        }
    }

    fn paid() -> Origin {
        Origin::population(CellId::digest(b"filter"), CellId::digest(b"paid"))
    }
    fn scan(table: &str, filter: bool) -> Query {
        let mut read = Select::new(vec![Sql::column("s", "id", PhysicalType::Int, false)]);
        read.from = Some(From::aliased(
            RelationRef::Table(format!("dwh.{table}")),
            "s",
        ));
        read.cost_origin = Origin::scan("dwh", table, !filter, filter.then(paid).as_ref());
        if filter {
            read.clauses.push(Clause::Where(vec![Sql::column(
                "s",
                "paid",
                PhysicalType::Bool,
                false,
            )]));
        }
        read.query()
    }
    fn lookup() -> Select {
        let mut read = Select::new(vec![Sql::column("u", "country", PhysicalType::Text, true)]);
        read.from = Some(From::aliased(RelationRef::Cte("deals".into()), "d"));
        read.joins.push(JoinClause::equal(
            RelationRef::Cte("users".into()),
            "u",
            Sql::column("d", "buyer", PhysicalType::Int, true),
            "id",
        ));
        read
    }

    #[test]
    fn lookup_stages_retain_rows_and_cost() -> Result<()> {
        use super::super::{finish_select, normalize_for, temporal_lookup, Dialect, Roles};
        use crate::formula::{AsofFallback, Window};
        use std::cell::RefCell;

        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "ATTACH ':memory:' AS dwh;
             CREATE TABLE dwh.deals(__typeql_temporal_probe INTEGER, k INTEGER, keep BOOLEAN);
             CREATE TABLE dwh.users(id INTEGER, amount INTEGER);
             INSERT INTO dwh.users VALUES (2,20),(5,50);",
        )
        .unwrap();
        for temporal in [false, true] {
            // Deliberately reserve the probe's preferred name in the input.
            let id = Sql::column("d", "__typeql_temporal_probe", PhysicalType::Int, false);
            let key = Sql::column("d", "k", PhysicalType::Int, false);
            let mut query = Select::new(vec![
                id.clone(),
                Sql::column("u", "__value", PhysicalType::Int, true),
            ]);
            query.from = Some(From::aliased(RelationRef::Table("dwh.deals".into()), "d"));
            query.cost_origin = Origin::scan("dwh", "deals", false, None);
            query.clauses.push(Clause::Where(vec![Sql::column(
                "d", "keep", PhysicalType::Bool, false,
            )]));
            let mut users = Select::new(vec![
                Sql::column("s", "id", PhysicalType::Int, false).aliased("__key"),
                Sql::column("s", "amount", PhysicalType::Int, false).aliased("__value"),
            ]);
            users.from = Some(From::aliased(RelationRef::Table("dwh.users".into()), "s"));
            users.cost_origin = Origin::scan("dwh", "users", true, None);
            let ctes = RefCell::new(vec![("users".to_string(), users.query())]);
            let append = |query: &Query, name: &str| {
                let mut ctes = ctes.borrow_mut();
                let alias = format!("{name}_{}", ctes.len());
                ctes.push((alias.clone(), query.clone()));
                RelationRef::Cte(alias)
            };
            let target = RelationRef::Cte("users".into());
            let query = if temporal {
                query.joins.push(JoinClause::Temporal {
                    target: From::aliased(target, "u"),
                    probe: key,
                    fallback: AsofFallback::None,
                });
                finish_select(
                    query,
                    &mut append.clone(),
                    &mut |input, target, keys, fallback, carrier| {
                        Ok(temporal_lookup(
                            input,
                            target,
                            keys,
                            fallback,
                            carrier,
                            &mut append.clone(),
                        ))
                    },
                )?
            } else {
                let lag = Sql::window(Some(Window::Lag), vec![key], vec![], vec![id], false);
                query.joins.push(JoinClause::equal(target, "u", lag, "__key"));
                query.query()
            };
            let ctes = ctes.into_inner();
            let plan = normalize_for(&ctes, &query, &Roles::default(), &[], Dialect::Sqlite)?;
            let cost = evaluate(&plan.reversed_ctes, &plan.output, &mut Data(None))?;
            let sql = plan.print()?;
            // Projecting an operand must not introduce another physical scan
            // or turn a missing estimate into a known cost.
            let (known, operations, unknown, max_bytes) = if temporal {
                (300_000, 10, 3, 1_250)
            } else {
                (200_000, 6, 2, 550)
            };
            assert_eq!(cost.total, None);
            assert!(!cost.overflow);
            assert_eq!(cost.reads, 2);
            assert_eq!(cost.known, known);
            assert_eq!(cost.operations.len(), operations);
            assert_eq!(cost.unknown.len(), unknown);
            assert!(sql.len() <= max_bytes, "{sql}");
            // Compare output across builds with --nocapture, allowing printer
            // formatting to evolve independently of this regression.
            eprintln!(
                "temporal={temporal} bytes={} digest={}",
                sql.len(),
                CellId::digest(sql.as_bytes())
            );
            let read = || {
                let mut statement = db.prepare(&sql).unwrap();
                let mut rows = statement
                    .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?)))
                    .unwrap()
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .unwrap();
                rows.sort();
                rows
            };
            assert!(read().is_empty());
            db.execute_batch(
                "INSERT INTO dwh.deals VALUES (0,5,0),(1,1,1),(2,2,1),(3,2,1),(4,4,1),(5,5,1);",
            )
            .unwrap();
            let values = if temporal {
                [None, Some(20), Some(20), Some(20), Some(50)]
            } else {
                [None, None, Some(20), Some(20), None]
            };
            assert_eq!(read(), (1..=5).zip(values).collect::<Vec<_>>());
            db.execute("DELETE FROM dwh.deals", []).unwrap();
        }
        Ok(())
    }

    #[test]
    fn one_measurement_changes_the_winner_and_the_tie_goes_to_one_read() {
        let ctes = [
            ("users".to_string(), scan("users", false)),
            ("deals".into(), scan("deals", true)),
        ];
        let query = lookup().query();
        for (observed, price, winner) in [
            (Some(20_000), 2_220_000, Ordering::Less),
            (None, 3_200_000, Ordering::Greater),
            (Some(800_000), 3_000_000, Ordering::Greater),
        ] {
            let a = evaluate(&ctes, &query, &mut Data(observed)).unwrap();
            let b = evaluate(&[], &scan("events", true), &mut Data(observed)).unwrap();
            assert_eq!(a.total, Some(price));
            assert_eq!(b.total, Some(3_000_000));
            assert_eq!(ComparisonMode::for_plans([&a, &b]).compare(&a, &b), winner);
        }
    }

    #[test]
    fn a_late_filter_cannot_discount_the_join() {
        let ctes = [
            ("users".to_string(), scan("users", false)),
            ("deals".into(), scan("deals", false)),
        ];
        let mut query = lookup();
        query.cost_origin = paid();
        query.clauses.push(Clause::Where(vec![Sql::column(
            "u",
            "paid",
            PhysicalType::Bool,
            false,
        )]));
        let cost = evaluate(&ctes, &query.query(), &mut Data(Some(0))).unwrap();
        assert_eq!(cost.total, Some(3_200_000));
        assert_eq!(cost.operations.last().unwrap().output, Some(0));
    }

    #[test]
    fn one_shared_producer_but_each_union_arm_contributes_rows() {
        let ctes = [("u".to_string(), scan("users", false))];
        let mut arm = Select::new(vec![Sql::int(1)]);
        arm.from = Some(From::plain(RelationRef::Cte("u".into())));
        let arm = arm.query();
        let both = Query::union(vec![arm.clone(), arm], false);
        let cost = evaluate(&ctes, &both, &mut Data(None)).unwrap();
        assert_eq!(cost.reads, 1);
        assert_eq!(cost.total, Some(500_000));
        let independent = Query::union(vec![scan("users", false), scan("users", false)], true);
        assert_eq!(
            evaluate(&[], &independent, &mut Data(None)).unwrap().reads,
            2
        );
    }

    #[test]
    fn cancellation_and_overflow_are_block_wide() {
        let plan = |name| evaluate(&[], &scan(name, false), &mut Data(None)).unwrap();
        let a = plan("a");
        let b = plan("b");
        assert!(a.total.is_none());
        assert_eq!(ComparisonMode::for_plans([&a, &a]), ComparisonMode::Rows);
        assert_eq!(
            ComparisonMode::for_plans([&a, &b, &a]),
            ComparisonMode::Structural
        );
        assert_eq!(plan("empty").total, Some(0));
        let combined = Query::union(vec![scan("huge", false), scan("users", false)], true);
        let overflow = evaluate(&[], &combined, &mut Data(None)).unwrap();
        assert!(overflow.overflow && overflow.total.is_none());
        assert_eq!(
            ComparisonMode::for_plans([&overflow]),
            ComparisonMode::Structural
        );
        assert_eq!(Known(u64::MAX).product(&Known(2)), Overflow);
        assert_eq!(Known(3).sort(), Known(6));
        assert_eq!(Known(0).sort(), Known(0));
        assert_eq!(Known(u64::MAX).sort(), Overflow);
    }
}
