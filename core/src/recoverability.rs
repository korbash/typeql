//! Recoverability of target fields from the columns of published
//! tables (semantics §5.4–5.4.1, architecture §3.10).
//!
//! This is the implementation side: a recipe says how to compute a target
//! metric from stored columns. It never changes logical cells or types.
//! Derivation goes from the requested field to the columns over a finite set
//! of rules and subexpressions, without searching for algebraic
//! equivalences:
//!
//! 1. direct read of the same formula cell under any physical name;
//! 2. typed tuples built from stored components by role (a nullable tuple
//!    needs a stored presence flag or a component proven non-null);
//! 3. invertibility transfer ([`crate::invertibility`]);
//! 4. a reference through a stored `K(ref)` with total injective `K`, or per
//!    branch with a stored branch discriminator for a union of bases;
//! 5. `x + c`, `x - c`, `-x`, `x * c` (`c ≠ 0`) on exact numbers, and any
//!    formula with an explicit `:with_inverse`;
//! 6. a `case` whose branches give pairwise distinct literals recovers its
//!    branch.
//!
//! Every column is first unfolded into the values it determines (rules 5
//! and 6 and explicit inverses, transitively); rules 1, 2 and 4 then read
//! those values. A missing rule asks for an explicit `:with_inverse`.
use crate::formula::Operator;
use crate::invertibility::{
    inverse_step, invertibility, ExplicitInverse, Fetch, InverseStep, Invertibility, Undo,
};
use crate::semantic_plan::{
    domains::Domain,
    identity::{BaseIdentity, BuiltinKind},
    subject::{cells, member_inputs, term, OtherKind, Term},
    values::Value,
    Type,
};
use crate::storage::{
    cell_operation::{Argument, Component, Datum, Member, Method, Operation},
    CellFormula, CellId, CellInput,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};

type Result<T> = std::result::Result<T, crate::CoreError>;

// This is an output budget, not a limit on the depth or size of a formula.
const DIAGNOSTIC_NODES: usize = 200;

/// Split presentation only. The system key is a single storage field,
/// even though its public path contains a dot.
fn metric_parts(name: &str) -> (&str, &str) {
    use crate::semantic_plan::identity::BASE_KEY_LABEL;
    if let Some(owner) = name.strip_suffix(BASE_KEY_LABEL).and_then(|s| s.strip_suffix('.')) {
        return (owner, BASE_KEY_LABEL);
    }
    name.rsplit_once('.').unwrap_or((name, name))
}

#[test]
fn missing_property_does_not_expand_shared_terms_into_a_tree() {
    let store = crate::storage::Store::memory().unwrap();
    let mut fetch = store.fetch();
    let wanted = Term::Leaf(CellId::fixture("a"));
    let mut shared = Arc::new(wanted.clone());
    for i in 0..40u8 {
        shared = Arc::new(Term::Other {
            cell: CellId::digest(&[i]),
            kind: OtherKind::Arithmetic {
                operator: Operator::Add,
                operands: [None, None],
            },
            parts: vec![shared.clone(), shared],
        });
    }
    for (parent, expected) in [(Arc::new(wanted.clone()), Some("a.x")), (shared, None)] {
        let mut calls = 0;
        let mut names = |_: &CellId| {
            calls += 1;
            // Fail promptly if an unbounded rendering is reintroduced.
            assert!(calls <= DIAGNOSTIC_NODES);
            Ok("S.a".to_owned())
        };
        let term = Term::Project {
            parent,
            role: "x".into(),
        };
        let columns = [StoredColumn {
            name: "C".into(),
            physical: "C".into(),
            term,
        }];
        let mut deriver = Deriver {
            columns: &columns,
            fetch: &mut fetch,
            names: &mut names,
        };
        let values = deriver.unfold().unwrap();
        let message = deriver
            .missing("S.a", &wanted, &values.0)
            .unwrap()
            .unwrap_err();
        if let Some(expected) = expected {
            assert_eq!(message, format!("S.a: колонка C хранит {expected}; у проекции нет обратной, задайте :with_inverse"));
        } else {
            assert!(message.contains('…'));
        }
    }
}

#[test]
fn only_a_narrowed_null_can_replace_a_missing_column() -> Result<()> {
    let store = crate::storage::Store::memory()?;
    let mut fetch = store.fetch();
    let field = Term::Leaf(CellId::fixture("D.field"));
    let columns = [StoredColumn {
        name: "F".into(),
        physical: "F".into(),
        term: field.clone(),
    }];
    let mut names = |id: &CellId| Ok(format!("D.{id}"));
    let mut deriver = Deriver {
        columns: &columns,
        fetch: &mut fetch,
        names: &mut names,
    };
    let stored = deriver.unfold()?;
    let absent = DeterminedValues(vec![]);
    let null = null();
    let number = Type::builtin(BuiltinKind::Number);
    let nullable = number.union(&null)?;
    for declared in [&null, &nullable] {
        let recipes = deriver.derive_on_part("D.field", &field, declared, &null, &stored)??;
        assert!(matches!(recipes.as_slice(), [(Recipe::Column { column }, _)] if column == "F"));
    }
    assert!(deriver
        .derive_all("D.field", &field, &null, &absent)?
        .is_err());
    let recipes = deriver.derive_on_part("D.field", &field, &nullable, &null, &absent)??;
    assert!(matches!(recipes.as_slice(), [(Recipe::Constant { dtype }, _)] if dtype == &null));

    // Both parts have the same resulting product. Only narrowing the
    // second role can account for its missing column.
    let pair = Term::Tuple(vec![
        ("1".into(), Arc::new(field)),
        ("2".into(), Arc::new(Term::Leaf(CellId::fixture("D.other")))),
    ]);
    let part = number.product(&null);
    for (declared, complete) in [
        (number.product(&nullable), true),
        (nullable.product(&null), false),
    ] {
        let recipes = deriver.derive_on_part("D.pair", &pair, &declared, &part, &stored)?;
        assert_eq!(recipes.is_ok(), complete, "{recipes:?}");
    }
    Ok(())
}

