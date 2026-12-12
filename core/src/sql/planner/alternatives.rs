//! Experimental source selection over *verified* equations (engine-planning §4).
//! Test-only until the language admits alternatives to the explicit from.
//! One problem is one exact population and one total injective typed key.
//! The bit positions below are local indices, never logical identities.
use crate::formula::Aggregate;
use crate::sql::{
    relation::{self, From, JoinClause, JoinKey, RelationRef, Select},
    PhysicalType, Sql,
};
use crate::storage::CellId;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Slot {
    // Includes operands, function, partition, order, frame and null semantics.
    expression: CellId,
    // Preserve the input population of a stored stage, even for later filters.
    input: CellId,
    // A reference value is usable only through its requested carrier.
    carrier: CellId,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Coverage {
    Total,
    // Unique per key. A missing row is certified to mean NULL for each slot.
    Optional,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct KeyPart {
    // Exact role projection, including its path in the logical key.
    role: CellId,
    carrier: CellId,
    physical: PhysicalType,
    nullable: bool,
}

fn scalar_key(role: CellId) -> KeyPart {
    KeyPart {
        role,
        carrier: id("integer"),
        physical: PhysicalType::Int,
        nullable: false,
    }
}

struct Source {
    table: &'static str,
    population: CellId,
    identity: CellId,
    key: Vec<(KeyPart, &'static str)>,
    coverage: Coverage,
    columns: BTreeMap<Slot, &'static str>,
    bytes: Option<u64>,
    lag: Option<u64>,
    snapshot: Option<u64>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    FirstFeasible,
    Improve,
}

struct Policy {
    // Smaller rank wins during exploration. Keys absent here are forbidden.
    allowed: BTreeMap<&'static str, usize>,
    baseline: Vec<&'static str>,
    mode: Mode,
    max_lag: Option<u64>,
    prefer_fresh: bool,
    same_snapshot: bool,
}

#[derive(Clone, Copy)]
struct Limits {
    roots: usize,
    depth: usize,
    width: usize,
    fanout: usize,
    steps: usize,
}

const PROFILE: Limits = Limits {
    roots: 8,
    depth: 8,
    width: 4,
    fanout: 4,
    steps: 65536,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct State {
    sources: u128,
    covered: u128,
    bytes: u128,
}

impl State {
    fn cost(self) -> (u128, u32, u128) {
        (self.bytes, self.sources.count_ones(), self.sources)
    }
}

#[derive(Debug, Default)]
struct Search {
    best: Option<State>,
    generated: usize,
    truncated: bool,
}

#[derive(Debug, PartialEq)]
enum Rejected {
    Unauthorized,
    Population,
    Identity,
    Lag,
    Snapshot,
    NoAnchor,
    Missing,
    Limit,
    Duplicate,
}

struct Problem<'a> {
    policy: &'a Policy,
    sources: Vec<&'a Source>,
    wanted: &'a [Slot],
    masks: Vec<u128>,
    providers: Vec<u128>,
    total: u128,
    use_bytes: bool,
    rejected: BTreeMap<&'static str, Rejected>,
}

fn bits(mut mask: u128) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if mask == 0 {
            return None;
        }
        let bit = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        Some(bit)
    })
}

impl<'a> Problem<'a> {
    fn index(
        catalog: &'a [Source],
        population: CellId,
        identity: CellId,
        wanted: &'a [Slot],
        policy: &'a Policy,
    ) -> Result<Self, Rejected> {
        Self::index_by(
            catalog,
            population,
            identity,
            &[scalar_key(identity)],
            wanted,
            policy,
        )
    }

