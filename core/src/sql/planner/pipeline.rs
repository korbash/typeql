//! A lookup extends a population with columns without changing its facts.
//! Row-preserving extensions that several consumers read belong to the
//! population's input, so independent aggregates and successive windows
//! can use the same joined rows.
use super::{Planner, Result};
use crate::sql::relation::{
    Expression, From, JoinClause, Lookup, LookupKind, Query, RelationRef, Select, SqlId,
};
use crate::sql::{scalar::PhysicalType, Sql};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

type Field = (String, PhysicalType);
type LookupUses = BTreeMap<Arc<Lookup>, BTreeSet<Field>>;

#[derive(Default)]
struct Use {
    readers: usize,
    fields: BTreeMap<Field, String>,
    /// Distance from the original rows. A later extension carries its
    /// predecessors' fields, so a reader can use one input.
    level: usize,
}

struct Pipeline {
    relations: Vec<String>,
    lookups: HashMap<Arc<Lookup>, Use>,
    rewritten: HashMap<SqlId, Sql>,
}

impl Pipeline {
    fn new(input: String) -> Self {
        Self {
            relations: vec![input],
            lookups: HashMap::new(),
            rewritten: HashMap::new(),
        }
    }

    fn observe(&mut self, select: &Select, alias: &str) {
        for (lookup, fields) in uses(select, alias) {
            let entry = self.lookups.entry(lookup).or_default();
            entry.readers += 1;
            entry
                .fields
                .extend(fields.into_iter().map(|field| (field, String::new())));
        }
    }

    /// Extend the input `input` of `select` (its rows, or the rows of one
    /// role of a product) with the shared lookups found from those rows.
    fn extend(
        &mut self,
        planner: &mut Planner<'_>,
        select: &mut Select,
        input: Input,
        physical_names: &HashSet<String>,
    ) -> Result<()> {
        let Some(alias) = input.of(select).alias.clone() else {
            return Ok(());
        };
        let mut latest = 0;
        // Each pass places the shared lookups whose keys read only the input
        // rows and the lookups already placed: a chain of lookups is one join
        // per link, below every reader.
        loop {
        let mut new = Vec::new();
        for (lookup, _) in uses(select, &alias) {
            let Some(demand) = self.lookups.get(&lookup).filter(|site| site.readers > 1) else {
                continue;
            };
            latest = latest.max(demand.level);
            let mut dependencies = Vec::new();
            lookup.visit_probes(&mut |probe| direct_lookups(probe, &mut dependencies));
            let placed = dependencies
                .iter()
                .all(|dependency| self.lookups.get(dependency).is_some_and(|site| site.level > 0));
            if demand.level == 0 && placed && !new.contains(&lookup) {
                new.push(lookup);
            }
        }
        if new.is_empty() {
            break;
        }
        {
            latest = self.relations.len();
            let input = self.relations.last().expect("pipeline input").clone();
            // A key reading a placed lookup reads its column of the input.
            let resolved = new
                .iter()
                .map(|lookup| lookup.map_probes(&mut |probe| self.placed_columns(probe, &alias)))
                .collect::<Vec<_>>();
            let (input_name, probes) = prepare_keys(planner, &resolved, input, &alias, physical_names);
            let mut projected = vec![Sql::all_columns(&alias)];
            for (lookup, resolved) in new.into_iter().zip(resolved) {
                let demand = self.lookups.get_mut(&lookup).expect("demanded lookup");
                demand.level = latest;
                let lookup = resolved;
                let lookup = match probes.is_empty() {
                    true => lookup.map_probes(&mut |value| simple_probe(value)),
                    false => lookup.map_probes(&mut |value| {
                        probes.get(value).map_or_else(
                            || simple_probe(value),
                            |name| Sql::column_like(&alias, name, value),
                        )
                    }),
                };
                for ((field, physical), name) in &mut demand.fields {
                    *name = column_name(planner, physical_names);
                    projected.push(Sql::found(&lookup, field, *physical).aliased(name));
                }
            }
            let mut input = Select::new(projected);
            input.shared_rows = true;
            input.from = Some(From::aliased(RelationRef::Cte(input_name), &alias));
            let query = planner.lower_select(input)?;
            let name = planner.cte_name("joined_rows");
            planner.ctes.push((name.clone(), query));
            self.relations.push(name);
        }
        }
        if latest > 0 {
            *input.of_mut(select) =
                From::aliased(RelationRef::Cte(self.relations[latest].clone()), &alias);
            // All shared lookups a subtree reads have already been placed.
            // Their column names remain valid in every later input of these
            // rows, so a prefix read by many stages is rewritten only once.
            select.expressions_mut(|value| {
                // A lookup is recognized by its original node: a chained
                // lookup's key has already been rewritten below it.
                *value = value.rewrite_original_in_scope(&mut self.rewritten, &mut |node, _| {
                    let Expression::Found(lookup, column) = node.0.as_ref() else {
                        return None;
                    };
                    let demand = self.lookups.get(lookup)?;
                    if demand.level == 0 || demand.level > latest {
                        return None;
                    }
                    demand
                        .fields
                        .get(&(column.name.clone(), column.physical))
                        .map(|name| column.at(&alias, name))
                });
            });
        }
        Ok(())
    }
}