#[test]
fn every_proven_key_survives_a_direct_read_and_a_non_unique_column() -> Result<()> {
    use crate::semantic_plan::{
        identity::{MetricDeclKey, NominalDeclKey},
        values::{Completed, MetricPlan, MetricType, Source, StaticType},
        Expr,
    };
    let store = crate::storage::Store::memory()?;
    let domain = Type::Base(BaseIdentity::Declared(NominalDeclKey {
        namespace: "shop".into(),
        name: "User".into(),
    }));
    let population = store.save_cell(
        CellFormula {
            operation: Operation::fixture("User".into(), Datum::Null),
            inputs: vec![],
        },
        Completed::new(
            Value::Set {
                plan: crate::semantic_plan::values::SetPlan::Static(domain.clone()),
                source: None,
            },
            StaticType::Set(domain.clone()),
        )?,
    )?;
    let leaf = |name: &str| {
        store.save_cell(
            CellFormula {
                operation: Operation::fixture(name.into(), Datum::Null),
                inputs: vec![],
            },
            Completed::new(Value::Error("test leaf".into()), StaticType::Error)?,
        )
    };
    let target = Term::Leaf(leaf("Deal.buyer")?);
    let mut columns = vec![StoredColumn {
        name: "BUYER".into(),
        physical: "BUYER".into(),
        term: target.clone(),
    }];
    let mut expected = Vec::new();
    for (name, unique) in [("region", false), ("alternate", true), ("id", true)] {
        // A property is a complete cell whose population cell is saved first.
        let formula = CellFormula {
            operation: Operation::SourceField {
                key: MetricDeclKey {
                    namespace: "shop".into(),
                    name: name.into(),
                    domain: population,
                },
                unique,
                fixture_identity: false,
            },
            inputs: vec![],
        };
        let source = Source::Nominal {
            domain: domain.clone(),
        };
        let metric = MetricPlan {
            shape: crate::model::MetricShape::Scalar,
            expression: Expr::Node(Box::new(crate::formula::Expression {
                meta: crate::formula::Metadata::default(),
                kind: crate::formula::ExpressionKind::Field {
                    plan: source.clone(),
                    name: name.into(),
                },
            })),
            source,
            properties: crate::metric_properties::Properties { nullable: false },
            unique,
        };
        let dtype = MetricType {
            domain: domain.clone(),
            result: Type::builtin(BuiltinKind::String),
        };
        let selected = store.save_cell(
            formula,
            Completed::new(Value::Metric(metric), StaticType::Metric(dtype))?,
        )?;
        columns.push(StoredColumn {
            name: name.into(),
            physical: name.into(),
            term: Term::Apply {
                function: Arc::new(Term::Leaf(selected)),
                selected,
                domain: Some(population),
                receiver: Arc::new(target.clone()),
            },
        });
        if unique {
            expected.push(selected);
        }
    }
    let mut fetch = store.fetch();
    for start in [0, 1] {
        let mut names = |id: &CellId| Ok(format!("User.{id}"));
        let mut deriver = Deriver {
            columns: &columns[start..],
            fetch: &mut fetch,
            names: &mut names,
        };
        let values = deriver.unfold()?;
        let choices = deriver.derive_all("Deal.buyer", &target, &domain, &values)??;
        assert_eq!(choices.len(), expected.len() + usize::from(start == 0));
        let keys = choices
            .into_iter()
            .filter_map(|(recipe, _)| match recipe {
                Recipe::Reference { key, .. } => Some(key),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(keys, expected);
    }

    // Two independently stored reference roles yield one product, not
    // four whole-tuple recipes or one pair fixed by the column order.
    let pair = Arc::new(Term::Leaf(leaf("Deal.parties")?));
    let mut stored = Vec::new();
    for role in ["1", "2"] {
        let projection = Arc::new(Term::Project {
            parent: Arc::clone(&pair),
            role: role.into(),
        });
        for column in &columns[1..] {
            let mut term = column.term.clone();
            let Term::Apply { receiver, .. } = &mut term else {
                unreachable!()
            };
            *receiver = Arc::clone(&projection);
            let name = format!("{}_{}", column.name, role);
            stored.push(StoredColumn {
                name: name.clone(),
                physical: name,
                term,
            });
        }
    }
    let mut names = |id: &CellId| Ok(format!("User.{id}"));
    let mut deriver = Deriver {
        columns: &stored,
        fetch: &mut fetch,
        names: &mut names,
    };
    let values = deriver.unfold()?;
    let solutions =
        deriver.derive_all("Deal.parties", &pair, &domain.product(&domain), &values)??;
    let [(Recipe::Tuple { roles, .. }, _)] = solutions.as_slice() else {
        panic!("one tuple with independent role choices expected");
    };
    assert_eq!(roles.len(), 2);
    for (_, recipe) in roles {
        assert!(matches!(recipe, Recipe::Choice { .. }));
        let mut keys = Vec::new();
        recipe.keys(&mut keys);
        assert_eq!(keys, expected);
    }
    Ok(())
}

#[test]
fn choice_keeps_distinct_implementations_in_recipe_order() -> Result<()> {
    let a = CellId::fixture("a");
    let b = CellId::fixture("b");
    let cell = CellId::fixture("choice");
    assert_eq!(implementation_choice([a, a], |_| unreachable!())?, a);
    let result = implementation_choice([b, a, b], |formula| {
        assert!(matches!(formula.operation, Operation::ImplementationChoice));
        assert_eq!(cells(&formula), vec![b, a]);
        Ok(cell)
    })?;
    assert_eq!(result, cell);
    Ok(())
}

#[test]
fn recovery_term_shares_each_immutable_graph_input() {
    use crate::semantic_plan::values::{Completed, StaticType};

    let leaf = CellFormula {
        operation: Operation::Literal(Datum::Null),
        inputs: vec![],
    };
    let store = crate::storage::Store::memory().unwrap();
    let value = Completed::new(Value::Error("test cell".into()), StaticType::Error).unwrap();
    let save = |formula: CellFormula| store.save_cell(formula, value.clone()).unwrap();
    let mut root = save(leaf);
    let mut cells = vec![root];
    for _ in 0..12 {
        let pair = CellFormula {
            operation: Operation::Product {
                named: true,
                fields: ["left", "right"]
                    .map(|name| Component {
                        name: Some(name.into()),
                        value: Argument::Input(0),
                    })
                    .into(),
            },
            inputs: vec![CellInput::Cell(root)],
        };
        root = save(pair);
        cells.push(root);
    }
    let entry = store.require_cell(&root).unwrap();
    crate::interrupt::cancel_after(0, || {
        assert!(crate::semantic_plan::subject::prepare(&root, &entry, &mut store.fetch()).is_err());
        assert!(entry.subject.get().is_none());
        assert!(crate::invertibility::prepare(&root, &entry, &mut store.fetch()).is_err());
        assert!(entry.inverse.get().is_none());
    });
    let output = term(&root, &mut store.fetch()).unwrap();
    let saved = Arc::clone(entry.subject.get().unwrap());
    crate::semantic_plan::subject::prepare(&root, &entry, &mut store.fetch()).unwrap();
    assert!(Arc::ptr_eq(&saved, entry.subject.get().unwrap()));
    assert_eq!(output, *saved);
    let Term::Tuple(parts) = output else {
        panic!("expected a tuple");
    };
    assert!(Arc::ptr_eq(&parts[0].1, &parts[1].1));
    for cell in cells {
        assert!(store.require_cell(&cell).unwrap().subject.get().is_some());
    }
}

/// The same rule supplies the explicit inverse for derivation and for an
/// independent data check. The logical DAG contains only the forward value.
pub(crate) fn explicit(subject: &Term, fetch: &mut Fetch) -> Result<Option<ExplicitInverse>> {
    let Term::Annotated { cell, .. } = subject else {
        return Ok(None);
    };
    Ok(match inverse_step(fetch.cell(cell)?.as_ref(), fetch)? {
        InverseStep::Explicit(inverse) => Some(inverse),
        _ => None,
    })
}

/// How a derived field is computed from stored columns.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Recipe {
    /// Rule 1: the column stores the same formula.
    Column { column: String },
    /// Rule 2: a tuple built from its roles.
    Tuple {
        roles: Vec<(String, Recipe)>,
        presence: Option<Presence>,
    },
    /// Rule 2: a role of a derived tuple.
    Project { parent: Arc<Recipe>, role: String },
    /// Decode the declared Known identity. Enumeration of primary evidence
    /// is separate from reconstructing a reference on an existing row.
    Witness { value: Arc<Recipe>, key: CellId },
    /// Rule 4: `key⁻¹(value)`.
    Reference {
        value: Arc<Recipe>,
        key: CellId,
        /// The declared subset the reference points to when the key is
        /// declared on a wider base: the key is restricted to it (rule 3),
        /// so its inverse checks membership.
        #[serde(default)]
        restrict: Option<Type>,
    },
    /// Rule 4 over a union of bases: the branch discriminators select the
    /// inverse of each branch key.
    Branches {
        value: Arc<Recipe>,
        branches: Vec<Branch>,
    },
    /// Rule 5: the input of an arithmetic step with a literal.
    Arithmetic { value: Arc<Recipe>, undo: Undo },
    /// The input of a formula with an explicit `:with_inverse`.
    Inverse {
        value: Arc<Recipe>,
        inverse: ExplicitInverse,
    },
    /// Rule 6: a branch condition of a `case` with distinct literals:
    /// `value = literal`.
    Branch { value: Arc<Recipe>, literal: Datum },
    /// Rule 7: a metric equal to a literal by the filter of the part.
    Constant { dtype: Type },
    /// Independent implementations of a single role, before checking its
    /// lookups. Each role contributes one input to the enclosing tuple.
    Choice { alternatives: Vec<Recipe> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Branch {
    /// A boolean recipe of `ref:is(Base)`; `None` for the remaining branch.
    pub discriminator: Option<Recipe>,
    pub key: CellId,
    /// The discriminator plus the primary key itself prove this arm.
    #[serde(default)]
    pub witnessed: bool,
}

/// How a nullable tuple distinguishes an absent tuple.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Presence {
    /// A stored `tuple:is_not(nil)` column, or `tuple:is(nil)` if `absent`.
    Flag { column: String, absent: bool },
    /// Every required projection is present on a non-null parent. Guard
    /// them together so the reconstructed product retains all role types.
    Components { required: Vec<bool> },
}

impl Recipe {
    pub(crate) fn rule(&self) -> &'static str {
        match self {
            Recipe::Column { .. } => "direct read",
            Recipe::Tuple { .. } | Recipe::Project { .. } => "tuple",
            Recipe::Witness { .. } | Recipe::Reference { .. } | Recipe::Branches { .. } => "reference",
            Recipe::Arithmetic { .. } => "arithmetic",
            Recipe::Inverse { .. } => "with_inverse",
            Recipe::Branch { .. } => "branch",
            Recipe::Constant { .. } => "part filter",
            Recipe::Choice { .. } => "choice",
        }
    }

    /// Stored columns the recipe reads, in reading order.
    pub(crate) fn columns(&self, out: &mut Vec<String>) {
        match self {
            Recipe::Column { column } => {
                if !out.contains(column) {
                    out.push(column.clone());
                }
            }
            Recipe::Constant { .. } => {}
            Recipe::Choice { alternatives } => {
                for option in alternatives {
                    option.columns(out);
                }
            }
            Recipe::Witness { value, .. }
            | Recipe::Reference { value, .. }
            | Recipe::Arithmetic { value, .. }
            | Recipe::Inverse { value, .. }
            | Recipe::Branch { value, .. } => value.columns(out),
            Recipe::Branches { value, branches } => {
                value.columns(out);
                for branch in branches {
                    if let Some(discriminator) = &branch.discriminator {
                        discriminator.columns(out);
                    }
                }
            }
            Recipe::Tuple { roles, presence } => {
                for (_, role) in roles {
                    role.columns(out);
                }
                if let Some(Presence::Flag { column, .. }) = presence {
                    if !out.contains(column) {
                        out.push(column.clone());
                    }
                }
            }
            Recipe::Project { parent, .. } => parent.columns(out),
        }
    }

    /// Potential inverse lookup keys, across all variants of every role.
    pub(crate) fn keys(&self, out: &mut Vec<CellId>) {
        match self {
            Recipe::Column { .. } | Recipe::Constant { .. } => {}
            Recipe::Choice { alternatives } => {
                for option in alternatives {
                    option.keys(out);
                }
            }
            Recipe::Witness { value, .. } => value.keys(out),
            Recipe::Reference { value, key, .. } => {
                value.keys(out);
                out.push(*key);
            }
            Recipe::Branches { value, branches } => {
                value.keys(out);
                for branch in branches {
                    if let Some(discriminator) = &branch.discriminator {
                        discriminator.keys(out);
                    }
                    if !branch.witnessed {
                        out.push(branch.key);
                    }
                }
            }
            Recipe::Arithmetic { value, .. }
            | Recipe::Inverse { value, .. }
            | Recipe::Branch { value, .. } => value.keys(out),
            Recipe::Tuple { roles, .. } => roles.iter().for_each(|(_, role)| role.keys(out)),
            Recipe::Project { parent, .. } => parent.keys(out),
        }
    }
}

/// The non-null facts returned by this reference metric. Static result
/// types do not prove membership in a filtered population.
pub(crate) fn reference_type(
    value: &crate::semantic_plan::values::StaticType,
) -> Result<Option<Type>> {
    let crate::semantic_plan::values::StaticType::Metric(metric) = value else {
        return Ok(None);
    };
    Ok(Some(metric.result.without_null(&null())?))
}

/// A selected suffix can start on every fact of `receiver`. This does
/// not widen the receiver: recovering it still enforces its own membership.
pub(crate) struct ApplicablePath {
    pub receiver: Domain,
    pub declaration: Domain,
}

impl ApplicablePath {
    fn prove(receiver: Domain, declaration: Domain) -> Result<Option<Self>> {
        Ok(declaration.covers(&receiver)?.then_some(Self {
            receiver,
            declaration,
        }))
    }

    /// Reading on the declaration population alone proves membership
    /// only when it enumerates precisely the recovered facts.
    pub(crate) fn membership(&self) -> Result<Option<(CellId, String)>> {
        self.membership_on(&self.declaration)
    }

    fn membership_on(&self, population: &Domain) -> Result<Option<(CellId, String)>> {
        let facts = self.receiver.key()?;
        if facts == population.key()? && self.receiver.upper() == population.upper() {
            return Ok(None);
        }
        Ok(Some((facts, self.receiver.upper().presentation()?)))
    }

    /// A single independent row must supply both the inverse key and the
    /// selected suffix. Use the narrower covered population for that read.
    /// Never discard an inverse restriction that the receiver does not prove.
    fn lookup_domain<'a>(
        &'a self,
        key: &'a Domain,
        restrict: Option<&Type>,
    ) -> Result<Option<&'a Domain>> {
        if let Some(base) = restrict {
            if base != self.receiver.upper() {
                return Ok(None);
            }
        }
        if key.covers(&self.declaration)? {
            return Ok(Some(&self.declaration));
        }
        if self.declaration.covers(key)? && key.covers(&self.receiver)? {
            return Ok(Some(key));
        }
        Ok(None)
    }
}

/// A cut in a selected application chain. The first declaration in
/// `path` applies to the recovered receiver, the last yields the goal.
pub(crate) struct ApplicationPath {
    pub receiver: CellId,
    chain: Arc<[CellId]>,
    start: usize,
}