    fn index_by(
        catalog: &'a [Source],
        population: CellId,
        identity: CellId,
        key: &[KeyPart],
        wanted: &'a [Slot],
        policy: &'a Policy,
    ) -> Result<Self, Rejected> {
        // This fixture accepts one bounded index range. Never silently omit
        // unsupported inputs and never treat an omitted alternative as absent.
        if wanted.len() > 128 || catalog.len() > 128 || key.len() > 128 {
            return Err(Rejected::Limit);
        }
        let mut roles = BTreeSet::new();
        if key.is_empty()
            || key
                .iter()
                .any(|k| k.physical == PhysicalType::Variant || !roles.insert(k.role))
        {
            return Err(Rejected::Identity);
        }
        let mut sources = Vec::new();
        let mut seen = BTreeSet::new();
        let mut rejected = BTreeMap::new();
        for s in catalog {
            if !seen.insert(s.table) {
                return Err(Rejected::Duplicate);
            }
            let reason = if !policy.allowed.contains_key(s.table) {
                Rejected::Unauthorized
            } else if s.population != population {
                Rejected::Population
            } else if s.identity != identity || !s.key.iter().map(|(part, _)| part).eq(key.iter()) {
                Rejected::Identity
            } else if policy
                .max_lag
                .is_some_and(|max| s.lag.is_none_or(|lag| lag > max))
            {
                Rejected::Lag
            } else if policy.same_snapshot && s.snapshot.is_none() {
                Rejected::Snapshot
            } else {
                sources.push(s);
                continue;
            };
            rejected.insert(s.table, reason);
        }
        sources.sort_by_key(|s| s.table);
        let mut providers = vec![0; wanted.len()];
        let mut total = 0;
        let mut masks = vec![0; sources.len()];
        for (i, s) in sources.iter().enumerate() {
            if s.coverage == Coverage::Total {
                total |= 1 << i;
            }
            for (j, slot) in wanted.iter().enumerate() {
                if s.columns.contains_key(slot) {
                    masks[i] |= 1 << j;
                    providers[j] |= 1 << i;
                }
            }
        }
        let use_bytes = sources.iter().all(|s| s.bytes.is_some());
        Ok(Self {
            policy,
            sources,
            wanted,
            masks,
            providers,
            total,
            use_bytes,
            rejected,
        })
    }

    fn full(&self) -> u128 {
        u128::MAX
            .checked_shr((128 - self.wanted.len()) as u32)
            .unwrap_or(0)
    }

    fn extend(&self, mut state: State, i: usize) -> State {
        let bit = 1 << i;
        if state.sources & bit == 0 {
            state.sources |= bit;
            state.covered |= self.masks[i];
            if self.use_bytes {
                state.bytes += u128::from(self.sources[i].bytes.unwrap());
            }
        }
        state
    }

    // Recheck the whole route before accepting it, including an explicit
    // baseline. Never let a useful suffix rescue an inadmissible anchor.
    fn verify(&self, mask: u128) -> Result<State, Rejected> {
        let anchor = bits(mask & self.total).next().ok_or(Rejected::NoAnchor)?;
        let mut plan = State::default();
        for i in bits(mask) {
            if self.policy.same_snapshot
                && self.sources[i].snapshot != self.sources[anchor].snapshot
            {
                return Err(Rejected::Snapshot);
            }
            plan = self.extend(plan, i);
        }
        if plan.covered != self.full() {
            return Err(Rejected::Missing);
        }
        Ok(plan)
    }

