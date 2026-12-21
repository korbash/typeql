//! The planner's entry for data tests (docs/data-validation.md §3): the
//! facts of one table are planned as an ordinary display of its rows, with
//! the same condition on rows and the same exclusion of a NULL key. Only the
//! columns a test checks are read without their promise, so that no
//! simplification can rely on what the test verifies.
use super::*;
use crate::sql::relation::RelationRef;

/// What a data test reads differently from an ordinary query.
#[derive(Clone)]
pub(crate) struct Untrusted {
    /// The binding of the tested table.
    pub binding: String,
    pub scan: crate::storage::bindings::constraints::ReadConstraint,
    /// Physical columns read with these types instead of their promised
    /// ones; each of them may be NULL.
    pub columns: BTreeMap<String, crate::semantic_plan::Type>,
    /// Read the rows whose whole scalar key is NULL as well (`fact_key`).
    pub null_keys: bool,
    pub(in crate::sql) scope: Option<crate::sql::data_tests::scope::PhysicalScope>,
    pub(in crate::sql) links: BTreeMap<CellId, CheckedValue>,
}

#[derive(Clone)]
pub(in crate::sql) enum CheckedValue {
    Direct(CellId),
    Valid,
    Lookup(CheckedLookup),
}

#[derive(Clone)]
pub(in crate::sql) struct CheckedLookup {
    probe: CellId,
    relation: RelationRef,
    membership: Option<RelationRef>,
    key: PhysicalType,
    value: Option<PhysicalType>,
}

impl Planner<'_> {
    /// A test can apply ordinary scalar operators to a previously resolved
    /// value. Request its validity separately, even for NULL-valued results.
    pub(super) fn linked_scalar(&mut self, id: &CellId, rows: RowsId) -> Result<Option<Value>> {
        use crate::sql::relation::Lookup;
        let link = match self.untrusted.and_then(|pin| pin.links.get(id)).cloned() {
            None => return Ok(None),
            Some(CheckedValue::Direct(cell)) => return self.cell(&cell, rows).map(Some),
            Some(CheckedValue::Valid) => return Ok(Some(Value::plain(Sql::bool(true)))),
            Some(CheckedValue::Lookup(link)) => link,
        };
        let probe = self.cell(&link.probe, rows)?.sql;
        if link.key != probe.physical() {
            return Err(crate::CoreError::UnavailableReference(
                "нет совместимого скалярного ключа для обратного поиска".into(),
            )
            .into());
        }
        let lookup = Lookup::equal(link.relation, probe.clone(), "key_1", false, "ref");
        let value = match link.value {
            Some(kind) => Sql::found(&lookup, "stored", kind),
            None => {
                let unique = |lookup: &std::sync::Arc<Lookup>| {
                    let count = Sql::found(lookup, "multiplicity", PhysicalType::Int);
                    Sql::binary(crate::formula::Operator::Equal, count, Sql::int(1), false)
                };
                let mut valid = unique(&lookup);
                if let Some(source) = link.membership {
                    let member =
                        Lookup::equal(source, probe.clone(), "lookup_value", false, "member");
                    valid = Sql::predicates(true, true, [valid, unique(&member)]);
                }
                Sql::predicates(false, true, [probe.is_null(false), valid])
            }
        };
        Ok(Some(Value::plain(value)))
    }
}

impl Untrusted {
    pub(in crate::sql) fn direct(&mut self, cell: CellId, fields: (CellId, CellId)) {
        self.links.insert(fields.0, CheckedValue::Direct(cell));
        self.links.insert(fields.1, CheckedValue::Valid);
    }

    pub(in crate::sql) fn link(
        &mut self,
        probe: CellId,
        fields: (CellId, CellId),
        relation: RelationRef,
        membership: Option<RelationRef>,
        key: PhysicalType,
        value: PhysicalType,
    ) {
        let lookup = CheckedLookup {
            probe,
            relation,
            membership,
            key,
            value: Some(value),
        };
        self.links
            .insert(fields.0, CheckedValue::Lookup(lookup.clone()));
        self.links.insert(
            fields.1,
            CheckedValue::Lookup(CheckedLookup {
                value: None,
                ..lookup
            }),
        );
    }

    /// A binding check in Planner::read guards the choice. Validate the
    /// resulting physical plan as well, including postponed dependencies.
    pub(super) fn verify(
        &self,
        ctes: &[(String, Query)],
        output: &Query,
    ) -> std::result::Result<bool, crate::CoreError> {
        let mut result = Ok(());
        let mut found = false;
        for body in ctes.iter().map(|(_, query)| query).chain([output]) {
            body.visit_tables(&mut |name| {
                found = true;
                if result.is_ok() {
                    result = self.scan.verify_scan(name);
                }
            });
        }
        result.map(|()| found)
    }