impl ApplicationPath {
    pub(crate) fn path(&self) -> &[CellId] {
        &self.chain[self.start..]
    }

    /// Only the first declaration changes receiver at this cut. The
    /// remaining applications retain their selected cells and guards.
    pub(crate) fn applicability(&self, fetch: &mut Fetch) -> Result<Option<ApplicablePath>> {
        let Some(facts) = reference_type(&fetch.cell(&self.receiver)?.result.r#type)? else {
            return Ok(None);
        };
        let Some(declaration) = Domain::metric_cell(&self.path()[0], fetch)? else {
            return Ok(None);
        };
        ApplicablePath::prove(Domain::typed(facts), declaration)
    }
}

#[test]
fn suffix_coverage_preserves_the_non_null_receiver_and_its_membership() -> Result<()> {
    use crate::semantic_plan::{
        identity::NominalDeclKey,
        values::{MetricType, StaticType},
    };
    let key = |name: &str| NominalDeclKey {
        namespace: "shop".into(),
        name: name.into(),
    };
    let user = Type::Base(BaseIdentity::Declared(key("User")));
    let vip = Type::subset(key("Vip"), user.clone());
    let buyer = StaticType::Metric(MetricType {
        domain: Type::Base(BaseIdentity::Declared(key("Deal"))),
        result: vip.union(&null())?,
    });
    let facts = Domain::typed(reference_type(&buyer)?.unwrap());
    let base = Domain::typed(user.clone());
    let subset = Domain::typed(vip.clone());
    let proof = ApplicablePath::prove(facts, base.clone())?.unwrap();
    let (membership, name) = proof.membership()?.unwrap();
    assert_eq!(membership, subset.key()?);
    assert!(name.contains("Vip"));
    let on_users = proof.lookup_domain(&base, Some(&vip))?.unwrap();
    assert_eq!(on_users.key()?, base.key()?);
    assert_eq!(proof.membership_on(on_users)?, proof.membership()?);
    let on_vips = proof.lookup_domain(&subset, None)?.unwrap();
    assert_eq!(on_vips.key()?, subset.key()?);
    assert_eq!(proof.membership_on(on_vips)?, None);
    assert!(proof.lookup_domain(&base, Some(&user))?.is_none());
    assert!(ApplicablePath::prove(base.clone(), subset.clone())?.is_none());
    let wide = ApplicablePath::prove(base.clone(), base)?.unwrap();
    assert!(wide.lookup_domain(&subset, None)?.is_none());
    assert_eq!(wide.membership()?, None);
    Ok(())
}

/// Compose the remaining declarations on the recovered fact in the
/// consumer's cell overlay, preserving the original metric selection.
pub(crate) fn application_cell(
    path: &[CellId],
    mut put: impl FnMut(CellFormula) -> Result<CellId>,
) -> Result<CellId> {
    let (&first, rest) = path
        .split_first()
        .ok_or_else(|| crate::CoreError::Internal("missing selected metric".into()))?;
    rest.iter().try_fold(first, |receiver, &metric| {
        put(CellFormula::application(receiver, metric))
    })
}

/// Each possible receiver, from the shortest suffix to the longest.
/// Only peel aliases preserving the exact subject. A set restriction or
/// guarded declaration must stay on the original side of the cut.
pub(crate) fn application_paths(
    mut cell: CellId,
    fetch: &mut Fetch,
) -> Result<impl DoubleEndedIterator<Item = ApplicationPath> + ExactSizeIterator + 'static> {
    use crate::semantic_plan::application::direct_set_metric;
    let mut receivers = Vec::new();
    let mut chain = Vec::new();
    loop {
        crate::interrupt::check()?;
        let (formula, value) = fetch.read(&cell)?;
        let body = match &formula.operation {
            Operation::NamedValue { .. } | Operation::Refine(_) => cells(&formula).first().copied(),
            Operation::Member(member) if member.projection || member.condition.is_some() => break,
            _ => direct_set_metric(&value.value, fetch)?,
        };
        if let Some(body) = body {
            if term(&body, fetch)? != term(&cell, fetch)? {
                break;
            }
            cell = body;
            continue;
        }
        if !matches!(formula.operation, Operation::Member(_)) {
            break;
        }
        let Some((receiver, selected)) = member_inputs(&formula, fetch)? else {
            break;
        };
        if !matches!(fetch.read(&receiver)?.1.value, Value::Metric(_)) {
            break;
        }
        receivers.push(receiver);
        chain.push(selected);
        cell = receiver;
    }
    chain.reverse();
    let chain: Arc<[CellId]> = chain.into();
    Ok(receivers
        .into_iter()
        .enumerate()
        .map(move |(index, receiver)| ApplicationPath {
            receiver,
            start: chain.len() - index - 1,
            chain: Arc::clone(&chain),
        }))
}

/// The scalar continuation of a recovered fact. Each frame carries the
/// actual probe over its source row, the inverse metric, and the remaining
/// selected declarations (in application order). No names are re-resolved.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ReferenceDemand {
    pub probe: CellId,
    pub key: CellId,
    pub domain: CellId,
    /// Additional population and its name for independent evidence.
    pub membership: Option<(CellId, String)>,
    pub path: Vec<CellId>,
}

/// Construction hooks of implementation cells over the read of a table.
pub(crate) trait Build {
    /// Completes a formula into a cell.
    fn complete(&mut self, formula: CellFormula) -> Result<CellId>;
    /// The value of a stored column of the read.
    fn column(&mut self, column: &str) -> Result<CellId>;
    /// A literal cell (`null` included).
    fn literal(&mut self, value: &Datum) -> Result<CellId>;
    /// The read population: the receiver of a built `case`.
    fn read(&self) -> CellId;
    /// `key` restricted to the declared subset `base` (rule 3).
    fn restrict(&mut self, key: CellId, base: &Type) -> Result<CellId>;

    /// Row conditions and single-table proofs must never leave the read.
    fn follows_references(&self) -> bool {
        false
    }
    /// May this failure eliminate just one candidate? Strict by default.
    fn rejects_probe(&self, _error: &crate::CoreError) -> bool {
        false
    }

    fn linked(
        &mut self,
        direct: Option<CellId>,
        _demands: Vec<ReferenceDemand>,
    ) -> Result<Option<CellId>> {
        Ok(direct)
    }
}

/// Keep a choice only where distinct implementations actually meet.
/// Stable input order preserves the recipe order for consumers.
pub(crate) fn implementation_choice(
    cells: impl IntoIterator<Item = CellId>,
    mut complete: impl FnMut(CellFormula) -> Result<CellId>,
) -> Result<CellId> {
    let mut cells = cells.into_iter();
    let first = cells
        .next()
        .ok_or_else(|| crate::CoreError::Internal("empty implementation choice".into()))?;
    let Some(second) = cells.find(|&cell| cell != first) else {
        return Ok(first);
    };
    let mut seen = std::collections::HashSet::from([first, second]);
    let mut inputs = vec![CellInput::Cell(first), CellInput::Cell(second)];
    for cell in cells {
        if seen.insert(cell) {
            inputs.push(CellInput::Cell(cell));
        }
    }
    complete(CellFormula {
        operation: Operation::ImplementationChoice,
        inputs,
    })
}