    fn search(&self, limits: Limits) -> Result<Search, crate::CoreError> {
        crate::interrupt::planning_charge(1)?;
        let policy = self.policy;
        let mut result = Search::default();
        let first = policy.mode == Mode::FirstFeasible;
        let base = policy.baseline.iter().try_fold(0u128, |mask, name| {
            let i = self.sources.iter().position(|s| s.table == *name)?;
            Some(mask | 1 << i)
        });
        result.best = base.and_then(|m| self.verify(m).ok());
        if first && result.best.is_some() {
            return Ok(result);
        }
        let mut remaining = limits.steps;
        let order = |i: &usize| {
            let s = self.sources[*i];
            let fresh = if policy.prefer_fresh {
                (s.lag.is_none(), s.lag)
            } else {
                (false, None)
            };
            (policy.allowed[s.table], fresh, s.table)
        };
        let mut roots = bits(self.total).collect::<Vec<_>>();
        roots.sort_by_key(order);
        result.truncated = roots.len() > limits.roots;
        'anchors: for anchor in roots.into_iter().take(limits.roots) {
            if remaining == 0 {
                result.truncated = true;
                break;
            }
            let allowed = self.sources.iter().enumerate().fold(0u128, |mask, (i, s)| {
                if !policy.same_snapshot || s.snapshot == self.sources[anchor].snapshot {
                    mask | 1 << i
                } else {
                    mask
                }
            });
            let mut root = self.extend(State::default(), anchor);
            // Providers are fixed for this anchor's snapshot. Every complete
            // route must include each sole provider. Charge the scan before
            // branching, without consuming depth or generating extra states.
            for j in bits(self.full() & !root.covered) {
                if remaining == 0 {
                    result.truncated = true;
                    return Ok(result);
                }
                remaining -= 1;
                crate::interrupt::planning_charge(1)?;
                let choices = self.providers[j] & allowed;
                if choices == 0 {
                    continue 'anchors;
                }
                if choices.is_power_of_two() {
                    root = self.extend(root, choices.trailing_zeros() as usize);
                }
            }
            let mut queue = vec![root];
            let mut seen = BTreeSet::from([root.sources]);
            result.generated += 1;
            for level in 0..=limits.depth {
                let mut next = Vec::new();
                for state in queue {
                    crate::interrupt::planning_charge(1)?;
                    if remaining == 0 {
                        result.truncated = true;
                        return Ok(result);
                    }
                    remaining -= 1;
                    if state.covered == self.full() {
                        let verified = self.verify(state.sources).map_err(|why| {
                            crate::CoreError::Internal(format!("invalid route {why:?}"))
                        })?;
                        if result.best.is_none_or(|best| verified.cost() < best.cost()) {
                            result.best = Some(verified);
                        }
                        if first {
                            return Ok(result);
                        }
                        continue;
                    }
                    if level == limits.depth {
                        result.truncated = true;
                        continue;
                    }
                    let choices = bits(self.full() & !state.covered)
                        .map(|j| self.providers[j] & allowed)
                        .min_by_key(|mask| mask.count_ones())
                        .unwrap();
                    let mut options = bits(choices).collect::<Vec<_>>();
                    options.sort_by_key(order);
                    result.truncated |= options.len() > limits.fanout;
                    for i in options.into_iter().take(limits.fanout) {
                        if remaining == 0 {
                            result.truncated = true;
                            return Ok(result);
                        }
                        remaining -= 1;
                        let mask = state.sources | (1 << i);
                        if seen.insert(mask) {
                            next.push(self.extend(state, i));
                            result.generated += 1;
                        }
                    }
                }
                // In first-feasible mode preserve parent and provider priority.
                if !first {
                    next.sort_by_key(|s| ((self.full() & !s.covered).count_ones(), s.cost()));
                }
                result.truncated |= next.len() > limits.width;
                next.truncate(limits.width);
                if next.is_empty() {
                    break;
                }
                queue = next;
            }
        }
        Ok(result)
    }

    fn lower(&self, plan: State) -> Result<String, crate::CoreError> {
        let plan = self
            .verify(plan.sources)
            .map_err(|why| crate::CoreError::Internal(format!("invalid route {why:?}")))?;
        let root = bits(plan.sources & self.total).next().unwrap();
        let key = self.sources[root]
            .key
            .iter()
            .map(|(part, name)| Sql::column("root", name, part.physical, part.nullable))
            .collect::<Vec<_>>();
        let mut select = Select::new(key.clone());
        select.from = Some(From::aliased(
            RelationRef::Table(self.sources[root].table.into()),
            "root",
        ));
        let alias = |i| {
            if i == root {
                "root".to_owned()
            } else {
                format!("j{i}")
            }
        };
        for i in bits(plan.sources).filter(|i| *i != root) {
            let s = self.sources[i];
            select.joins.push(JoinClause::Equal {
                target: From::aliased(RelationRef::Table(s.table.into()), &alias(i)),
                keys: key
                    .iter()
                    .zip(&s.key)
                    .map(|(probe, (part, column))| JoinKey {
                        probe: probe.clone(),
                        column: (*column).into(),
                        null_safe: part.nullable,
                    })
                    .collect(),
                inner: s.coverage == Coverage::Total,
            });
        }
        for (j, slot) in self.wanted.iter().enumerate() {
            let i = bits(plan.sources & self.providers[j]).next().unwrap();
            select.projection.push(Sql::column(
                &alias(i),
                self.sources[i].columns[slot],
                PhysicalType::Int,
                true,
            ));
        }
        relation::print(&[], &select.query())
    }
}