    pub(super) fn column(&self, binding: &str, name: &str) -> Option<crate::semantic_plan::Type> {
        (self.binding == binding)
            .then(|| self.columns.get(name).cloned())
            .flatten()
    }

    pub(super) fn null_keys(&self, binding: &str) -> bool {
        self.null_keys && self.binding == binding
    }
}

/// A relation over the planned rows: the CTEs so far and a name for a new one.
pub(crate) struct Wrap<'p, 'a> {
    planner: &'p mut Planner<'a>,
    pub ctes: Vec<(String, Query)>,
}

impl Wrap<'_, '_> {
    /// Adds `query` as a CTE and returns its relation.
    pub(crate) fn cte(&mut self, query: Query, hint: &str) -> super::super::relation::RelationRef {
        let name = self.planner.cte_name(hint);
        self.ctes.push((name.clone(), query));
        super::super::relation::RelationRef::Cte(name)
    }
}

/// The SQL of `wrap` applied to the display of `columns` on the facts of
/// `root`: the display query is planned and finished as an ordinary query,
/// then `wrap` builds the test relation over it.
pub(crate) fn compile_test(
    store: &Store,
    temporary: &BTreeMap<CellId, Arc<crate::storage::GraphCell>>,
    root: &CellId,
    columns: &[(String, Option<CellId>)],
    untrusted: &Untrusted,
    wrap: impl FnOnce(
        &mut Wrap<'_, '_>,
        Query,
        &[ResultColumn],
    ) -> std::result::Result<(Query, Vec<ResultColumn>), crate::CoreError>,
) -> std::result::Result<CompiledQuery, crate::CoreError> {
    super::super::relation::with_interning(|| {
        crate::semantic_plan::Type::with_proof_memo(|| {
            let formulas = DisplayFormulas::default();
            let conditions = HashMap::new();
            // The root is a pinned ImplementationRead. No choice pass,
            // query cache or assumptions from the displayed model.
            let decisions = materializations::Decisions::default();
            let context = super::Attempt::direct(store);
            let mut planner = planner(
                &context,
                temporary,
                &formulas,
                &conditions,
                &decisions,
                None,
            )
            .map_err(Failure::into_error)?;
            planner.untrusted = Some(untrusted);
            let (mut query, shown) = planner
                .display(root, columns, &[], None, None)
                .map_err(Failure::into_error)?;
            let ctes = planner.finish(&mut query).map_err(Failure::into_error)?;
            let mut wrapped = Wrap {
                planner: &mut planner,
                ctes,
            };
            let (mut query, result_columns) = wrap(&mut wrapped, query, &shown)?;
            let mut ctes = wrapped.ctes;
            untrusted.verify(&ctes, &query)?;
            if let Some(scope) = &untrusted.scope {
                scope.constrain(&mut ctes, &mut query)?;
            }
            let roles = output_roles(&mut planner);
            let plan = super::super::relation::normalize_for(
                &ctes,
                &query,
                &roles,
                &planner.layouts,
                context.request.dialect,
            )?;
            Ok(CompiledQuery {
                dialect: plan.dialect().as_str().into(),
                sql: plan.print()?,
                reads: Vec::new(),
                parameters: std::mem::take(&mut planner.parameters),
                result_columns,
                materializations: Vec::new(),
                search: None,
            })
        })
    })
}

#[test]
fn pinned_test_rejects_an_unrelated_scan_in_a_deferred_cte() {
    use crate::sql::relation::{with_interning, From, RelationRef, Select};
    use crate::storage::bindings::constraints::ReadConstraint;
    with_interning(|| {
        let test = Untrusted {
            scope: None,
            links: Default::default(),
            binding: "an_alias".into(),
            scan: ReadConstraint::Pinned(
                "dwh.entries".into(),
                typeql_protocol::refresh::SchemaProfile::Snowflake,
            ),
            columns: BTreeMap::new(),
            null_keys: true,
        };
        let scan = |table: &str| {
            let mut select = Select::new(vec![crate::sql::Sql::int(1)]);
            select.from = Some(From::aliased(RelationRef::Table(table.into()), "source"));
            select.query()
        };
        let own = scan("dwh.entries");
        assert!(test.verify(&[], &own).unwrap());
        let constant = Select::new(vec![crate::sql::Sql::int(1)]).query();
        assert!(!test.verify(&[], &constant).unwrap());
        let ctes = [("later".into(), scan("dwh.copy"))];
        assert!(matches!(
            test.verify(&ctes, &own),
            Err(crate::CoreError::UnavailableReference(_))
        ));
    })
}