/// The implementation cell of a recipe over the read of its table.
pub(crate) fn implementation(
    recipe: &Recipe,
    build: &mut dyn Build,
    fetch: &mut Fetch,
) -> Result<CellId> {
    let call = |build: &mut dyn Build, method, arguments, inputs: Vec<CellId>| {
        build.complete(CellFormula {
            operation: Operation::Call { method, arguments },
            inputs: inputs.into_iter().map(CellInput::Cell).collect(),
        })
    };
    let inverse = |build: &mut dyn Build, key: CellId, value: CellId| {
        call(
            build,
            Method::Inverse,
            vec![Argument::Input(1)],
            vec![key, value],
        )
    };
    Ok(match recipe {
        Recipe::Column { column } => build.column(column)?,
        Recipe::Choice { alternatives } => {
            let options = alternatives
                .iter()
                .map(|option| implementation(option, build, fetch))
                .collect::<Result<Vec<_>>>()?;
            implementation_choice(options, |formula| build.complete(formula))?
        }
        Recipe::Constant { dtype } => {
            // A literal lifted onto the read population with its original carrier.
            let value = if dtype.is_unit_carrier() {
                build.complete(CellFormula {
                    operation: Operation::Unit,
                    inputs: vec![],
                })?
            } else {
                let Some(value) = recovery_literal(dtype) else {
                    return Err("constant recipe requires a singleton type".into());
                };
                let declared = build.complete(CellFormula {
                    operation: Operation::Set(
                        crate::storage::cell_operation::SetRecipe::Structural(dtype.clone()),
                    ),
                    inputs: vec![],
                })?;
                build.complete(CellFormula {
                    operation: Operation::TypedLiteral {
                        value: value.clone(),
                        singleton: true,
                        duration: false,
                    },
                    inputs: vec![CellInput::Cell(declared)],
                })?
            };
            let read = build.read();
            build.complete(CellFormula {
                operation: Operation::Case,
                inputs: vec![CellInput::Cell(read), CellInput::Cell(value)],
            })?
        }
        Recipe::Witness { value, key } => {
            let raw = implementation(value, build, fetch)?;
            build.complete(CellFormula {
                operation: Operation::KnownReference,
                inputs: vec![CellInput::Cell(raw), CellInput::Cell(*key)],
            })?
        }
        Recipe::Reference {
            value,
            key,
            restrict,
        } => {
            let value = implementation(value, build, fetch)?;
            let key = match restrict {
                Some(base) => build.restrict(*key, base)?,
                None => *key,
            };
            inverse(build, key, value)?
        }
        Recipe::Arithmetic { value, undo } => {
            let value = implementation(value, build, fetch)?;
            match undo {
                Undo::Negate => build.complete(CellFormula {
                    operation: Operation::Unary(Operator::Subtract),
                    inputs: vec![CellInput::Cell(value)],
                })?,
                Undo::Binary {
                    operator,
                    operands,
                    integer,
                } => {
                    let input = build.complete(CellFormula {
                        operation: Operation::Binary {
                            operator: *operator,
                            operands: operands.clone(),
                        },
                        inputs: vec![CellInput::Cell(value)],
                    })?;
                    if !integer {
                        return Ok(input);
                    }
                    // An `Integer` input keeps its type: a value whose
                    // inverse is not integral lies outside the image and
                    // gives null (rule 5).
                    let floor = call(build, Method::Floor, vec![], vec![input])?;
                    let integral = call(
                        build,
                        Method::Eq,
                        vec![Argument::Input(1)],
                        vec![input, floor],
                    )?;
                    let null = build.literal(&Datum::Null)?;
                    let read = build.read();
                    build.complete(CellFormula {
                        operation: Operation::Case,
                        inputs: [read, integral, floor, null]
                            .into_iter()
                            .map(CellInput::Cell)
                            .collect(),
                    })?
                }
            }
        }
        Recipe::Inverse { value, inverse } => {
            let value = implementation(value, build, fetch)?;
            substitute(&inverse.body, &inverse.parameter, value, build, fetch)?
        }
        Recipe::Branch { value, literal } => {
            let value = implementation(value, build, fetch)?;
            call(
                build,
                Method::Eq,
                vec![Argument::Scalar(literal.clone())],
                vec![value],
            )?
        }
        Recipe::Project { parent, role } => {
            let parent = implementation(parent, build, fetch)?;
            build.complete(CellFormula {
                operation: Operation::Member(Member {
                    name: Some(role.clone()),
                    projection: true,
                    ..Default::default()
                }),
                inputs: vec![CellInput::Cell(parent)],
            })?
        }
        Recipe::Tuple { roles, presence } => {
            let named = roles.first().is_none_or(|(name, _)| name != "1");
            let mut inputs = Vec::new();
            let mut fields = Vec::new();
            let mut witnesses = Vec::new();
            for (index, (name, role)) in roles.iter().enumerate() {
                let cell = implementation(role, build, fetch)?;
                if matches!(presence, Some(Presence::Components { required }) if required[index]) {
                    witnesses.push(cell);
                }
                inputs.push(CellInput::Cell(cell));
                fields.push(Component {
                    name: named.then(|| name.clone()),
                    value: Argument::Input(index),
                });
            }
            let tuple = build.complete(CellFormula {
                operation: Operation::Product { named, fields },
                inputs,
            })?;
            let condition = match presence {
                None => return Ok(tuple),
                Some(Presence::Flag { column, absent }) => {
                    let flag = build.column(column)?;
                    call(
                        build,
                        Method::Is,
                        vec![Argument::Scalar(Datum::Boolean(!absent))],
                        vec![flag],
                    )?
                }
                Some(Presence::Components { .. }) => {
                    let mut condition = None;
                    for component in witnesses {
                        let present = call(
                            build,
                            Method::IsNot,
                            vec![Argument::Scalar(Datum::Null)],
                            vec![component],
                        )?;
                        condition = Some(match condition {
                            None => present,
                            Some(previous) => call(
                                build,
                                Method::And,
                                vec![Argument::Input(1)],
                                vec![previous, present],
                            )?,
                        });
                    }
                    condition.ok_or("tuple presence role is not derived")?
                }
            };
            let null = build.literal(&Datum::Null)?;
            let read = build.read();
            build.complete(CellFormula {
                operation: Operation::Case,
                inputs: [read, condition, tuple, null]
                    .into_iter()
                    .map(CellInput::Cell)
                    .collect(),
            })?
        }
        Recipe::Branches { value, branches } => {
            let value = implementation(value, build, fetch)?;
            let mut inputs = vec![CellInput::Cell(build.read())];
            let mut remaining = None;
            let mut fallback = None;
            let selected_inverse = |build: &mut dyn Build, key, guard, witnessed| {
                if witnessed {
                    return build.complete(CellFormula {
                        operation: Operation::KnownReference,
                        inputs: vec![CellInput::Cell(value), CellInput::Cell(key)],
                    });
                }
                build.complete(CellFormula {
                    operation: Operation::DiscriminatedInverse,
                    inputs: [key, value, guard]
                        .into_iter()
                        .map(CellInput::Cell)
                        .collect(),
                })
            };
            let and = |build: &mut dyn Build, earlier, condition| match earlier {
                Some(earlier) => call(
                    build,
                    Method::And,
                    vec![Argument::Input(1)],
                    vec![earlier, condition],
                ),
                None => Ok(condition),
            };
            for branch in branches {
                let Some(discriminator) = &branch.discriminator else {
                    fallback = Some((branch.key, branch.witnessed));
                    continue;
                };
                let flag = implementation(discriminator, build, fetch)?;
                let condition = call(
                    build,
                    Method::Is,
                    vec![Argument::Scalar(Datum::Boolean(true))],
                    vec![flag],
                )?;
                let guard = and(build, remaining, condition)?;
                let found = selected_inverse(build, branch.key, guard, branch.witnessed)?;
                inputs.extend([CellInput::Cell(condition), CellInput::Cell(found)]);
                let skipped = call(build, Method::Not, vec![], vec![condition])?;
                remaining = Some(and(build, remaining, skipped)?);
            }
            let default = match (fallback, remaining) {
                (Some((key, witnessed)), Some(guard)) => selected_inverse(build, key, guard, witnessed)?,
                (Some((key, _)), None) => inverse(build, key, value)?,
                (None, _) => build.literal(&Datum::Null)?,
            };
            inputs.push(CellInput::Cell(default));
            build.complete(CellFormula {
                operation: Operation::Case,
                inputs,
            })?
        }
    })
}

/// `body` with the inverse parameter replaced by `value`: the explicit
/// inverse applied to a stored value. The body consists of value operations
/// and literals around the parameter.
fn substitute(
    cell: &CellId,
    parameter: &CellId,
    value: CellId,
    build: &mut dyn Build,
    fetch: &mut Fetch,
) -> Result<CellId> {
    if cell == parameter {
        return Ok(value);
    }
    let (formula, _) = fetch.read(cell)?;
    if !matches!(
        formula.operation,
        Operation::Binary { .. } | Operation::Unary(_) | Operation::Call { .. }
    ) {
        return Ok(*cell);
    }
    let mut changed = false;
    let mut inputs = Vec::new();
    for input in &formula.inputs {
        inputs.push(match input {
            CellInput::Cell(input) => {
                let replaced = substitute(input, parameter, value, build, fetch)?;
                changed |= replaced != *input;
                CellInput::Cell(replaced)
            }
            other => other.clone(),
        });
    }
    if !changed {
        return Ok(*cell);
    }
    build.complete(CellFormula {
        operation: formula.operation,
        inputs,
    })
}

/// A stored column of the selected source.
pub(crate) struct StoredColumn {
    /// The column's name in the representation view (the read's field).
    pub name: String,
    /// The physical column name.
    pub physical: String,
    pub term: Term,
}

/// Derivation over the stored columns of one selected source.
pub(crate) struct Deriver<'a, 'f> {
    pub columns: &'a [StoredColumn],
    pub fetch: &'a mut Fetch<'f>,
    /// Rendered names for diagnostics and explanations.
    pub names: &'a mut dyn FnMut(&CellId) -> Result<String>,
}

/// A derived recipe with its premises, or the missing premise.
type Solution = (Recipe, Vec<String>);
pub(crate) type Derivation = std::result::Result<Solution, String>;
type Derivations = std::result::Result<Vec<Solution>, String>;

/// A value determined by a stored column (rules 5, 6 and explicit
/// inverses applied transitively).
#[derive(Clone)]
struct Unfolded {
    term: Term,
    recipe: Arc<Recipe>,
    premises: Vec<String>,
    /// The index of the stored column it is computed from.
    root: usize,
}

enum ReferenceKey {
    Single(CellId),
    Branches(Vec<(CellId, CellId)>),
}

pub(crate) struct DeterminedValues(Vec<Unfolded>);

impl DeterminedValues {
    /// Restrict substitution *after* unfolding. An independently recovered
    /// operand is evidence for a predicate, a stored result of it is not.
    pub(crate) fn retain_fields(&mut self, fields: &std::collections::BTreeSet<CellId>) {
        self.0
            .retain(|value| matches!(&value.term, Term::Leaf(field) if fields.contains(field)));
    }
}

/// The bound on values unfolded from the stored columns of one table.
const UNFOLD_LIMIT: usize = 256;

fn null() -> Type {
    Type::builtin(BuiltinKind::Null)
}

/// Rule 7 uses exact singletons only. Null is itself a built-in type,
/// unlike the singleton of a non-null literal.
fn recovery_literal(dtype: &Type) -> Option<&Datum> {
    match dtype.logical_node() {
        Some(crate::sets::Node::Literal { value, .. }) => Some(value),
        _ if *dtype == null() => Some(&Datum::Null),
        _ => None,
    }
}

fn literal_product(dtype: &Type) -> bool {
    match dtype.logical_node() {
        Some(crate::sets::Node::Product { fields }) => {
            fields.iter().all(|field| literal_product(&field.dtype))
        }
        _ => recovery_literal(dtype).is_some_and(|literal| !literal.is_null()),
    }
}

fn inverse_probe_type(key: &Type) -> Result<Type> {
    let absent = null();
    let present = key.without_null(&absent)?;
    if matches!(present.logical_node(), Some(crate::sets::Node::Product { .. })) {
        return Ok(key.clone());
    }
    let Some(layout) = present.product_layout(&absent)? else { return Ok(key.clone()) };
    let mut fields = layout.to_vec();
    for field in &mut fields {
        let Some(role) = present.role_projection(&field.name, &absent)? else { return Ok(key.clone()) };
        field.dtype = role.dtype;
    }
    let probe = Type::product_from_roles(fields);
    if key.disjoint(&absent)? { Ok(probe) } else { probe.union(&absent) }
}

/// Declared nominal bases of a reference type, without Null.
pub(crate) fn bases(dtype: &Type) -> Result<Option<Vec<Type>>> {
    use crate::sets::Node;
    let null = null();
    let dtype = dtype.without_null(&null)?;
    let mut out = Vec::new();
    fn walk(dtype: &Type, out: &mut Vec<Type>) -> bool {
        match dtype.carrier() {
            Type::Base(BaseIdentity::Declared(_)) => {
                out.push(dtype.clone());
                true
            }
            Type::Set(node) => match node.as_ref() {
                Node::Union { parts } => parts.iter().all(|part| walk(part, out)),
                _ => false,
            },
            _ => false,
        }
    }
    Ok((!dtype.is_empty()? && walk(&dtype, &mut out)).then_some(out))
}