// The only supported coarsening is projection of one retained, non-null
// key from a disjoint refinement. Evidence refers to the same observations,
// including the filter, precision contract, operand and input multiplicity.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Observations {
    population: CellId,
    operand: CellId,
    numeric_contract: CellId,
}

struct PartialGroups {
    observations: Observations,
    keys: Vec<CellId>,
    partition_proven: bool,
    includes_empty_measures: bool,
    exact_merge: bool,
    states: Vec<(Aggregate, Sql)>,
}

impl PartialGroups {
    fn merge(&self, goal: Observations, key: CellId, op: Aggregate) -> Option<Sql> {
        use crate::sql::Call;
        if self.observations != goal
            || !self.keys.contains(&key)
            || !self.partition_proven
            || !self.includes_empty_measures
            || !self.exact_merge
        {
            return None;
        }
        let combine = |state: Aggregate, reduction: Aggregate| {
            let (_, column) = self.states.iter().find(|(kind, _)| *kind == state)?;
            Some(Sql::call(Call::aggregate(reduction), [column.clone()]).group_aggregate())
        };
        let count = || {
            Some(Sql::call(
                Call::NullIf,
                [combine(Aggregate::Count, Aggregate::Sum)?, Sql::int(0)],
            ))
        };
        match op {
            Aggregate::Sum | Aggregate::Min | Aggregate::Max => combine(op, op),
            Aggregate::Count => count(),
            Aggregate::Avg => Some(Sql::binary(
                crate::formula::Operator::Divide,
                combine(Aggregate::Sum, Aggregate::Sum)?,
                count()?,
                true,
            )),
            // Counts do not prove disjointness of the observed values.
            Aggregate::Uniq => None,
        }
    }
}

fn id(name: &str) -> CellId {
    CellId::digest(name.as_bytes())
}

fn slot(name: &str) -> Slot {
    Slot {
        expression: id(name),
        input: id("deals"),
        carrier: id("number"),
    }
}

fn source(table: &'static str, slots: &[(Slot, &'static str)], bytes: u64) -> Source {
    Source {
        table,
        population: id("deals"),
        identity: id("deals.id"),
        key: vec![(scalar_key(id("deals.id")), "id")],
        coverage: Coverage::Total,
        columns: slots.iter().copied().collect(),
        bytes: Some(bytes),
        lag: Some(1),
        snapshot: Some(7),
    }
}