/// Translate pointwise checks over the physical columns of one pinned read.
/// The caller already owns the rows (either an incoming batch or a check's
/// projection), so only the typed scalar DAG crosses this boundary. In
/// particular we must not apply the read's key filter or deduplicate it.
pub(in crate::sql) fn row_scalars(
    store: &Store,
    temporary: &LocalCells,
    read: CellId,
    untrusted: &Untrusted,
    values: impl IntoIterator<Item = CellId>,
    column: impl Fn(&str) -> super::super::Result<Sql>,
) -> super::super::Result<BTreeMap<CellId, Sql>> {
    let context = Attempt::direct(store);
    let formulas = DisplayFormulas::default();
    let conditions = HashMap::new();
    let decisions = materializations::Decisions::default();
    let mut planner = planner(
        &context,
        temporary,
        &formulas,
        &conditions,
        &decisions,
        None,
    )
    .map_err(Failure::into_error)?;
    planner.untrusted = Some(untrusted);
    let scopes = planner.populations(&read).map_err(Failure::into_error)?;
    let [scope] = scopes.as_slice() else {
        return Err(crate::CoreError::Internal(
            "expected a single physical row".into(),
        ));
    };
    let alias = planner
        .rows(scope.rows)
        .alias()
        .ok_or("missing physical row")?;
    let alias = alias.to_owned();
    let mut scalars = BTreeMap::new();
    let mut inputs = std::collections::BTreeSet::new();
    for cell in values {
        if scalars.contains_key(&cell) {
            continue;
        }
        let value = planner
            .cell(&cell, scope.rows)
            .map_err(Failure::into_error)?
            .sql;
        if value.reads_lookup() || !planner.parameters.is_empty() {
            return Err(crate::CoreError::UnavailableReference(
                "условие требует данных вне проверяемой строки".into(),
            ));
        }
        value.visit_columns(&mut |input| {
            inputs.insert((input.relation.clone(), input.name.clone()));
        });
        scalars.insert(cell, value);
    }
    let mut physical = BTreeMap::new();
    for (relation, name) in inputs {
        if relation != alias {
            return Err(crate::CoreError::UnavailableReference(
                "условие требует другой таблицы".into(),
            ));
        }
        physical.insert(name.clone(), column(&name)?);
    }
    let mut substitute = Sql::column_mapper(|input| physical.get(&input.name).cloned());
    scalars.values_mut().for_each(&mut substitute);
    Ok(scalars)
}