fn disjoint(sets: &[CellId], fetch: &mut Fetch) -> Result<bool> {
    use crate::semantic_plan::values::StaticType;
    let mut types = Vec::new();
    for set in sets {
        let StaticType::Set(dtype) = fetch.read(set)?.1.r#type else {
            return Ok(false);
        };
        types.push(dtype);
    }
    for (index, left) in types.iter().enumerate() {
        for right in &types[index + 1..] {
            if !left.disjoint(right)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Rule 6: the branches of a `case` whose values are pairwise distinct
/// non-null literals, whose default is `null` and whose conditions test one
/// value against pairwise disjoint sets. Its value then determines the
/// branch: each condition holds exactly where the case gives its literal.
pub(crate) fn case_branches(term: &Term, fetch: &mut Fetch) -> Result<Option<Vec<(Term, Datum)>>> {
    let Term::Case {
        branches, default, ..
    } = term
    else {
        return Ok(None);
    };
    let mut literals = Vec::new();
    let mut tested = None;
    let mut sets = Vec::new();
    for (condition, value) in branches {
        let (Term::Literal(literal, _), Term::Member { value: fact, set }) =
            (value.as_ref(), condition.as_ref())
        else {
            return Ok(None);
        };
        if literal.is_null() || literals.iter().any(|known| same_literal(known, literal)) {
            return Ok(None);
        }
        if *tested.get_or_insert(fact) != fact {
            return Ok(None);
        }
        literals.push(literal.clone());
        sets.push(*set);
    }
    // The default is one more branch: its literal must differ from theirs.
    let default_distinct = match default.as_ref() {
        Term::Literal(value, _) => {
            value.is_null() || !literals.iter().any(|known| same_literal(known, value))
        }
        _ => false,
    };
    if branches.is_empty() || !default_distinct || !disjoint(&sets, fetch)? {
        return Ok(None);
    }
    Ok(Some(
        branches
            .iter()
            .map(|(condition, _)| condition.as_ref().clone())
            .zip(literals)
            .collect(),
    ))
}

/// Rule 6, restricted to tests of the current fact against a complete
/// partition into declared roots. The caller has already recovered the
/// common local key. A CASE about a related fact supplies no tag here.
pub(crate) fn nominal_discriminator(
    formula: CellId,
    population: &Domain,
    roots: &[crate::semantic_plan::identity::NominalDeclKey],
    fetch: &mut Fetch,
) -> Result<Option<Vec<(BaseIdentity, Datum)>>> {
    let Some(branches) = case_branches(&term(&formula, fetch)?, fetch)? else {
        return Ok(None);
    };
    if branches.len() != roots.len() {
        return Ok(None);
    }
    let mut cases = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (condition, literal) in branches {
        let Term::Member { value, set } = condition else { return Ok(None) };
        let Term::Leaf(fact) = value.as_ref() else { return Ok(None) };
        let Some(subject) = Domain::dimension_cell(fact, fetch)? else { return Ok(None) };
        if !population.equivalent(&subject)? {
            return Ok(None);
        }
        let Some(domain) = Domain::dimension_cell(&set, fetch)? else { return Ok(None) };
        let Some(root) = domain.declared_root() else { return Ok(None) };
        if roots.binary_search(root).is_err() || !seen.insert(root.clone()) {
            return Ok(None);
        }
        cases.push((BaseIdentity::Declared(root.clone()), literal));
    }
    Ok(Some(cases))
}

/// `(value, set)` membership tests a stored column determines: a stored
/// `value:is(Set)`, or every branch of a rule-6 `case`.
pub(crate) fn discriminated(term: &Term, fetch: &mut Fetch) -> Result<Vec<(Term, CellId)>> {
    let conditions = match term {
        Term::Member { .. } => vec![term.clone()],
        Term::Case { .. } => match case_branches(term, fetch)? {
            Some(branches) => branches
                .into_iter()
                .map(|(condition, _)| condition)
                .collect(),
            None => vec![],
        },
        _ => vec![],
    };
    Ok(conditions
        .into_iter()
        .filter_map(|condition| match condition {
            Term::Member { value, set } => Some((value.as_ref().clone(), set)),
            _ => None,
        })
        .collect())
}

/// Literals compare by value (rules 6 and 7): `1` and `1.0` are equal.
pub(crate) fn same_literal(a: &Datum, b: &Datum) -> bool {
    match (a, b) {
        (Datum::Number(a), Datum::Number(b)) => a == b,
        (
            Datum::Integer(_) | Datum::Unsigned(_) | Datum::Number(_),
            Datum::Integer(_) | Datum::Unsigned(_) | Datum::Number(_),
        ) => a.numeric_order(b).is_some_and(|order| order.is_eq()),
        _ => a == b,
    }
}

/// A short name of an operation for diagnostics.
fn operation_name(formula: &CellFormula) -> String {
    match &formula.operation {
        Operation::Binary { operator, .. } => match operator {
            Operator::Add => "сложения",
            Operator::Subtract => "вычитания",
            Operator::Multiply => "умножения",
            Operator::Divide => "деления",
            Operator::Modulo => "остатка от деления",
            Operator::Concat => "конкатенации",
            Operator::And | Operator::Or | Operator::Not => "логической операции",
            _ => "сравнения",
        }
        .into(),
        Operation::Unary(Operator::Not) => "логической операции".into(),
        Operation::Unary(_) => "унарного минуса".into(),
        Operation::Call { method, .. } => method.name().into(),
        Operation::Case => "case".into(),
        Operation::Product { .. } => "кортежа".into(),
        _ => "этой операции".into(),
    }
}

impl Deriver<'_, '_> {
    fn proof(&mut self, cell: &CellId) -> Result<Option<Invertibility>> {
        invertibility(cell, self.fetch)
    }

    fn premises(&mut self, proof: &Invertibility) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for premise in &proof.premises {
            out.push(self.premise(premise)?);
        }
        Ok(out)
    }

    /// `Base.metric: inverse = true`, or `formula: with_inverse` for an
    /// explicit inverse.
    fn premise(&mut self, premise: &CellId) -> Result<String> {
        match inverse_step(self.fetch.cell(premise)?.as_ref(), self.fetch)? {
            InverseStep::Explicit(inverse) => {
                let forward = term(&inverse.forward, self.fetch)?;
                Ok(format!("{}: with_inverse", self.render(&forward)?))
            }
            InverseStep::Arithmetic(..) => {
                let step = term(premise, self.fetch)?;
                Ok(format!("{}: rule 5", self.render(&step)?))
            }
            InverseStep::None => Ok(format!("{}: inverse = true", (self.names)(premise)?)),
        }
    }

    /// Every value the stored columns determine, breadth first: a column
    /// first, then the inputs its invertible steps recover.
    pub(crate) fn unfold(&mut self) -> Result<DeterminedValues> {
        let mut out = self
            .columns
            .iter()
            .enumerate()
            .map(|(root, column)| Unfolded {
                term: column.term.clone(),
                recipe: Arc::new(Recipe::Column {
                    column: column.name.clone(),
                }),
                premises: vec![],
                root,
            })
            .collect::<Vec<_>>();
        let mut known = HashMap::<_, Vec<usize>>::new();
        for (index, value) in out.iter().enumerate() {
            known.entry(value.term.bucket()).or_default().push(index);
        }
        let mut next = 0;
        while next < out.len() && out.len() < UNFOLD_LIMIT {
            let item = out[next].clone();
            next += 1;
            for (term, recipe, premise) in self.steps(&item)? {
                let bucket = known.entry(term.bucket()).or_default();
                if bucket.iter().any(|&index| out[index].term == term) {
                    continue;
                }
                let mut premises = item.premises.clone();
                premises.extend(premise);
                bucket.push(out.len());
                out.push(Unfolded {
                    term,
                    recipe: Arc::new(recipe),
                    premises,
                    root: item.root,
                });
            }
        }
        Ok(DeterminedValues(out))
    }

    // A reference can carry a dynamic domain (an image, or a union
    // containing one). Its scalar carrier alone cannot prove membership.
    fn referenced_domain(&mut self, receiver: &Term) -> Result<Option<Domain>> {
        let Term::Leaf(field) = receiver else { return Ok(None) };
        Domain::field_target(field, self.fetch)
    }

    /// The values one invertible step recovers from a known value.
    #[allow(clippy::type_complexity)]
    fn steps(&mut self, item: &Unfolded) -> Result<Vec<(Term, Recipe, Option<String>)>> {
        let value = item.recipe.clone();
        Ok(match &item.term {
            // On the declared scalar image the projection is the key itself.
            // Reuse the slot locally. Reading an image metric still needs
            // its usual population guard on a non-contributing input.
            Term::Apply { selected, receiver, .. } => {
                let Some((_, image, path)) =
                    crate::semantic_plan::subject::image_projection(*selected, self.fetch)?
                else {
                    return Ok(vec![]);
                };
                if !path.is_empty() {
                    return Ok(vec![]);
                }
                let Some(domain) = self.referenced_domain(receiver)? else {
                    return Ok(vec![]);
                };
                if !image.equivalent(&domain)? {
                    return Ok(vec![]);
                }
                vec![(receiver.as_ref().clone(), value.as_ref().clone(), None)]
            }
            // Rule 5.
            Term::Other {
                cell,
                kind: OtherKind::Arithmetic { .. },
                ..
            } => match inverse_step(self.fetch.cell(cell)?.as_ref(), self.fetch)? {
                InverseStep::Arithmetic(input, undo) => {
                    let premise = format!("правило 5: {}", self.render(&item.term)?);
                    vec![(
                        term(&input, self.fetch)?,
                        Recipe::Arithmetic { value, undo },
                        Some(premise),
                    )]
                }
                _ => vec![],
            },
            Term::Annotated { value: forward, .. } => {
                let Some(inverse) = explicit(&item.term, self.fetch)? else {
                    return Ok(vec![]);
                };
                let premise = format!("{}: with_inverse", self.render(forward)?);
                vec![(
                    term(&inverse.input, self.fetch)?,
                    Recipe::Inverse { value, inverse },
                    Some(premise),
                )]
            }
            // Rule 6: pairwise distinct literals recover the branch.
            term @ Term::Case { .. } => match case_branches(term, self.fetch)? {
                Some(branches) => {
                    let premise = format!("правило 6: {}", self.render(term)?);
                    branches
                        .into_iter()
                        .map(|(condition, literal)| {
                            (
                                condition,
                                Recipe::Branch {
                                    value: value.clone(),
                                    literal,
                                },
                                Some(premise.clone()),
                            )
                        })
                        .collect()
                }
                None => vec![],
            },
            _ => vec![],
        })
    }

    /// Keep all key choices until the consumer knows its source constraints.
    pub(crate) fn derive_all(
        &mut self,
        subject: &str,
        target: &Term,
        dtype: &Type,
        values: &DeterminedValues,
    ) -> Result<Derivations> {
        self.derive_on_part(subject, target, dtype, dtype, values)
    }

    pub(crate) fn derive_on_part(
        &mut self,
        subject: &str,
        target: &Term,
        declared: &Type,
        dtype: &Type,
        values: &DeterminedValues,
    ) -> Result<Derivations> {
        self.derive_at(subject, target, declared, dtype, &values.0, 0)
    }

    fn derive_at(
        &mut self,
        subject: &str,
        target: &Term,
        declared: &Type,
        dtype: &Type,
        values: &[Unfolded],
        depth: usize,
    ) -> Result<Derivations> {
        if depth > 32 {
            return Ok(Err(format!(
                "{subject}: вывод слишком глубок; задайте :with_inverse"
            )));
        }
        // Rule 1 fixes the local read. It does not exclude other keys
        // for the same receiver, each with its own remote prerequisites.
        let direct = values.iter().find(|value| value.term == *target);
        // Rule 7: a narrowed Null can supply a missing column. A property
        // declared as Null has no such proof, and a stored Null still has
        // its own equation and physical dependencies.
        if (direct.is_none()
            && dtype.is_unit_carrier()
            && dtype.disjoint(&null())?
            && !dtype.is_empty()?)
            || recovery_literal(dtype).is_some_and(|literal| {
                !literal.is_null() || (declared != dtype && direct.is_none())
            })
        {
            return Ok(Ok(vec![(
                Recipe::Constant {
                    dtype: dtype.clone(),
                },
                vec![],
            )]));
        }
        if direct.is_none() {
            if let Some(derivation) = self.tuple(subject, target, declared, dtype, values, depth)? {
                return Ok(derivation.map(|solution| vec![solution]));
            }
        }
        let references = if matches!(dtype.carrier(), Type::Base(BaseIdentity::Builtin(_))) {
            None
        } else {
            self.references(subject, target, dtype, values, depth)?
        };
        if let Some(value) = direct {
            let mut solutions = vec![(value.recipe.as_ref().clone(), value.premises.clone())];
            if let Some(Ok(keys)) = references {
                solutions.extend(keys);
            }
            return Ok(Ok(solutions));
        }
        if let Some(keys) = references {
            return Ok(keys);
        }
        Ok(self
            .missing(subject, target, values)?
            .map(|solution| vec![solution]))
    }

    /// No rule: the column and the operation where invertibility stops.
    fn missing(&mut self, subject: &str, target: &Term, values: &[Unfolded]) -> Result<Derivation> {
        // The unfolding stopped at its bound: the property may be one of the
        // values left out.
        if values.len() >= UNFOLD_LIMIT {
            return Ok(Err(format!(
                "{subject}: колонки таблицы определяют больше {UNFOLD_LIMIT} значений, вывод остановлен на этом пределе; сократите формулы колонок или задайте :with_inverse"
            )));
        }
        let Some(blocked) = values
            .iter()
            .rev()
            .find(|value| value.term != *target && value.term.contains(target))
        else {
            return Ok(Err(format!(
                "{subject}: ни одна колонка выбранных таблиц не хранит это свойство; добавьте колонку с его формулой"
            )));
        };
        let column = &self.columns[blocked.root];
        let (physical, stored) = (column.physical.clone(), column.term.clone());
        let stored = self.render(&stored)?;
        let operation = match &blocked.term {
            Term::Other { cell, .. } | Term::Case { cell, .. } => {
                operation_name(&self.fetch.read(cell)?.0)
            }
            Term::Apply { selected, .. } => {
                let name = (self.names)(selected)?;
                metric_parts(&name).1.to_owned()
            }
            Term::Presence { .. } | Term::Member { .. } => "is".into(),
            Term::Project { .. } => "проекции".into(),
            Term::Tuple(_) => "кортежа".into(),
            Term::Annotated { .. }
            | Term::Restricted { .. }
            | Term::Leaf(_)
            | Term::Literal(..) => "этой операции".into(),
        };
        Ok(Err(format!(
            "{subject}: колонка {physical} хранит {stored}; у {operation} нет обратной, задайте :with_inverse"
        )))
    }

    /// Rule 7: `condition`, a formula over facts of the stored set, rewritten
    /// over the stored columns: each subexpression a column determines is
    /// read from it; value operations around them are rebuilt. `None` when
    /// a metric outside the columns remains.
    pub(crate) fn rewrite(
        &mut self,
        condition: &CellId,
        build: &mut dyn Build,
        values: &DeterminedValues,
    ) -> Result<Option<CellId>> {
        // A cell denotes one expression on this read only. Another read,
        // set of allowed equations or reference policy needs a fresh map.
        self.rewrite_at(condition, &values.0, build, &mut HashMap::new(), 0)
    }

    fn rewrite_at(
        &mut self,
        cell: &CellId,
        values: &[Unfolded],
        build: &mut dyn Build,
        memo: &mut HashMap<CellId, Option<CellId>>,
        depth: usize,
    ) -> Result<Option<CellId>> {
        if depth > crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
            return Ok(None);
        }
        if let Some(result) = memo.get(cell) {
            return Ok(*result);
        }
        crate::interrupt::check()?;
        // A back edge cannot supply its own implementation. Failure to
        // rewrite any input aborts its parent; errors abort the entire map.
        memo.insert(*cell, None);
        let result = self.rewrite_node(cell, values, build, memo, depth)?;
        memo.insert(*cell, result);
        Ok(result)
    }

    fn rewrite_node(
        &mut self,
        cell: &CellId,
        values: &[Unfolded],
        build: &mut dyn Build,
        memo: &mut HashMap<CellId, Option<CellId>>,
        depth: usize,
    ) -> Result<Option<CellId>> {
        let (formula, value) = self.fetch.read(cell)?;
        if !matches!(value.value, Value::Metric(_)) {
            // Literals and tested sets stay as they are.
            return Ok(Some(*cell));
        }
        let wanted = term(cell, self.fetch)?;
        let direct = values.iter().find(|value| value.term == wanted);
        if build.follows_references() && matches!(wanted, Term::Apply { .. }) {
            return self.continuation(*cell, direct, values, build);
        }
        if let Some(found) = direct {
            return implementation(&found.recipe, build, self.fetch).map(Some);
        }
        // A path through a stored product stays on this row. Do not follow
        // a relationship, evaluate an inverse, or assume the selected facts'
        // promises while deciding which physical rows represent them.
        if matches!(&wanted, Term::Project { .. }) {
            let mut roles = Vec::new();
            let mut root = &wanted;
            while let Term::Project { parent, role } = root {
                roles.push(role.clone());
                root = parent.as_ref();
            }
            if let Some(column) = values.iter().find_map(|v| match v.recipe.as_ref() {
                Recipe::Column { column } if &v.term == root => Some(column),
                _ => None,
            }) {
                let declared = crate::semantic_plan::evaluation::set_type(&value)?;
                if let Some(dtype) = crate::scalar::row_carrier(&declared)? {
                    let carrier = crate::model::PhysicalType::logical(&dtype)?;
                    let ty = crate::module_graph::type_cell_for(&dtype, &mut |f| build.complete(f))?;
                    let raw = build.column(column)?;
                    roles.reverse();
                    return build.complete(CellFormula {
                        operation: Operation::ImplementationRole {
                            column: column.clone(), roles, carrier,
                        },
                        inputs: [build.read(), raw, ty].into_iter().map(CellInput::Cell).collect(),
                    }).map(Some);
                }
            }
        }
        // Only a direct declaration exposes the same term as its body.
        // Restricted declarations retain their membership guard.
        if let Term::Other { cell: body, .. } | Term::Case { cell: body, .. } = &wanted {
            if body != cell {
                return self.rewrite_at(body, values, build, memo, depth + 1);
            }
        }
        let rebuilt = match &formula.operation {
            Operation::Binary { .. } | Operation::Unary(_) | Operation::Case => true,
            Operation::Call { method, .. } => matches!(
                method.evaluator(),
                crate::operations::Evaluation::Basic(_) | crate::operations::Evaluation::Membership
            ),
            _ => false,
        };
        if !rebuilt {
            return Ok(None);
        }
        let mut inputs = Vec::new();
        for (index, input) in formula.inputs.iter().enumerate() {
            inputs.push(match input {
                // The receiver binds the expression to this occurrence of
                // the row. All guards, values and the default still have to
                // be reconstructible from the same allowed inputs.
                CellInput::Cell(_)
                    if index == 0 && matches!(formula.operation, Operation::Case) =>
                {
                    CellInput::Cell(build.read())
                }
                CellInput::Cell(input) => {
                    match self.rewrite_at(input, values, build, memo, depth + 1)? {
                        Some(rewritten) => CellInput::Cell(rewritten),
                        None => return Ok(None),
                    }
                }
                other => other.clone(),
            });
        }
        build
            .complete(CellFormula {
                operation: formula.operation,
                inputs,
            })
            .map(Some)
    }

    /// One decision per requested scalar, including a direct implementation
    /// and every locally provable key at every cut of its application path.
    fn continuation(
        &mut self,
        cell: CellId,
        direct: Option<&Unfolded>,
        values: &[Unfolded],
        build: &mut dyn Build,
    ) -> Result<Option<CellId>> {
        let mut rejected = None;
        let mut implement =
            |recipe: &Recipe, fetch: &mut Fetch| match implementation(recipe, build, fetch) {
                Ok(cell) => Ok(Some(cell)),
                Err(error) if !build.rejects_probe(&error) => Err(error),
                Err(error) => {
                    rejected.get_or_insert(error);
                    Ok(None)
                }
            };
        let direct = match direct {
            Some(found) => implement(&found.recipe, self.fetch)?,
            None => None,
        };
        let mut demands = Vec::new();
        let mut uncovered = None;
        for cut in application_paths(cell, self.fetch)? {
            let Some(proof) = cut.applicability(self.fetch)? else {
                uncovered = Some(cut.path()[0]);
                continue;
            };
            let target = term(&cut.receiver, self.fetch)?;
            let Some(Ok(keys)) =
                self.references("reference", &target, proof.receiver.upper(), values, 0)?
            else {
                continue;
            };
            for (recipe, _) in keys {
                let Recipe::Reference {
                    value,
                    key,
                    restrict,
                } = recipe
                else {
                    continue;
                };
                let Some(domain) = Domain::metric_cell(&key, self.fetch)? else {
                    continue;
                };
                let Some(lookup) = proof.lookup_domain(&domain, restrict.as_ref())? else {
                    uncovered = Some(key);
                    continue;
                };
                if let Some(probe) = implement(&value, self.fetch)? {
                    demands.push(ReferenceDemand {
                        probe,
                        key,
                        domain: lookup.key()?,
                        membership: proof.membership_on(lookup)?,
                        path: cut.path().to_vec(),
                    });
                }
            }
        }
        if demands.is_empty() {
            if direct.is_none() {
                if let Some(error) = rejected {
                    return Err(error);
                }
                if let Some(metric) = uncovered {
                    let name = (self.names)(&metric)?;
                    return Err(crate::CoreError::UnavailableReference(format!(
                        "не доказано, что область {name} покрывает все факты ссылки"
                    )));
                }
            }
            return Ok(direct);
        }
        build.linked(direct, demands)
    }

    fn tuple(
        &mut self,
        subject: &str,
        target: &Term,
        declared: &Type,
        dtype: &Type,
        values: &[Unfolded],
        depth: usize,
    ) -> Result<Option<Derivation>> {
        use crate::sets::Node;
        let null = null();
        let present = dtype.without_null(&null)?;
        let Some(fields) = present
            .product_layout(&null)?
            .filter(|fields| !fields.is_empty())
        else {
            return Ok(None);
        };
        let mut fields = fields.to_vec();
        if !matches!(present.logical_node(), Some(Node::Product { .. })) {
            // A part may retain several literal tags with the same payload.
            // Reassemble its roles only when their product still has the
            // promised type: independent projections must not widen a
            // correlated union of products.
            for field in &mut fields {
                let Some(projection) = present.role_projection(&field.name, &null)? else {
                    return Ok(None);
                };
                field.dtype = projection.dtype;
            }
            if !Type::product_from_roles(fields.clone()).subtype(&present)? {
                return Ok(None);
            }
        }
        let components = fields
            .iter()
            .map(|field| {
                let role = Term::Project {
                    parent: Arc::new(target.clone()),
                    role: field.name.clone(),
                };
                match target {
                    Term::Tuple(components) => components
                        .iter()
                        .find(|(name, _)| *name == field.name)
                        .map(|(_, term)| term.as_ref().clone())
                        .unwrap_or(role),
                    _ => role,
                }
            })
            .collect::<Vec<_>>();
        // A filtered part may fix an entire nested ID to literals and
        // store just the revision. No column is needed for that subtuple.
        if !components
            .iter()
            .any(|component| values.iter().any(|value| value.term.contains(component)))
            && (declared == dtype || !literal_product(dtype))
        {
            return Ok(None);
        }
        let mut roles = Vec::new();
        let mut premises = Vec::new();
        for (field, component) in fields.iter().zip(&components) {
            let role_subject = format!("{subject}.{}", field.name);
            // Narrowing a sibling is not evidence that this role narrowed.
            let original = if declared == dtype {
                None
            } else {
                declared.role_projection(&field.name, &null)?
            };
            let wide = original.as_ref().map_or(&field.dtype, |role| &role.dtype);
            let mut options = match self.derive_at(
                &role_subject,
                component,
                wide,
                &field.dtype,
                values,
                depth + 1,
            )? {
                Ok(options) => options,
                Err(error) => return Ok(Some(Err(error))),
            };
            let recipe = if options.len() == 1 {
                let (recipe, more) = options.pop().unwrap();
                for premise in more {
                    if !premises.contains(&premise) {
                        premises.push(premise);
                    }
                }
                recipe
            } else {
                // Keep one choice per role. No product of choices is needed
                // to construct the tuple or test a component for presence.
                let mut alternatives = Vec::new();
                let mut variants = Vec::new();
                for (recipe, conditions) in options {
                    let mut columns = Vec::new();
                    recipe.columns(&mut columns);
                    let mut variant = columns.join(", ");
                    if !conditions.is_empty() {
                        variant.push_str(&format!(" ({})", conditions.join(", ")));
                    }
                    variants.push(variant);
                    alternatives.push(recipe);
                }
                premises.push(format!(
                    "компонент {}: {}",
                    field.name,
                    variants.join(" или ")
                ));
                Recipe::Choice { alternatives }
            };
            roles.push((field.name.clone(), recipe));
        }
        let nullable = !dtype.disjoint(&null)?;
        let mut required = Vec::new();
        let mut witnesses = Vec::new();
        if nullable {
            for field in &fields {
                let present = field.dtype.disjoint(&null)?;
                required.push(present);
                if present {
                    witnesses.push(field.name.as_str());
                }
            }
        }
        let presence = if !nullable {
            None
        } else if !witnesses.is_empty() {
            premises.push(format!(
                "компоненты {} не пусты у каждого кортежа",
                witnesses.join(", ")
            ));
            Some(Presence::Components { required })
        } else if let Some((column, absent)) =
            values
                .iter()
                .find_map(|value| match (&value.term, value.recipe.as_ref()) {
                    (
                        Term::Presence {
                            value: tuple,
                            absent,
                        },
                        Recipe::Column { column },
                    ) if **tuple == *target => Some((column.clone(), *absent)),
                    _ => None,
                })
        {
            premises.push(format!("признак наличия кортежа: {column}"));
            Some(Presence::Flag { column, absent })
        } else {
            return Ok(Some(Err(format!(
                "{subject}: кортеж может отсутствовать; нужен сохранённый признак наличия или компонент, доказанно непустой у каждого кортежа"
            ))));
        };
        Ok(Some(Ok((Recipe::Tuple { roles, presence }, premises))))
    }

    /// The single reference base when the key is declared on a wider set.
    fn restriction(&mut self, key: &CellId, bases: &[Type]) -> Result<Option<Type>> {
        let [base] = bases else {
            return Ok(None);
        };
        let (_, value) = self.fetch.read(key)?;
        let crate::semantic_plan::values::StaticType::Metric(dtype) = value.r#type else {
            return Ok(None);
        };
        Ok((!dtype.domain.subtype(base)?).then(|| base.clone()))
    }

    fn references(
        &mut self,
        subject: &str,
        target: &Term,
        dtype: &Type,
        values: &[Unfolded],
        depth: usize,
    ) -> Result<Option<Derivations>> {
        let nominal = bases(dtype)?;
        let exact_domain = if nominal.is_none() {
            let Some(domain) = self.referenced_domain(target)? else { return Ok(None) };
            Some(domain)
        } else {
            None
        };
        // A stored K(ref) for this very reference, or a `case` storing a
        // branch key K_i(ref) under each `ref:is(B_i)`.
        let mut candidates = Vec::new();
        let mut projected = std::collections::HashSet::new();
        let mut states =
            std::collections::BTreeMap::<CellId, (usize, [Option<Arc<Term>>; 2])>::new();
        for value in values {
            // A reference to a specific state is recovered by the logical
            // (id, revision) pair. Group the two selected applications on
            // this receiver only, never on a matching name or result type.
            let mut head = &value.term;
            while let Term::Project { parent, .. } = head {
                head = parent.as_ref();
            }
            if let Term::Apply {
                selected, receiver, ..
            } = head
            {
                if **receiver == *target
                    && matches!(
                        self.fetch.cell(selected)?.formula.operation,
                        Operation::HistoryProjection(_)
                    )
                {
                    if let Some((owner, path)) = crate::history::projection(*selected, self.fetch)?
                    {
                        if let (Some(key), [role]) = (owner.state_key, path.as_slice()) {
                            let index = match role.as_str() {
                                "id" => Some(0),
                                "revision" => Some(1),
                                _ => None,
                            };
                            if let Some(index) = index {
                                states.entry(key).or_insert((value.root, [None, None])).1[index] =
                                    Some(Arc::new(head.clone()));
                            }
                        }
                    }
                }
            }
            match &value.term {
                Term::Apply {
                    selected, receiver, ..
                } if **receiver == *target => {
                    candidates.push((value.clone(), ReferenceKey::Single(*selected)));
                }
                // A tuple-valued key can be assembled from stored roles,
                // independently of other keys on this same row.
                Term::Project { .. } => {
                    let Term::Apply {
                        selected, receiver, ..
                    } = head
                    else {
                        continue;
                    };
                    if **receiver != *target || !projected.insert(*selected) {
                        continue;
                    }
                    let crate::semantic_plan::values::StaticType::Metric(key_type) =
                        self.fetch.read(selected)?.1.r#type
                    else {
                        continue;
                    };
                    let stored_type = if dtype.disjoint(&null())?
                        || !matches!(
                            self.fetch.cell(selected)?.formula.operation,
                            Operation::HistoryProjection(_)
                        ) {
                        key_type.result
                    } else {
                        key_type.result.union(&null())?
                    };
                    // These roles form a probe, never the guaranteed result.
                    // A tag/payload pair outside a correlated union is a miss
                    // under rule 4. Keep the product rule strict everywhere
                    // else, including when reconstructing the tuple itself.
                    let probe = inverse_probe_type(&stored_type)?;
                    if let Some(Ok((recipe, premises))) =
                        self.tuple(subject, head, &probe, &probe, values, depth + 1)?
                    {
                        candidates.push((
                            Unfolded {
                                term: head.clone(),
                                recipe: Arc::new(recipe),
                                premises,
                                root: value.root,
                            },
                            ReferenceKey::Single(*selected),
                        ));
                    }
                }
                Term::Case {
                    branches, default, ..
                } if matches!(**default, Term::Literal(Datum::Null, _)) => {
                    let cases = branches
                        .iter()
                        .map(
                            |(condition, key)| match (condition.as_ref(), key.as_ref()) {
                                (
                                    Term::Member { value: fact, set },
                                    Term::Apply {
                                        selected, receiver, ..
                                    },
                                ) if **fact == *target && **receiver == *target => {
                                    Some((*set, *selected))
                                }
                                // The fact itself, a union of bases: the key of
                                // each branch is read on that branch.
                                (Term::Member { value: fact, set }, Term::Leaf(key))
                                    if **fact == *target =>
                                {
                                    Some((*set, *key))
                                }
                                _ => None,
                            },
                        )
                        .collect::<Option<Vec<_>>>();
                    if let Some(cases) = cases.filter(|cases| !cases.is_empty()) {
                        candidates.push((value.clone(), ReferenceKey::Branches(cases)));
                    }
                }
                _ => {}
            }
        }
        for (key, (root, pair)) in states {
            let [id, Some(revision)] = pair else {
                continue;
            };
            let crate::semantic_plan::values::StaticType::Metric(key_type) =
                self.fetch.read(&key)?.1.r#type
            else {
                continue;
            };
            let stored_type = if dtype.disjoint(&null())? {
                key_type.result
            } else {
                key_type.result.union(&null())?
            };
            // With an empty stable ID the revision alone identifies a state.
            // The product rule reconstructs the omitted Unit role and uses
            // revision for presence on an optional reference.
            let mut fields = vec![("revision".into(), revision)];
            if let Some(id) = id {
                fields.insert(0, ("id".into(), id));
            } else if !stored_type
                .without_null(&null())?
                .role_projection("id", &null())?
                .is_some_and(|field| field.dtype.is_unit_carrier())
            {
                continue;
            }
            let tuple = Term::Tuple(fields);
            if let Some(Ok((recipe, premises))) = self.tuple(
                subject,
                &tuple,
                &stored_type,
                &stored_type,
                values,
                depth + 1,
            )? {
                candidates.push((
                    Unfolded {
                        term: tuple,
                        recipe: Arc::new(recipe),
                        premises,
                        root,
                    },
                    ReferenceKey::Single(key),
                ));
            }
        }
        if candidates.is_empty() {
            return Ok(None);
        }
        let union = dtype.without_null(&null())?.presentation()?;
        let overlap = format!(
            "{subject}: {union} имеют пересекающиеся ID; нужна колонка-различитель ветви или ключ, уникальный на объединении"
        );
        let mut solutions = Vec::new();
        let mut rejected = None;
        for (value, key) in candidates {
            if let Some(domain) = &exact_domain {
                // Rule 4 also applies to an injective key of the whole
                // mixed population. Per-base decoding requires nominal bases.
                let ReferenceKey::Single(id) = &key else { continue };
                let Some(key_domain) = Domain::metric_cell(id, self.fetch)? else { continue };
                if !key_domain.equivalent(domain)? {
                    continue;
                }
            }
            let bases = nominal.as_deref().unwrap_or_default();
            match self.decode_reference(subject, target, values, bases, &overlap, value, key)? {
                Ok(solution) => solutions.push(solution),
                Err(reason) => {
                    rejected.get_or_insert(reason);
                }
            }
        }
        if solutions.is_empty() {
            return Ok(rejected.map(Err));
        }
        Ok(Some(Ok(solutions)))
    }

    fn decode_reference(
        &mut self,
        subject: &str,
        target: &Term,
        values: &[Unfolded],
        bases: &[Type],
        overlap: &str,
        value: Unfolded,
        key: ReferenceKey,
    ) -> Result<Derivation> {
        let cases = match key {
            ReferenceKey::Single(key) => {
                if let Term::Leaf(field) = target {
                    if crate::history::witness(*field, key, self.fetch)?
                        || crate::history::declared_known_key(*field, key, self.fetch)?
                    {
                        return Ok(Ok((
                            Recipe::Witness { value: value.recipe, key },
                            value.premises,
                        )));
                    }
                }
                if let Some(proof) = self.proof(&key)? {
                    let mut premises = value.premises.clone();
                    premises.extend(self.premises(&proof)?);
                    let name = (self.names)(&key)?;
                    let set = metric_parts(&name).0;
                    premises.push(format!("{name} восстанавливается из материализаций {set}"));
                    return Ok(Ok((
                        Recipe::Reference {
                            value: value.recipe,
                            key,
                            restrict: self.restriction(&key, bases)?,
                        },
                        premises,
                    )));
                }
                if bases.len() < 2 {
                    let name = (self.names)(&key)?;
                    return Ok(Err(format!(
                        "{subject}: {name} не доказанно инъективна; объявите inverse = true или задайте :with_inverse"
                    )));
                }
                // A union of bases: a common key decoded per branch.
                let Some(cases) = self.branch_keys(&key)? else {
                    return Ok(Err(overlap.into()));
                };
                cases
            }
            ReferenceKey::Branches(cases) => cases,
        };
        // The branches cover every base of the union; an uncovered base is
        // named (rule 6).
        let mut uncovered = Vec::new();
        for base in bases {
            let mut covered = false;
            for (set, _) in &cases {
                if let crate::semantic_plan::values::StaticType::Set(branch) =
                    self.fetch.read(set)?.1.r#type
                {
                    covered |= base.subtype(&branch)?;
                }
            }
            if !covered {
                uncovered.push(base.presentation()?);
            }
        }
        if !uncovered.is_empty() && cases.len() > 1 {
            return Ok(Err(format!(
                "{subject}: ветви case не покрывают {}; добавьте ветвь для каждой базы объединения",
                uncovered.join(", ")
            )));
        }
        let mut branches = Vec::new();
        let mut premises = value.premises.clone();
        let mut undiscriminated = 0;
        let mut discriminators = Vec::new();
        for (set, branch_key) in cases {
            let Some(proof) = self.proof(&branch_key)? else {
                return Ok(Err(overlap.into()));
            };
            for premise in self.premises(&proof)? {
                if !premises.contains(&premise) {
                    premises.push(premise);
                }
            }
            let discriminator = values.iter().find(|value| {
                matches!(&value.term, Term::Member { value: fact, set: stored }
                    if **fact == *target && *stored == set)
            });
            match discriminator {
                Some(found) => discriminators.push(found.clone()),
                None => undiscriminated += 1,
            }
            let witnessed = match target {
                Term::Leaf(field) => crate::history::witnessed_arm(*field, set, branch_key, self.fetch)?,
                _ => false,
            };
            branches.push(Branch {
                witnessed,
                discriminator: discriminator.map(|found| found.recipe.as_ref().clone()),
                key: branch_key,
            });
        }
        // Every branch but at most one, the remaining default, needs its
        // discriminator.
        if undiscriminated > 1 || bases.len() > 1 && branches.len() < 2 {
            return Ok(Err(overlap.into()));
        }
        for discriminator in discriminators {
            let mut columns = Vec::new();
            discriminator.recipe.columns(&mut columns);
            let mut more = vec![format!("различитель ветви: {}", columns.join(", "))];
            more.extend(discriminator.premises);
            for premise in more {
                if !premises.contains(&premise) {
                    premises.push(premise);
                }
            }
        }
        Ok(Ok((
            Recipe::Branches {
                value: value.recipe,
                branches,
            },
            premises,
        )))
    }

    fn branch_keys(&mut self, key: &CellId) -> Result<Option<Vec<(CellId, CellId)>>> {
        branch_keys(key, self.fetch)
    }

    /// A short form of a stored expression relative to the row fact, for
    /// diagnostics: `round(amount)`, `buyer.id`, `amount / 100`.
    pub(crate) fn render(&mut self, term: &Term) -> Result<String> {
        // A missing property of one table can be supplied by another.
        // Bound even the diagnostics which the caller will discard.
        self.render_within(term, &mut { DIAGNOSTIC_NODES })
    }

    /// The rendering of `term` that visits at most `budget` nodes: a term
    /// with shared subterms is otherwise exponential in its cells; the rest
    /// is shown as `…`.
    pub(crate) fn render_within(&mut self, term: &Term, budget: &mut usize) -> Result<String> {
        if *budget == 0 {
            return Ok("…".into());
        }
        *budget -= 1;
        Ok(match term {
            Term::Leaf(cell) => {
                let name = (self.names)(cell)?;
                metric_parts(&name).1.to_owned()
            }
            Term::Literal(value, _) => value.to_string(),
            Term::Apply {
                selected, receiver, ..
            } => {
                let function = (self.names)(selected)?;
                let name = metric_parts(&function).1;
                format!("{}.{name}", self.render_within(receiver, budget)?)
            }
            Term::Project { parent, role } => {
                format!("{}.{role}", self.render_within(parent, budget)?)
            }
            Term::Tuple(roles) => {
                let mut parts = Vec::new();
                for (name, role) in roles {
                    if *budget == 0 {
                        parts.push("…".to_owned());
                        break;
                    }
                    parts.push(format!("{name} = {}", self.render_within(role, budget)?));
                }
                format!("{{{}}}", parts.join(", "))
            }
            Term::Presence { value, absent } => format!(
                "{}:{}(nil)",
                self.render_within(value, budget)?,
                if *absent { "is" } else { "is_not" }
            ),
            Term::Member { value, set } => {
                format!(
                    "{}:is({})",
                    self.render_within(value, budget)?,
                    (self.names)(set)?
                )
            }
            Term::Annotated { value, .. } | Term::Restricted { body: value, .. } => {
                self.render_within(value, budget)?
            }
            Term::Case {
                branches, default, ..
            } => {
                let mut parts = Vec::new();
                for (condition, value) in branches {
                    if *budget == 0 {
                        parts.push("…".to_owned());
                        break;
                    }
                    parts.push(format!(
                        "{{{}, {}}}",
                        self.render_within(condition, budget)?,
                        self.render_within(value, budget)?
                    ));
                }
                if !matches!(**default, Term::Literal(Datum::Null, _)) {
                    parts.push(format!(
                        "default = {}",
                        self.render_within(default, budget)?
                    ));
                }
                format!("case{{{}}}", parts.join(", "))
            }
            Term::Other { kind, parts, .. } => {
                let mut rendered = Vec::new();
                for part in parts {
                    if *budget == 0 {
                        rendered.push("…".to_owned());
                        break;
                    }
                    rendered.push(self.render_within(part, budget)?);
                }
                match kind {
                    OtherKind::Arithmetic {
                        operator,
                        operands: [None, None],
                    } if rendered.len() == 1 => {
                        format!("{}{}", operator.as_str(), rendered[0])
                    }
                    OtherKind::Arithmetic { operator, operands } => {
                        let mut parts = rendered.into_iter();
                        let mut side = |literal: &Option<Datum>| match literal {
                            Some(value) => value.to_string(),
                            None => parts.next().unwrap_or_default(),
                        };
                        let left = side(&operands[0]);
                        let right = side(&operands[1]);
                        let operator = match operator {
                            Operator::Concat => "..",
                            operator => operator.as_str(),
                        };
                        format!("{left} {operator} {right}")
                    }
                    OtherKind::Call(method) => format!("{method}({})", rendered.join(", ")),
                    OtherKind::Opaque => format!("формулу от {}", rendered.join(", ")),
                }
            }
        })
    }
}