fn policy(names: &[&'static str]) -> Policy {
    Policy {
        allowed: names.iter().map(|&name| (name, 0)).collect(),
        baseline: Vec::new(),
        mode: Mode::Improve,
        max_lag: None,
        prefer_fresh: false,
        same_snapshot: true,
    }
}

fn route_queries() -> (String, String) {
    let amount = slot("amount");
    let previous = slot("lag(amount) over buyer order by time,id");
    let buyer = Slot {
        carrier: id("buyer.id"),
        ..slot("buyer")
    };
    let wanted = [amount, previous, buyer];
    let all = [(amount, "amount"), (previous, "prev"), (buyer, "buyer_id")];
    let mut detail = source("detail", &all[1..2], 12);
    detail.coverage = Coverage::Optional;
    let mut paid = source("paid", &all, 1);
    paid.columns.remove(&previous);
    paid.columns.insert(
        Slot {
            input: id("paid only"),
            ..previous
        },
        "prev",
    );
    let mut lost = source("inner_wide", &all, 1);
    lost.population = id("deals with buyer");
    let mut wrong = source("wrong_id", &all, 1);
    wrong.identity = id("other.id");
    let mut display = source("display", &all, 1);
    display.columns.remove(&buyer);
    display.columns.insert(
        Slot {
            carrier: id("buyer._value"),
            ..buyer
        },
        "buyer_label",
    );
    let mut catalog = [
        source("deals", &[all[0], all[2]], 9),
        detail,
        source("wide", &all, 10),
        paid,
        lost,
        wrong,
        display,
        source("secret", &all, 0),
    ];
    let mut p = policy(&[
        "deals",
        "detail",
        "wide",
        "paid",
        "inner_wide",
        "wrong_id",
        "display",
    ]);
    p.baseline = vec!["deals", "detail"];
    p.mode = Mode::FirstFeasible;
    let problem = Problem::index(&catalog, id("deals"), id("deals.id"), &wanted, &p).unwrap();
    assert_eq!(problem.rejected["secret"], Rejected::Unauthorized);
    assert_eq!(problem.rejected["inner_wide"], Rejected::Population);
    assert_eq!(problem.rejected["wrong_id"], Rejected::Identity);
    let base = problem.search(PROFILE).unwrap().best.unwrap();
    let sql = problem.lower(base).unwrap();
    let explicit = sql.clone();
    assert!(sql.contains("LEFT JOIN") && sql.contains("detail"), "{sql}");
    p.mode = Mode::Improve;
    let problem = Problem::index(&catalog, id("deals"), id("deals.id"), &wanted, &p).unwrap();
    // Neither cheap source is sufficient alone. Together they are valid:
    // paid supplies the typed buyer and display supplies the unfiltered lag.
    let pair = problem.search(PROFILE).unwrap().best.unwrap();
    assert_eq!(pair.bytes, 2);
    let joined = problem.lower(pair).unwrap();
    assert!(
        joined.contains("INNER JOIN")
            && joined.contains("buyer_id")
            && !joined.contains("buyer_label"),
        "{joined}"
    );
    // Split their snapshots. No cross-snapshot repair is allowed.
    catalog
        .iter_mut()
        .find(|s| s.table == "display")
        .unwrap()
        .snapshot = Some(8);
    let problem = Problem::index(&catalog, id("deals"), id("deals.id"), &wanted, &p).unwrap();
    let better = problem.search(PROFILE).unwrap().best.unwrap();
    assert_eq!(better.bytes, 10);
    let sql = problem.lower(better).unwrap();
    assert!(
        sql.contains("wide") && !sql.contains("JOIN") && sql.contains("buyer_id"),
        "{sql}"
    );
    let capped = problem
        .search(Limits {
            steps: 0,
            ..PROFILE
        })
        .unwrap();
    assert!(capped.truncated);
    assert_eq!(capped.generated, 0);
    assert_eq!(capped.best, Some(base));
    crate::interrupt::with_test_plan_budget(0, || {
        assert!(problem.search(PROFILE).is_err());
    });
    (explicit, sql)
}

fn composite_query() -> String {
    let identity = id("buyer_segment");
    let buyer = scalar_key(id("buyer_segment.buyer"));
    let segment = KeyPart {
        role: id("buyer_segment.segment"),
        carrier: id("segment.key"),
        physical: PhysicalType::Text,
        nullable: true,
    };
    let wanted = [slot("amount")];
    let mut root = source("pairs", &[], 10);
    root.identity = identity;
    root.key = vec![(buyer, "buyer"), (segment, "segment")];
    let detail = |table: &'static str, key| {
        let mut s = source(table, &[(wanted[0], "amount")], 1);
        s.identity = identity;
        s.coverage = Coverage::Optional;
        s.key = key;
        s
    };
    let display = KeyPart {
        carrier: id("segment._value"),
        ..segment
    };
    let catalog = [
        root,
        detail(
            "amounts",
            vec![(buyer, "user_id"), (segment, "segment_key")],
        ),
        detail(
            "reversed",
            vec![(segment, "segment_key"), (buyer, "user_id")],
        ),
        detail(
            "rendered",
            vec![(buyer, "user_id"), (display, "segment_key")],
        ),
    ];
    let p = policy(&["pairs", "amounts", "reversed", "rendered"]);
    let q = Problem::index_by(
        &catalog,
        id("deals"),
        identity,
        &[buyer, segment],
        &wanted,
        &p,
    )
    .unwrap();
    assert_eq!(q.rejected["reversed"], Rejected::Identity);
    assert_eq!(q.rejected["rendered"], Rejected::Identity);
    let route = q
        .search(Limits {
            depth: 0,
            ..PROFILE
        })
        .unwrap()
        .best
        .unwrap();
    let sql = q.lower(route).unwrap();
    assert!(
        sql.contains("LEFT JOIN") && sql.contains("user_id"),
        "{sql}"
    );
    assert_eq!(sql.matches("IS NOT DISTINCT FROM").count(), 1, "{sql}");
    sql
}

#[test]
fn typed_key_roles_preserve_nullable_components() {
    composite_query();
}