impl Pipeline {
    /// `value` with each column of a placed lookup read as the input's
    /// column that carries it.
    fn placed_columns(&self, value: &Sql, alias: &str) -> Sql {
        value.rewrite(&mut |node| {
            let Expression::Found(lookup, column) = node.0.as_ref() else {
                return None;
            };
            let demand = self.lookups.get(lookup).filter(|site| site.level > 0)?;
            demand
                .fields
                .get(&(column.name.clone(), column.physical))
                .map(|name| column.at(alias, name))
        })
    }
}

/// An input relation of a select: its rows, or the rows of a product role.
#[derive(Clone, Copy)]
enum Input {
    From,
    Role(usize),
}

impl Input {
    /// The inputs of `select` read from a named relation, with its name.
    fn all(select: &Select) -> Vec<(Self, String)> {
        let named = |from: &From| match &from.relation {
            RelationRef::Cte(name) => Some(name.clone()),
            _ => None,
        };
        let mut inputs = Vec::new();
        if let Some(name) = select.from.as_ref().and_then(named) {
            inputs.push((Self::From, name));
        }
        for (index, join) in select.joins.iter().enumerate() {
            if let JoinClause::Role(target) = join {
                if let Some(name) = named(target) {
                    inputs.push((Self::Role(index), name));
                }
            }
        }
        inputs
    }

    fn of(self, select: &Select) -> &From {
        match (self, &select.from) {
            (Self::Role(index), _) => match &select.joins[index] {
                JoinClause::Role(target) => target,
                _ => unreachable!("a product role input"),
            },
            (Self::From, Some(from)) => from,
            (Self::From, None) => unreachable!("a select input"),
        }
    }

    fn of_mut(self, select: &mut Select) -> &mut From {
        match self {
            Self::Role(index) => match &mut select.joins[index] {
                JoinClause::Role(target) => target,
                _ => unreachable!("a product role input"),
            },
            Self::From => select.from.as_mut().expect("a select input"),
        }
    }
}

fn column_name(planner: &mut Planner<'_>, physical_names: &HashSet<String>) -> String {
    let mut name = planner.alias("__typeql_row_column_");
    while physical_names.contains(&name) {
        name.push('_');
    }
    name
}

/// A key that its literals reduce to a column of the rows is read as it.
fn simple_probe(probe: &Sql) -> Sql {
    let decided = probe.decided();
    match decided.as_column() {
        Some(_) => decided,
        None => probe.clone(),
    }
}

/// Compute the join keys on the input rows before they gain the columns of
/// the joined relation. Keep the existing columns available to later stages.
fn prepare_keys(
    planner: &mut Planner<'_>,
    lookups: &[Arc<Lookup>],
    input: String,
    alias: &str,
    physical_names: &HashSet<String>,
) -> (String, BTreeMap<Sql, String>) {
    let mut probes = BTreeMap::new();
    for lookup in lookups {
        lookup.visit_probes(&mut |probe| {
            if simple_probe(probe).as_column().is_none() {
                probes
                    .entry(probe.clone())
                    .or_insert_with(|| column_name(planner, physical_names));
            }
        });
    }
    if probes.is_empty() {
        return (input, probes);
    }
    let mut projection = vec![Sql::all_columns(alias)];
    projection.extend(
        probes
            .iter()
            .map(|(value, name)| value.clone().aliased(name)),
    );
    let mut select = Select::new(projection);
    select.from = Some(From::aliased(RelationRef::Cte(input), alias));
    let name = planner.cte_name("lookup_keys");
    planner.ctes.push((name.clone(), select.query()));
    (name, probes)
}

