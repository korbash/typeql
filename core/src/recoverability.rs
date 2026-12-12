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

#[test]
fn missing_property_does_not_expand_shared_terms_into_a_tree() {
    let store = crate::storage::Store::memory().unwrap();
    let mut fetch = store.fetch();
    let wanted = Term::Leaf(CellId::fixture("a"));
    let mut shared = Arc::new(wanted.clone());
    for i in 0..40u8 {
        shared = Arc::new(Term::Other {
            cell: CellId::digest(&[i]),
            kind: OtherKind::Arithmetic { operator: Operator::Add, operands: [None, None] },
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
        let term = Term::Project { parent, role: "x".into() };
        let columns = [StoredColumn { name: "C".into(), physical: "C".into(), term }];
        let mut deriver = Deriver { columns: &columns, fetch: &mut fetch, names: &mut names };
        let values = deriver.unfold().unwrap();
        let message = deriver.missing("S.a", &wanted, &values.0).unwrap().unwrap_err();
        if let Some(expected) = expected {
            assert_eq!(message, format!("S.a: колонка C хранит {expected}; у проекции нет обратной, задайте :with_inverse"));
        } else {
            assert!(message.contains('…'));
        }
    }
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
    let save = |formula: CellFormula| {
        let cell = store.cell_put(&formula).unwrap();
        store.cell_complete(&cell, &value).unwrap();
        cell
    };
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
        assert!(store
            .require_cell(&cell)
            .unwrap()
            .subject
            .get()
            .is_some());
    }
}

/// The same rule supplies the explicit inverse for derivation and for an
/// independent data check. The logical DAG contains only the forward value.
pub(crate) fn explicit(subject: &Term, fetch: &mut Fetch) -> Result<Option<ExplicitInverse>> {
    let Term::Annotated { cell, .. } = subject else { return Ok(None) };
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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Branch {
    /// A boolean recipe of `ref:is(Base)`; `None` for the remaining branch.
    pub discriminator: Option<Recipe>,
    pub key: CellId,
}

/// How a nullable tuple distinguishes an absent tuple.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Presence {
    /// A stored `tuple:is_not(nil)` column, or `tuple:is(nil)` if `absent`.
    Flag { column: String, absent: bool },
    /// A role proven non-null in every tuple.
    Component { role: String },
}

impl Recipe {
    pub(crate) fn rule(&self) -> &'static str {
        match self {
            Recipe::Column { .. } => "direct read",
            Recipe::Tuple { .. } | Recipe::Project { .. } => "tuple",
            Recipe::Reference { .. } | Recipe::Branches { .. } => "reference",
            Recipe::Arithmetic { .. } => "arithmetic",
            Recipe::Inverse { .. } => "with_inverse",
            Recipe::Branch { .. } => "branch",
            Recipe::Constant { .. } => "part filter",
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
            Recipe::Reference { value, .. }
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

    /// Inverse lookup keys the recipe needs from other implementations.
    pub(crate) fn keys(&self, out: &mut Vec<CellId>) {
        match self {
            Recipe::Column { .. } | Recipe::Constant { .. } => {}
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
                    out.push(branch.key);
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

/// The scalar continuation of a recovered fact. Each frame carries the
/// actual probe over its source row, the inverse metric, and the remaining
/// selected declarations (in application order). No names are re-resolved.
pub(crate) struct ReferenceDemand {
    pub probe: CellId,
    pub key: CellId,
    pub domain: CellId,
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
    fn follows_references(&self) -> bool { false }
    fn linked(&mut self, _demand: ReferenceDemand) -> Result<Option<CellId>> { Ok(None) }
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
        Recipe::Constant { dtype } => {
            // A literal lifted onto the read population with its original carrier.
            let Some(crate::sets::Node::Literal { value, .. }) = dtype.logical_node() else {
                return Err("constant recipe requires a singleton type".into());
            };
            let declared = build.complete(CellFormula {
                operation: Operation::Set(crate::storage::cell_operation::SetRecipe::Structural(
                    dtype.clone(),
                )),
                inputs: vec![],
            })?;
            let value = build.complete(CellFormula {
                operation: Operation::TypedLiteral {
                    value: value.clone(),
                    singleton: true,
                    duration: false,
                },
                inputs: vec![CellInput::Cell(declared)],
            })?;
            let read = build.read();
            build.complete(CellFormula {
                operation: Operation::Case,
                inputs: vec![CellInput::Cell(read), CellInput::Cell(value)],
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
            for (index, (name, role)) in roles.iter().enumerate() {
                inputs.push(CellInput::Cell(implementation(role, build, fetch)?));
                fields.push(Component {
                    name: named.then(|| name.clone()),
                    value: Argument::Input(index),
                });
            }
            let tuple = build.complete(CellFormula {
                operation: Operation::Product {
                    named,
                    fields,
                },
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
                Some(Presence::Component { role }) => {
                    let index = roles
                        .iter()
                        .position(|(name, _)| name == role)
                        .ok_or("tuple presence role is not derived")?;
                    let component = implementation(&roles[index].1, build, fetch)?;
                    call(
                        build,
                        Method::IsNot,
                        vec![Argument::Scalar(Datum::Null)],
                        vec![component],
                    )?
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
            let selected_inverse = |build: &mut dyn Build, key, guard| {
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
                    fallback = Some(branch.key);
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
                let found = selected_inverse(build, branch.key, guard)?;
                inputs.extend([CellInput::Cell(condition), CellInput::Cell(found)]);
                let skipped = call(build, Method::Not, vec![], vec![condition])?;
                remaining = Some(and(build, remaining, skipped)?);
            }
            let default = match (fallback, remaining) {
                (Some(key), Some(guard)) => selected_inverse(build, key, guard)?,
                (Some(key), None) => inverse(build, key, value)?,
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
pub(crate) type Derivation = std::result::Result<(Recipe, Vec<String>), String>;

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

pub(crate) struct DeterminedValues(Vec<Unfolded>);

/// The bound on values unfolded from the stored columns of one table.
const UNFOLD_LIMIT: usize = 256;

fn null() -> Type {
    Type::builtin(BuiltinKind::Null)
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

    /// The values one invertible step recovers from a known value.
    #[allow(clippy::type_complexity)]
    fn steps(&mut self, item: &Unfolded) -> Result<Vec<(Term, Recipe, Option<String>)>> {
        let value = item.recipe.clone();
        Ok(match &item.term {
            // Rule 5.
            Term::Other {
                cell,
                kind: OtherKind::Arithmetic { .. },
                ..
            } => {
                match inverse_step(self.fetch.cell(cell)?.as_ref(), self.fetch)? {
                    InverseStep::Arithmetic(input, undo) => {
                        let premise = format!("правило 5: {}", self.render(&item.term)?);
                        vec![(
                            term(&input, self.fetch)?,
                            Recipe::Arithmetic { value, undo },
                            Some(premise),
                        )]
                    }
                    _ => vec![],
                }
            }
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

    /// Derives the requested field `subject` (`Target.field`) with term
    /// `target` and result type `dtype`.
    pub(crate) fn derive(
        &mut self,
        subject: &str,
        target: &Term,
        dtype: &Type,
        values: &DeterminedValues,
    ) -> Result<Derivation> {
        self.derive_at(subject, target, dtype, &values.0, 0)
    }

    fn derive_at(
        &mut self,
        subject: &str,
        target: &Term,
        dtype: &Type,
        values: &[Unfolded],
        depth: usize,
    ) -> Result<Derivation> {
        if depth > 32 {
            return Ok(Err(format!(
                "{subject}: вывод слишком глубок; задайте :with_inverse"
            )));
        }
        // Rule 7: a singleton type fixes the value, including a role of a
        // product narrowed by the part's filter.
        if matches!(dtype.logical_node(), Some(crate::sets::Node::Literal { .. })) {
            return Ok(Ok((
                Recipe::Constant {
                    dtype: dtype.clone(),
                },
                vec![],
            )));
        }
        // Rule 1, through the unfolded values of rules 5 and 6.
        if let Some(value) = values.iter().find(|value| value.term == *target) {
            return Ok(Ok((value.recipe.as_ref().clone(), value.premises.clone())));
        }
        // Rule 2: a tuple from its stored roles.
        if let Some(derivation) = self.tuple(subject, target, dtype, values, depth)? {
            return Ok(derivation);
        }
        // Rule 4: a reference through a stored key.
        if let Some(derivation) = self.reference(subject, target, dtype, values, depth)? {
            return Ok(derivation);
        }
        self.missing(subject, target, values)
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
                name.rsplit('.').next().unwrap_or(&name).to_owned()
            }
            Term::Presence { .. } | Term::Member { .. } => "is".into(),
            Term::Project { .. } => "проекции".into(),
            Term::Tuple(_) => "кортежа".into(),
            Term::Annotated { .. } | Term::Restricted { .. } | Term::Leaf(_) | Term::Literal(..) => "этой операции".into(),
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
        self.rewrite_at(condition, &values.0, build, 0)
    }

    fn rewrite_at(
        &mut self,
        cell: &CellId,
        values: &[Unfolded],
        build: &mut dyn Build,
        depth: usize,
    ) -> Result<Option<CellId>> {
        if depth > crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
            return Ok(None);
        }
        let (formula, value) = self.fetch.read(cell)?;
        if !matches!(value.value, Value::Metric(_)) {
            // Literals and tested sets stay as they are.
            return Ok(Some(*cell));
        }
        let wanted = term(cell, self.fetch)?;
        if let Some(found) = values.iter().find(|value| value.term == wanted) {
            return implementation(&found.recipe, build, self.fetch).map(Some);
        }
        // Only a direct declaration exposes the same term as its body.
        // Restricted declarations retain their membership guard.
        if let Term::Other { cell: body, .. } = &wanted {
            if body != cell {
                return self.rewrite_at(body, values, build, depth + 1);
            }
        }
        if build.follows_references() && matches!(wanted, Term::Apply { .. }) {
            return self.continuation(*cell, values, build, depth);
        }
        let rebuilt = match &formula.operation {
            Operation::Binary { .. } | Operation::Unary(_) => true,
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
        for input in &formula.inputs {
            inputs.push(match input {
                CellInput::Cell(input) => {
                    match self.rewrite_at(input, values, build, depth + 1)? {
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

    /// Resolve a selected application with the same rule 4 as a requested
    /// property. Try the longest recoverable receiver first. A shorter one
    /// leaves more applications for the target row, never a new name search.
    fn continuation(
        &mut self,
        mut cell: CellId,
        values: &[Unfolded],
        build: &mut dyn Build,
        depth: usize,
    ) -> Result<Option<CellId>> {
        use crate::semantic_plan::{
            application::direct_set_metric, subject::application_domain, values::StaticType,
        };
        let mut path = Vec::new();
        for step in depth..=crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
            let (formula, value) = self.fetch.read(&cell)?;
            if let Some(body) = direct_set_metric(&value.value, self.fetch)? {
                if term(&body, self.fetch)? != term(&cell, self.fetch)? {
                    break;
                }
                cell = body;
                continue;
            }
            if !matches!(formula.operation, Operation::Member(_)) {
                break;
            }
            let Some((receiver, selected)) = member_inputs(&formula, self.fetch)? else { break };
            let StaticType::Metric(dtype) = self.fetch.read(&receiver)?.1.r#type else { break };
            let target = term(&receiver, self.fetch)?;
            path.push(selected);
            if let Some(Ok((Recipe::Reference { value, key, restrict: None }, _))) =
                self.reference("reference", &target, &dtype.result, values, step)?
            {
                if let Some(domain) = application_domain(&key, self.fetch)? {
                    if application_domain(&selected, self.fetch)? == Some(domain) {
                        let probe = implementation(&value, build, self.fetch)?;
                        path.reverse();
                        return build.linked(ReferenceDemand { probe, key, domain, path });
                    }
                }
            }
            cell = receiver;
        }
        Ok(None)
    }

    fn tuple(
        &mut self,
        subject: &str,
        target: &Term,
        dtype: &Type,
        values: &[Unfolded],
        depth: usize,
    ) -> Result<Option<Derivation>> {
        use crate::sets::Node;
        let null = null();
        let present = dtype.without_null(&null)?;
        let Some(fields) = present.product_layout(&null)?.filter(|fields| !fields.is_empty()) else {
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
        // A tuple none of whose roles is stored is not a tuple recipe.
        if !components
            .iter()
            .any(|component| values.iter().any(|value| value.term.contains(component)))
        {
            return Ok(None);
        }
        let mut roles = Vec::new();
        let mut premises = Vec::new();
        for (field, component) in fields.iter().zip(&components) {
            let role_subject = format!("{subject}.{}", field.name);
            match self.derive_at(&role_subject, component, &field.dtype, values, depth + 1)? {
                Ok((recipe, more)) => {
                    roles.push((field.name.clone(), recipe));
                    for premise in more {
                        if !premises.contains(&premise) {
                            premises.push(premise);
                        }
                    }
                }
                Err(error) => return Ok(Some(Err(error))),
            }
        }
        let presence = if dtype.disjoint(&null)? {
            None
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
        } else if let Some(field) = fields
            .iter()
            .find(|field| field.dtype.disjoint(&null).unwrap_or(false))
        {
            premises.push(format!(
                "компонент {} не пуст у каждого кортежа",
                field.name
            ));
            Some(Presence::Component {
                role: field.name.clone(),
            })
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

    fn reference(
        &mut self,
        subject: &str,
        target: &Term,
        dtype: &Type,
        values: &[Unfolded],
        depth: usize,
    ) -> Result<Option<Derivation>> {
        let Some(bases) = bases(dtype)? else {
            return Ok(None);
        };
        // A stored K(ref) for this very reference, or a `case` storing a
        // branch key K_i(ref) under each `ref:is(B_i)`.
        let mut stored = None;
        let mut per_branch = None;
        for value in values {
            match &value.term {
                // Every stored K(ref) is a candidate: one whose K is proven
                // injective wins, whatever the column order.
                Term::Apply {
                    selected, receiver, ..
                } if **receiver == *target => {
                    let better = match &stored {
                        None => true,
                        Some((_, known)) => {
                            let known = *known;
                            self.proof(&known)?.is_none() && self.proof(selected)?.is_some()
                        }
                    };
                    if better {
                        stored = Some((value.clone(), *selected));
                    }
                }
                Term::Case {
                    branches, default, ..
                } if per_branch.is_none() && matches!(**default, Term::Literal(Datum::Null, _)) => {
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
                        per_branch = Some((value.clone(), cases));
                    }
                }
                _ => {}
            }
        }
        // Rules 2 and 4 together: a tuple-valued key K(ref) stored by its
        // components is assembled first, then inverted.
        if stored.is_none() && per_branch.is_none() {
            for value in values {
                let Term::Project { parent, .. } = &value.term else {
                    continue;
                };
                let Term::Apply {
                    selected, receiver, ..
                } = parent.as_ref()
                else {
                    continue;
                };
                if **receiver != *target {
                    continue;
                }
                let crate::semantic_plan::values::StaticType::Metric(key_type) =
                    self.fetch.read(selected)?.1.r#type
                else {
                    continue;
                };
                if let Ok((recipe, premises)) =
                    self.derive_at(subject, parent, &key_type.result, values, depth + 1)?
                {
                    stored = Some((
                        Unfolded {
                            term: parent.as_ref().clone(),
                            recipe: Arc::new(recipe),
                            premises,
                            root: value.root,
                        },
                        *selected,
                    ));
                    break;
                }
            }
        }
        let union = dtype.without_null(&null())?.presentation()?;
        let overlap = format!(
            "{subject}: {union} имеют пересекающиеся ID; нужна колонка-различитель ветви или ключ, уникальный на объединении"
        );
        let (value, cases) = match (stored, per_branch) {
            (Some((value, key)), _) => {
                if let Some(proof) = self.proof(&key)? {
                    let mut premises = value.premises.clone();
                    premises.extend(self.premises(&proof)?);
                    let name = (self.names)(&key)?;
                    let set = name.rsplit_once('.').map_or(name.as_str(), |(set, _)| set);
                    premises.push(format!("{name} восстанавливается из материализаций {set}"));
                    return Ok(Some(Ok((
                        Recipe::Reference {
                            value: value.recipe,
                            key,
                            restrict: self.restriction(&key, &bases)?,
                        },
                        premises,
                    ))));
                }
                if bases.len() < 2 {
                    let name = (self.names)(&key)?;
                    return Ok(Some(Err(format!(
                        "{subject}: {name} не доказанно инъективна; объявите inverse = true или задайте :with_inverse"
                    ))));
                }
                // A union of bases: a common key decoded per branch.
                let Some(cases) = self.branch_keys(&key)? else {
                    return Ok(Some(Err(overlap)));
                };
                (value, cases)
            }
            (None, Some(found)) => found,
            (None, None) => return Ok(None),
        };
        // The branches cover every base of the union; an uncovered base is
        // named (rule 6).
        let mut uncovered = Vec::new();
        for base in &bases {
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
            return Ok(Some(Err(format!(
                "{subject}: ветви case не покрывают {}; добавьте ветвь для каждой базы объединения",
                uncovered.join(", ")
            ))));
        }
        let mut branches = Vec::new();
        let mut premises = value.premises.clone();
        let mut undiscriminated = 0;
        let mut discriminators = Vec::new();
        for (set, branch_key) in cases {
            let Some(proof) = self.proof(&branch_key)? else {
                return Ok(Some(Err(overlap)));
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
            branches.push(Branch {
                discriminator: discriminator.map(|found| found.recipe.as_ref().clone()),
                key: branch_key,
            });
        }
        // Every branch but at most one, the remaining default, needs its
        // discriminator.
        if undiscriminated > 1 || bases.len() > 1 && branches.len() < 2 {
            return Ok(Some(Err(overlap)));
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
        Ok(Some(Ok((
            Recipe::Branches {
                value: value.recipe,
                branches,
            },
            premises,
        ))))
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
                name.rsplit('.').next().unwrap_or(&name).to_owned()
            }
            Term::Literal(value, _) => value.to_string(),
            Term::Apply {
                selected, receiver, ..
            } => {
                let function = (self.names)(selected)?;
                let name = function.rsplit('.').next().unwrap_or(&function).to_owned();
                format!("{}.{name}", self.render_within(receiver, budget)?)
            }
            Term::Project { parent, role } => format!("{}.{role}", self.render_within(parent, budget)?),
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
                format!("{}:is({})", self.render_within(value, budget)?, (self.names)(set)?)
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
                    parts.push(format!("default = {}", self.render_within(default, budget)?));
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