#[test]
fn explicit_and_improved_routes_use_the_same_relational_printer() {
    route_queries();
}

#[test]
fn policy_is_hard_and_missing_statistics_are_not_free() {
    let x = slot("x");
    let y = slot("y");
    let mut catalog = [
        source("a", &[(x, "x")], 10),
        source("b", &[(y, "y")], 10),
        source("c", &[(x, "x"), (y, "y")], 80),
    ];
    catalog[0].lag = None;
    catalog[1].snapshot = Some(8);
    catalog[2].lag = Some(5);
    let mut p = policy(&["a", "b", "c"]);
    let wanted = [x, y];
    let run = |sources: &[Source], policy: &Policy| {
        let q = Problem::index(sources, id("deals"), id("deals.id"), &wanted, policy).unwrap();
        q.search(PROFILE).unwrap().best
    };
    assert_eq!(run(&catalog, &p).unwrap().bytes, 80);
    p.same_snapshot = false;
    assert_eq!(run(&catalog, &p).unwrap().bytes, 20);
    p.max_lag = Some(3);
    assert!(run(&catalog, &p).is_none());
    p.max_lag = None;
    catalog[1].bytes = None;
    assert_eq!(run(&catalog, &p).unwrap().sources, 4);
    p.mode = Mode::FirstFeasible;
    p.prefer_fresh = true;
    catalog[2].lag = Some(0);
    assert_eq!(run(&catalog, &p).unwrap().sources, 4);
    p.allowed.remove("c");
    catalog[0].coverage = Coverage::Optional;
    catalog[1].coverage = Coverage::Optional;
    assert!(run(&catalog, &p).is_none());
}

#[test]
fn bounded_search_matches_exhaustive_oracle_on_three_tables() {
    let wanted = [slot("x"), slot("y"), slot("z")];
    let p = policy(&["a", "b", "c"]);
    let mut feasible = 0;
    for mut code in 0..21_usize.pow(3) {
        let mut masks = [0; 3];
        let catalog: [Source; 3] = std::array::from_fn(|i| {
            let mask = code % 7 + 1;
            let cost = code / 7 % 3 + 1;
            code /= 21;
            masks[i] = mask;
            let mut s = source(["a", "b", "c"][i], &[], cost as u64);
            for (j, key) in wanted.iter().enumerate() {
                if mask & (1 << j) != 0 {
                    s.columns.insert(*key, ["x", "y", "z"][j]);
                }
            }
            s
        });
        let oracle = (1..=7u128)
            .filter_map(|m| {
                let covered = bits(m).fold(0, |mask, i| mask | masks[i]);
                (covered == 7).then(|| {
                    (
                        bits(m)
                            .map(|i| u128::from(catalog[i].bytes.unwrap()))
                            .sum::<u128>(),
                        m.count_ones(),
                        m,
                    )
                })
            })
            .min();
        let problem = Problem::index(&catalog, id("deals"), id("deals.id"), &wanted, &p).unwrap();
        let attempt = problem.search(PROFILE).unwrap();
        assert!(!attempt.truncated);
        assert!(
            attempt.generated
                <= PROFILE.roots * (1 + PROFILE.depth * PROFILE.width * PROFILE.fanout)
        );
        assert_eq!(attempt.best.map(State::cost), oracle);
        feasible += usize::from(oracle.is_some());
    }
    assert_eq!(feasible, 7155);
}