impl crate::storage::Store {
    /// The explanation of an invertibility premise: `Base.metric: inverse =
    /// true` for a declaration, `formula: with_inverse` for an explicit
    /// inverse.
    pub(crate) fn premise_text(&self, premise: &CellId) -> Result<String> {
        let mut fetch = self.fetch();
        let mut names = |cell: &CellId| crate::module_graph::metric_name(self, cell);
        Deriver {
            columns: &[],
            fetch: &mut fetch,
            names: &mut names,
        }
        .premise(premise)
    }
}

/// `Domain:case{{Domain:is(B1), K1}, ...}` behind a published key on a
/// union: (branch population, branch key).
pub(crate) fn branch_keys(
    key: &CellId,
    fetch: &mut Fetch,
) -> Result<Option<Vec<(CellId, CellId)>>> {
    let mut cell = *key;
    loop {
        let (formula, _) = fetch.read(&cell)?;
        let inputs = cells(&formula);
        let applied = member_inputs(&formula, fetch)?;
        match formula.operation {
            Operation::NamedValue { .. } if inputs.len() == 1 => cell = inputs[0],
            Operation::Formula { .. } if inputs.len() >= 2 => cell = inputs[1],
            Operation::Member(member) if !member.projection && applied.is_some() => {
                cell = applied.expect("member application").1
            }
            Operation::Case if inputs.len() >= 4 => {
                let mut branches = Vec::new();
                for pair in inputs[1..inputs.len() - 1].chunks_exact(2) {
                    let (condition, _) = fetch.read(&pair[0])?;
                    let condition_inputs = cells(&condition);
                    let Operation::Call {
                        method: Method::Is,
                        arguments,
                    } = &condition.operation
                    else {
                        return Ok(None);
                    };
                    let [Argument::Dimension(index) | Argument::Input(index)] =
                        arguments.as_slice()
                    else {
                        return Ok(None);
                    };
                    let Some(set) = condition_inputs.get(*index) else {
                        return Ok(None);
                    };
                    branches.push((*set, pair[1]));
                }
                return Ok(Some(branches));
            }
            _ => return Ok(None),
        }
    }
}
