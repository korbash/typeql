//! The planner's entry for data tests (docs/data-validation.md §3): the
//! facts of one table are planned as an ordinary display of its rows, with
//! the same condition on rows and the same exclusion of a NULL key. Only the
//! columns a test checks are read without their promise, so that no
//! simplification can rely on what the test verifies.
use super::*;

/// What a data test reads differently from an ordinary query.
pub(crate) struct Untrusted {
    /// The binding of the tested table.
    pub binding: String,
    pub scan: crate::storage::bindings::constraints::ReadConstraint,
    /// Physical columns read with these types instead of their promised
    /// ones; each of them may be NULL.
    pub columns: BTreeMap<String, crate::semantic_plan::Type>,
    /// Read the rows whose whole scalar key is NULL as well (`fact_key`).
    pub null_keys: bool,
}

impl Untrusted {
    /// A binding check in Planner::read guards the choice. Validate the
    /// resulting physical plan as well, including postponed dependencies.
    fn verify(
        &self,
        ctes: &[(String, Query)],
        output: &Query,
    ) -> std::result::Result<(), crate::CoreError> {
        let mut result = Ok(());
        for body in ctes.iter().map(|(_, query)| query).chain([output]) {
            body.visit_tables(&mut |name| {
                if result.is_ok() {
                    result = self.scan.verify_scan(name);
                }
            });
        }
        result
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
            let mut planner = planner(&context, temporary, &formulas, &conditions, &decisions, None)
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
            let (query, result_columns) = wrap(&mut wrapped, query, &shown)?;
            let ctes = wrapped.ctes;
            untrusted.verify(&ctes, &query)?;
            let roles = output_roles(&mut planner);
            let sql = super::super::relation::normalize(&ctes, &query, &roles, &planner.layouts)?
                .print()?;
            Ok(CompiledQuery {
                dialect: "snowflake".into(),
                sql,
                parameters: std::mem::take(&mut planner.parameters),
                result_columns,
                materializations: Vec::new(),
                search: None,
            })
        })
    })
}

impl Untrusted {
    /// Lower an independently pinned test input into the caller's relational
    /// DAG. Layout numbers are private to each planner, so eliminate them
    /// before combining the inputs. All inputs share one SQL interner.
    pub(in crate::sql) fn plan_input(
        &self,
        store: &Store,
        temporary: &BTreeMap<CellId, Arc<crate::storage::GraphCell>>,
        root: &CellId,
        columns: &[(String, Option<CellId>)],
    ) -> std::result::Result<(Vec<(String, Query)>, Query, Vec<ResultColumn>), crate::CoreError>
    {
        let formulas = DisplayFormulas::default();
        let conditions = HashMap::new();
        let decisions = materializations::Decisions::default();
        let context = super::Attempt::direct(store);
        let mut planner = planner(&context, temporary, &formulas, &conditions, &decisions, None)
            .map_err(Failure::into_error)?;
        planner.untrusted = Some(self);
        let (mut query, shown) = planner
            .display(root, columns, &[], None, None)
            .map_err(Failure::into_error)?;
        let ctes = planner.finish(&mut query).map_err(Failure::into_error)?;
        if !planner.parameters.is_empty() {
            return Err(crate::CoreError::UnavailableReference(
                "для межтабличной сверки нужны значения параметров".into(),
            ));
        }
        let roles = output_roles(&mut planner);
        let (ctes, query) =
            super::super::relation::flat::normalize(&ctes, &query, &roles, &planner.layouts)?;
        self.verify(&ctes, &query)?;
        Ok((ctes, query, shown))
    }
}

#[test]
fn pinned_test_rejects_an_unrelated_scan_in_a_deferred_cte() {
    use crate::sql::relation::{with_interning, From, RelationRef, Select};
    use crate::storage::bindings::constraints::ReadConstraint;
    with_interning(|| {
        let test = Untrusted {
            binding: "an_alias".into(),
            scan: ReadConstraint::Pinned("dwh.entries".into()),
            columns: BTreeMap::new(),
            null_keys: true,
        };
        let scan = |table: &str| {
            let mut select = Select::new(vec![crate::sql::Sql::int(1)]);
            select.from = Some(From::aliased(RelationRef::Table(table.into()), "source"));
            select.query()
        };
        let own = scan("dwh.entries");
        assert!(test.verify(&[], &own).is_ok());
        let ctes = [("later".into(), scan("dwh.copy"))];
        assert!(matches!(
            test.verify(&ctes, &own),
            Err(crate::CoreError::UnavailableReference(_))
        ));
    })
}