fn rollup_query() -> String {
    let goal = Observations {
        population: id("valid purchases"),
        operand: id("amount"),
        numeric_contract: id("exact"),
    };
    let buyer = id("buyer");
    let mut daily = PartialGroups {
        observations: goal,
        keys: vec![buyer, id("day")],
        partition_proven: true,
        includes_empty_measures: true,
        exact_merge: true,
        states: vec![(
            Aggregate::Avg,
            Sql::column("d", "daily_avg", PhysicalType::Decimal, true),
        )],
    };
    assert!(daily.merge(goal, buyer, Aggregate::Avg).is_none());
    daily.states.push((
        Aggregate::Sum,
        Sql::column("d", "s", PhysicalType::Decimal, true),
    ));
    daily.states.push((
        Aggregate::Count,
        Sql::column("d", "n", PhysicalType::Int, true),
    ));
    let mean = daily.merge(goal, buyer, Aggregate::Avg).unwrap();
    let key = Sql::column("d", "buyer", PhysicalType::Int, false);
    let mut select = Select::new(vec![key.clone(), mean]);
    select.from = Some(From::aliased(RelationRef::Table("daily".into()), "d"));
    select.clauses.push(relation::Clause::Group(vec![key]));
    let sql = relation::print(&[], &select.query()).unwrap();
    assert!(
        sql.contains("NULLIF") && sql.matches("SUM(").count() == 2 && !sql.contains("daily_avg"),
        "{sql}"
    );
    assert!(daily.merge(goal, buyer, Aggregate::Uniq).is_none());
    assert!(daily
        .merge(
            Observations {
                population: id("all"),
                ..goal
            },
            buyer,
            Aggregate::Sum
        )
        .is_none());
    daily.partition_proven = false;
    assert!(daily.merge(goal, buyer, Aggregate::Count).is_none());
    daily.partition_proven = true;
    daily.includes_empty_measures = false;
    assert!(daily.merge(goal, buyer, Aggregate::Avg).is_none());
    daily.includes_empty_measures = true;
    daily.exact_merge = false;
    assert!(daily.merge(goal, buyer, Aggregate::Sum).is_none());
    sql
}

#[test]
fn rollup_uses_sum_and_count_of_the_same_observations() {
    rollup_query();
}

#[test]
fn first_feasible_preserves_provider_priority_and_freshness() {
    let wanted = [slot("x")];
    let mut catalog = [
        source("anchor", &[], 10),
        source("cheap", &[(wanted[0], "x")], 1),
        source("fresh", &[(wanted[0], "x")], 80),
    ];
    catalog[1].coverage = Coverage::Optional;
    catalog[2].coverage = Coverage::Optional;
    catalog[2].lag = Some(0);
    let mut p = policy(&["anchor", "cheap", "fresh"]);
    p.mode = Mode::FirstFeasible;
    p.prefer_fresh = true;
    let run = |p: &Policy| {
        let q = Problem::index(&catalog, id("deals"), id("deals.id"), &wanted, p).unwrap();
        q.search(Limits {
            width: 1,
            ..PROFILE
        })
        .unwrap()
        .best
        .unwrap()
        .bytes
    };
    assert_eq!(run(&p), 90);
    p.allowed.insert("fresh", 1);
    assert_eq!(run(&p), 11);
}

#[test]
fn mandatory_sources_use_work_but_no_branch_depth() {
    let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
    let wanted = names.map(slot);
    let mut catalog = vec![source("anchor", &[], 1)];
    let mut other = source("other", &[], 1);
    other.coverage = Coverage::Optional;
    other.snapshot = Some(8);
    for (name, field) in names.into_iter().zip(wanted) {
        let mut table = source(name, &[(field, "v")], 1);
        table.coverage = Coverage::Optional;
        catalog.push(table);
        other.columns.insert(field, name);
    }
    catalog.push(other);
    let mut p = policy(&names);
    p.allowed.insert("anchor", 0);
    p.allowed.insert("other", 0);
    let run = |p: &Policy, steps| {
        Problem::index(&catalog, id("deals"), id("deals.id"), &wanted, p)
            .unwrap()
            .search(Limits {
                roots: 1,
                depth: 0,
                width: 0,
                fanout: 0,
                steps,
            })
            .unwrap()
    };
    let complete = run(&p, wanted.len() + 1);
    assert!(!complete.truncated);
    assert_eq!(complete.generated, 1);
    let plan = complete.best.unwrap();
    assert_eq!(plan.sources.count_ones(), 11);
    assert_eq!(plan.bytes, 11);
    let capped = run(&p, 4);
    assert!(capped.truncated && capped.best.is_none());
    assert_eq!(capped.generated, 0);
    p.baseline = vec!["anchor"];
    p.baseline.extend(names);
    let reserved = run(&p, 4);
    assert!(reserved.truncated);
    assert_eq!(reserved.best, Some(plan));
}