/// The lookups a value reads directly: not those only the keys of another
/// lookup it reads read.
fn direct_lookups(value: &Sql, found: &mut Vec<Arc<Lookup>>) {
    fn walk(value: &Sql, found: &mut Vec<Arc<Lookup>>, seen: &mut HashSet<SqlId>) {
        if !seen.insert(value.1) {
            return;
        }
        match value.0.as_ref() {
            Expression::Found(lookup, _) => {
                if !found.contains(lookup) {
                    found.push(lookup.clone());
                }
            }
            Expression::Alias { value, .. } | Expression::GroupAggregate(value) => walk(value, found, seen),
            Expression::Value(_, parts) | Expression::Native(_, parts) => {
                for part in parts {
                    walk(part, found, seen);
                }
            }
            _ => {}
        }
    }
    walk(value, found, &mut HashSet::new());
}

/// Whether a lookup extends the rows `alias` without changing them: found
/// by keys computed totally on those rows, possibly through other such
/// lookups (a chain). Each lookup is decided once.
fn eligible(lookup: &Arc<Lookup>, alias: &str, known: &mut HashMap<Arc<Lookup>, bool>) -> bool {
    if let Some(&decided) = known.get(lookup) {
        return decided;
    }
    let decided = match &lookup.kind {
        LookupKind::Single => true,
        LookupKind::Keys { keys, inner: false } => keys.iter().all(|key| {
            let probe = &key.probe;
            if let Some(column) = probe.as_column() {
                return column.relation == alias;
            }
            let mut dependencies = Vec::new();
            direct_lookups(probe, &mut dependencies);
            let mut local = true;
            probe.visit_columns_outside_lookups(&mut |column| local &= column.relation == alias);
            local
                && dependencies.iter().all(|dependency| eligible(dependency, alias, known))
                && probe.physical() != PhysicalType::Variant
                && !probe.row_may_raise()
                && !probe.contains_window()
                && !probe.contains_group_aggregate()
        }),
        _ => false,
    };
    known.insert(lookup.clone(), decided);
    decided
}

/// The lookups found from the rows `alias` of `select`.
fn uses(select: &Select, alias: &str) -> LookupUses {
    let mut uses = LookupUses::new();
    let mut known = HashMap::new();
    select.visit_expressions(|value| {
        value.visit_found(&mut |lookup, column| {
            // A probe that needs another row operator or a guard stays where
            // its dependencies and demand are available. A no-key aggregate
            // is one row, so reading its result preserves the population too.
            if eligible(lookup, alias, &mut known) {
                uses.entry(lookup.clone())
                    .or_default()
                    .insert((column.name.clone(), column.physical));
            }
        })
    });
    uses
}

impl Planner<'_> {
    /// Work in input order. When a stage can read the result of a lookup,
    /// its target has already been built, even if it is an earlier
    /// aggregate of this same population.
    pub(super) fn lower_rows(&mut self, ctes: Vec<(String, Query)>, root: &Query) -> Result<Query> {
        let mut pipelines = self
            .row_inputs
            .values()
            .map(|name| (name.clone(), Pipeline::new(name.clone())))
            .collect::<HashMap<_, _>>();
        let mut used = HashSet::new();
        root.visit_inputs(&mut |name| {
            used.insert(name.to_owned());
        });
        for (name, query) in ctes.iter().rev() {
            if used.contains(name) {
                query.visit_inputs(&mut |name| {
                    used.insert(name.to_owned());
                });
            }
        }
        for query in ctes
            .iter()
            .filter(|(name, _)| used.contains(name))
            .map(|(_, query)| query)
            .chain(std::iter::once(root))
        {
            query.visit_selects(&mut |select| {
                for (input, name) in Input::all(select) {
                    let alias = input.of(select).alias.clone();
                    if let (Some(pipeline), Some(alias)) = (pipelines.get_mut(&name), alias) {
                        pipeline.observe(select, &alias);
                    }
                }
            });
        }
        let physical_names = self.reads.physical_names();
        let lower =
            |planner: &mut Self, pipelines: &mut HashMap<String, Pipeline>, query: &Query| {
                query.try_rewrite_selects(&mut |mut select| {
                    for (input, name) in Input::all(&select) {
                        if let Some(pipeline) = pipelines.get_mut(&name) {
                            pipeline.extend(planner, &mut select, input, &physical_names)?;
                        }
                    }
                    planner.lower_select(select)
                })
            };
        for (name, query) in ctes.into_iter().filter(|(name, _)| used.contains(name)) {
            let query = lower(self, &mut pipelines, &query)?;
            self.record_cte(name, query);
        }
        lower(self, &mut pipelines, root)
    }
}