/// Keep every row until the final grouping. In particular neither display
/// coercions nor an inverse lookup may identify two different typed keys.
impl Planner<'_> {
    /// Enumerate each immediate member independently. Resolving the whole
    /// union first would erase the very intersections we are checking.
    /// The branch number is an observation, never part of a fact's identity.
    pub(super) fn partition_contract(&mut self, root: &CellId, parts: &[usize]) -> Result<Query> {
        use crate::semantic_plan::{source, values::{Source, Value as Plan}};
        use crate::sql::relation::{Clause, NativeOp};
        let cell = self.fetch().cell(root)?;
        let Plan::Set { source: Some(Source::Union(members)), .. } = &cell.result.value else {
            return defect("one_of contract without its declared members");
        };
        let mut keys = Vec::new();
        let mut scopes = Vec::new();
        for &index in parts {
            let member = &members[index];
            let recipe = source::resolve(member, &cell.formula, self.fetch())?;
            for scope in self.rows_with_conditions(&cell.formula, member, Some(&recipe), &mut Vec::new())? {
                keys.push(self.fact_of(recipe.address(), scope.rows)?);
                scopes.push((scope, index));
            }
        }
        if scopes.is_empty() {
            let mut empty = Select::new(vec![Sql::int(0).aliased("branches")]);
            empty.clauses.push(Clause::Where(vec![Sql::bool(false)]));
            return Ok(empty.query());
        }
        let (_, values) = self.union_inputs(&keys);
        let mut selects = Vec::with_capacity(scopes.len());
        for ((scope, index), key) in scopes.into_iter().zip(values) {
            selects.push(self.select(vec![
                key.aliased("fact"),
                Sql::int(index as i64).aliased("branch"),
            ], scope)?);
        }
        let rows = self.cte(&Query::union(selects, true), "one_of_members")?;
        let branch = Sql::column("m", "branch", PhysicalType::Int, false);
        let count = Sql::native(NativeOp::DistinctCount, [branch]).group_aggregate();
        let mut grouped = Select::new(vec![count.aliased("branches")]);
        grouped.from = Some(From::aliased(rows, "m"));
        grouped.clauses.push(Clause::Group(vec![
            Sql::column("m", "fact", PhysicalType::Variant, true),
        ]));
        let groups = self.cte(&grouped.query(), "one_of_facts")?;
        let branches = Sql::column("g", "branches", PhysicalType::Int, false);
        let mut bad = Select::new(vec![branches.clone().aliased("branches")]);
        bad.from = Some(From::aliased(groups, "g"));
        bad.clauses.push(Clause::Where(vec![
            Sql::binary(crate::formula::Operator::Greater, branches, Sql::int(1), false),
        ]));
        Ok(bad.query())
    }

    /// Check the promised subset independently. Its predicate is evaluated
    /// on the enumeration of Known, never on a receiver typed as the subset.
    pub(super) fn history_reference_contract(&mut self, root: &CellId, field: &CellId, target: &CellId) -> Result<Query> {
        use crate::semantic_plan::identity::BaseIdentity;
        let source = crate::history::domain(*root, self.fetch())?;
        let linked = crate::history::reference_domain(*target, self.fetch())?.ok_or("missing target")?;
        let base = BaseIdentity::Declared(crate::history::role(&linked.family,"key"));
        let mut keys = Vec::new();
        let population = self.fetch().cell(target)?;
        for scope in self.populations(target)? {
            // A reader may never have projected the ID of the public
            // population. Take the key from the enumerated fact directly.
            let member = self.fact(&population, scope.rows)?;
            let key = self.carried_key(&member, &base, &linked.id)?;
            keys.push(self.select(vec![key.sql.aliased("key"), Sql::int(1).aliased("present")], scope)?);
        }
        let reference = self.cte(&Query::union(keys, true), "allowed_keys")?;
        let mut violations = Vec::new();
        for mut scope in self.populations(root)? {
            let fact = self.cell(field, scope.rows)?;
            let probe = self.carried_key(&fact, &base, &linked.id)?;
            let matched = super::super::relation::Lookup::equal(reference.clone(), probe.sql.clone(), "key", false, "member");
            scope.conditions.push(probe.sql.clone().is_null(true));
            scope.conditions.push(Sql::found(&matched, "present", PhysicalType::Int).is_null(false));
            let mut columns = Vec::new();
            if let Some(source) = &source {
                let id = self.cell(&source.fields["id"], scope.rows)?;
                let revision = self.cell(&source.fields["revision"], scope.rows)?;
                columns.push(id.sql.aliased("source_key"));
                columns.push(revision.sql.aliased("revision"));
            }
            columns.push(probe.sql.aliased("target_key"));
            violations.push(self.select(columns, scope)?);
        }
        Ok(Query::union(violations, true))
    }

    pub(super) fn inverse_contract(&mut self, root: &CellId, metric: &CellId) -> Result<Query> {
        use crate::sql::relation::{Call, Clause, From, Select};
        let scopes = self.populations(root)?;
        let keys = scopes.iter().map(|s| self.cell(metric, s.rows)).collect::<Result<Vec<_>>>()?;
        let (_, values) = self.union_inputs(&keys);
        let parts = scopes.into_iter().zip(values).map(|(scope, value)| {
            self.select(vec![value.aliased("key")], scope)
        }).collect::<Result<Vec<_>>>()?;
        let rows = self.cte(&Query::union(parts, true), "inverse_rows")?;
        let key = Sql::column("r", "key", PhysicalType::Variant, true);
        let count = Sql::call(Call::Count, [Sql::int(1)]).group_aggregate();
        // For a scalar, count the actual values. A logical IS NULL can
        // fold to false using the very totality promise under test.
        let dtype = self.declared_value_type(metric)?.ok_or("missing inverse key type")?;
        let missing = if dtype.has_product_type() || dtype.needs_fact_key() || dtype.is_unit_carrier() {
            key.clone().is_null(false)
        } else {
            let present = Sql::call(Call::Count, [key.clone()]).group_aggregate();
            Sql::binary(crate::formula::Operator::NotEqual, present, count.clone(), false)
        };
        let mut groups = Select::new(vec![
            missing.aliased("missing"),
            count.aliased("occurrences"),
        ]);
        groups.from = Some(From::aliased(rows, "r"));
        groups.clauses.push(Clause::Group(vec![key]));
        let grouped = self.cte(&groups.query(), "inverse_groups")?;
        let occurrences = Sql::column("g", "occurrences", PhysicalType::Int, false);
        let missing = Sql::column("g", "missing", PhysicalType::Bool, false);
        let repeated = Sql::binary(crate::formula::Operator::Greater, occurrences.clone(), Sql::int(1), false);
        let mut bad = Select::new(vec![missing.clone().aliased("missing"), occurrences.aliased("occurrences")]);
        bad.from = Some(From::aliased(grouped, "g"));
        bad.clauses.push(Clause::Where(vec![Sql::predicates(false, false, [missing, repeated])]));
        Ok(bad.query())
    }
}