#[test]
fn dense_provider_choices_do_not_enumerate_combinations() {
    // Eight anchors and eight independent choices for each of eight columns.
    let names = "a0 a1 a2 a3 a4 a5 a6 a7
                 b0 b1 b2 b3 b4 b5 b6 b7
                 c0 c1 c2 c3 c4 c5 c6 c7
                 d0 d1 d2 d3 d4 d5 d6 d7
                 e0 e1 e2 e3 e4 e5 e6 e7
                 f0 f1 f2 f3 f4 f5 f6 f7
                 g0 g1 g2 g3 g4 g5 g6 g7
                 h0 h1 h2 h3 h4 h5 h6 h7
                 i0 i1 i2 i3 i4 i5 i6 i7"
        .split_whitespace()
        .collect::<Vec<_>>();
    let wanted = ["a", "b", "c", "d", "e", "f", "g", "h"].map(slot);
    let mut catalog = Vec::new();
    for (i, &name) in names.iter().enumerate() {
        let mut table = source(name, &[], 1);
        if i >= 8 {
            table.coverage = Coverage::Optional;
            table.columns.insert(wanted[i / 8 - 1], "v");
        }
        catalog.push(table);
    }
    let p = policy(&names);
    let problem = Problem::index(&catalog, id("deals"), id("deals.id"), &wanted, &p).unwrap();
    let result = problem.search(PROFILE).unwrap();
    assert!(result.truncated);
    assert_eq!(result.best.unwrap().bytes, 9);
    assert!(result.generated <= 1032);
    for steps in [0, 1, 4, 8, 16, 32, 64] {
        let partial = problem.search(Limits { steps, ..PROFILE }).unwrap();
        assert!(partial.truncated && partial.generated <= steps);
        assert!(partial.best.is_none());
    }
}

#[test]
#[ignore = "requires sqlite3 CLI with window support"]
fn compare_alternative_queries_to_rows() {
    // Execute only the common SQL subset. This is not a dialect conformance test.
    let (explicit, improved) = route_queries();
    let rollup = rollup_query();
    let composite = composite_query();
    let sql = format!(
        r#"
        CREATE TABLE deals(id INTEGER PRIMARY KEY, amount REAL, buyer_id INTEGER, day INTEGER);
        INSERT INTO deals VALUES
            (1, 0, 7, 1), (2, 6, 7, 1), (3, NULL, 7, 2), (4, 12, 7, 2),
            (5, NULL, 9, 1), (6, 0, 8, 1), (7, 5, 7, 3);
        CREATE VIEW wide AS SELECT id, amount, LAG(amount) OVER
            (PARTITION BY buyer_id ORDER BY day, id) AS prev, buyer_id FROM deals;
        CREATE VIEW detail AS SELECT id, prev FROM wide WHERE prev IS NOT NULL;
        CREATE VIEW daily AS SELECT buyer_id AS buyer, day, SUM(amount) AS s,
            NULLIF(COUNT(amount),0) AS n FROM deals GROUP BY buyer_id, day;
        SELECT * FROM ({explicit}) ORDER BY 1;
        SELECT * FROM ({improved}) ORDER BY 1;
        SELECT buyer_id, AVG(amount) FROM deals GROUP BY buyer_id ORDER BY 1;
        SELECT * FROM ({rollup}) ORDER BY 1;
        CREATE TABLE pairs(buyer INTEGER, segment TEXT);
        INSERT INTO pairs VALUES (1,NULL), (1,'all'), (2,NULL);
        CREATE TABLE amounts(user_id INTEGER, segment_key TEXT, amount INTEGER);
        INSERT INTO amounts VALUES (1,NULL,7), (1,'all',9), (3,NULL,11);
        SELECT * FROM ({composite}) ORDER BY 1,2;
    "#
    );
    let output = std::process::Command::new("sqlite3")
        .args([
            "-batch",
            "-bail",
            "-init",
            "/dev/null",
            "-nullvalue",
            "NULL",
            ":memory:",
            &sql,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{sql}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let rows = stdout.lines().collect::<Vec<_>>();
    assert_eq!(rows.len(), 23, "{stdout}");
    assert_eq!(rows[..7], rows[7..14]);
    assert_eq!(rows[14..17], rows[17..20]);
    assert_eq!(rows[14..17], ["7|5.75", "8|0.0", "9|NULL"]);
    assert_eq!(rows[20..], ["1|NULL|7", "1|all|9", "2|NULL|NULL"]);
}
