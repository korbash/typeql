//! The result of translating an expression: its SQL and what it is a fact
//! of. The identity of a fact is its base and payload; the base is static
//! unless the value may be a fact of several bases, where every alternative
//! carries its base (`ValueOp::Identity`). Values that meet (a lookup key and
//! the stored key, a probe and the groups, the operands of a comparison, the
//! parts of a union) are laid out alike: a fact of one base meeting facts of
//! several carries its base too.
use super::scope::RowsId;
use super::Planner;
use crate::semantic_plan::identity::BaseIdentity;
use crate::sql::relation::{Shape as Layout, ValueOp};
use crate::sql::{scalar::PhysicalType, Sql};

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Value {
    pub sql: Sql,
    pub shape: Shape,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Shape {
    /// A scalar, or a composite value as it is laid out.
    Plain,
    /// A fact of one base (or of a population without one, such as the
    /// values of an image): `sql` is its identity. `rows` are rows of the
    /// select whose fact it is, when it was read or found there.
    Fact {
        base: Option<BaseIdentity>,
        rows: Option<RowsId>,
    },
    /// One of several facts, each where its condition holds and null
    /// elsewhere: `sql` is the case over their identities.
    Choice(Vec<(Sql, Value)>),
    /// A tuple built here: its layout and components.
    Tuple(Layout, Vec<Value>),
    /// A fact of several bases read back from a column: its identity
    /// carries its base.
    Tagged,
}

impl Value {
    pub fn plain(sql: Sql) -> Self {
        Self {
            sql,
            shape: Shape::Plain,
        }
    }

    pub fn null() -> Self {
        Self::plain(Sql::null())
    }

    pub fn fact(sql: Sql, base: Option<BaseIdentity>, rows: Option<RowsId>) -> Self {
        Self {
            sql,
            shape: Shape::Fact { base, rows },
        }
    }

    /// The same value with its SQL rewritten (a guard, a sharing mark).
    pub fn map(self, map: impl FnOnce(Sql) -> Sql) -> Self {
        Self {
            sql: map(self.sql),
            shape: self.shape,
        }
    }

    /// The bases of the facts the value may be (empty for a value that is
    /// not a fact of a base).
    pub fn bases(&self) -> Vec<BaseIdentity> {
        let mut bases = Vec::new();
        self.collect_bases(&mut bases);
        bases
    }

    fn collect_bases(&self, bases: &mut Vec<BaseIdentity>) {
        match &self.shape {
            Shape::Fact {
                base: Some(base), ..
            } => {
                if !bases.contains(base) {
                    bases.push(base.clone());
                }
            }
            Shape::Choice(arms) => arms.iter().for_each(|(_, arm)| arm.collect_bases(bases)),
            _ => {}
        }
    }

    /// Whether the identity of the value carries its base: it may be a fact
    /// of several bases.
    pub fn tagged(&self) -> bool {
        match &self.shape {
            Shape::Tagged => true,
            // Facts of several bases, or facts among values of other kinds
            // (`Badge | Number`, `User | Unit`): the base is in the data.
            Shape::Choice(arms) => {
                let bases = self.bases().len();
                bases > 1
                    || arms.iter().any(|(_, arm)| arm.tagged())
                    || (bases == 1
                        && arms
                            .iter()
                            .any(|(_, arm)| arm.bases().is_empty() && !arm.always_null()))
            }
            Shape::Tuple(_, parts) => parts.iter().any(Value::tagged),
            _ => false,
        }
    }

    /// The components of a tuple built here.
    pub fn components(&self) -> Option<&[Value]> {
        match &self.shape {
            Shape::Tuple(_, parts) => Some(parts),
            _ => None,
        }
    }

    /// Whether the value is null on every row.
    pub fn always_null(&self) -> bool {
        always_null(&self.sql)
    }
}

impl Planner<'_> {
    /// The layout of the identity of facts of `base`.
    pub(super) fn domain_layout(&mut self, base: &BaseIdentity) -> usize {
        let Layout::Identity(domain) = self.shape(crate::formula::ValueShape::Domain(
            crate::model::FactDomain::Nominal(base.clone()),
        )) else {
            unreachable!("a domain shape is an identity");
        };
        domain
    }

    /// A choice between values: each where its condition holds, `fallback`
    /// elsewhere. Facts of several bases carry their bases.
    pub(super) fn choice(&mut self, arms: Vec<(Sql, Value)>, fallback: Value) -> Value {
        // A choice with a fact among its alternatives keeps them: a fact is
        // read on the rows where it was found, and carries its base where
        // the other alternatives are of other kinds.
        let fact = |value: &Value| {
            matches!(
                value.shape,
                Shape::Fact { .. } | Shape::Choice(_) | Shape::Tagged | Shape::Tuple(..)
            )
        };
        let facts =
            !arms.is_empty() && (fact(&fallback) || arms.iter().any(|(_, value)| fact(value)));
        if !facts {
            let sql = Sql::case(
                arms.into_iter().map(|(when, value)| (when, value.sql)),
                fallback.sql,
            );
            return Value::plain(sql);
        }
        let mut alternatives = arms;
        if !fallback.always_null() {
            alternatives.push((Sql::bool(true), fallback));
        }
        // A choice of tuples is a tuple-shaped value too. Preserve each
        // role's reference metadata, while the SQL keeps the whole tuple's
        // presence distinct from tuples with null components.
        if let Some((layout, count)) =
            alternatives
                .first()
                .and_then(|(_, value)| match &value.shape {
                    Shape::Tuple(layout, parts) => Some((*layout, parts.len())),
                    _ => None,
                })
        {
            let tuples = alternatives
                .iter()
                .map(|(when, value)| match &value.shape {
                    Shape::Tuple(other, parts) if *other == layout && parts.len() == count => {
                        Some((when, parts))
                    }
                    _ => None,
                })
                .collect::<Option<Vec<_>>>();
            if let Some(tuples) = tuples {
                let mut parts = Vec::new();
                for position in 0..count {
                    let arms = tuples
                        .iter()
                        .map(|(when, parts)| ((*when).clone(), parts[position].clone()))
                        .collect();
                    parts.push(self.choice(arms, Value::null()));
                }
                let sql = Sql::case(
                    alternatives
                        .iter()
                        .map(|(when, value)| (when.clone(), value.sql.clone())),
                    Sql::null(),
                );
                return Value {
                    sql,
                    shape: Shape::Tuple(layout, parts),
                };
            }
        }
        let choice = Value {
            sql: Sql::null(),
            shape: Shape::Choice(alternatives.clone()),
        };
        let tagged = choice.tagged();
        let mut branches = Vec::new();
        for (when, value) in &alternatives {
            branches.push((
                when.clone(),
                if tagged {
                    self.tag(value)
                } else {
                    value.sql.clone()
                },
            ));
        }
        Value {
            sql: Sql::case(branches, Sql::null()),
            shape: Shape::Choice(alternatives),
        }
    }

    /// The identity of the value carrying its base.
    pub(super) fn tag(&mut self, value: &Value) -> Sql {
        match &value.shape {
            Shape::Fact {
                base: Some(base), ..
            } if !value.always_null() => {
                let domain = self.domain_layout(base);
                Sql::value(ValueOp::Identity(domain), [value.sql.clone()])
            }
            Shape::Choice(arms) if !value.tagged() => {
                let arms = arms.clone();
                let branches = arms
                    .iter()
                    .map(|(when, arm)| (when.clone(), self.tag(arm)))
                    .collect::<Vec<_>>();
                Sql::case(branches, Sql::null())
            }
            Shape::Tuple(layout, parts) => {
                let parts = parts.clone();
                let tagged = parts.iter().map(|part| self.tag(part)).collect::<Vec<_>>();
                Sql::value(ValueOp::Product(*layout), tagged)
            }
            _ => value.sql.clone(),
        }
    }

    /// The SQL of two values that meet, laid out alike: where either may be
    /// a fact of several bases, both carry their bases.
    pub(super) fn meet(&mut self, left: &Value, right: &Value) -> (Sql, Sql) {
        let (left, right) = if left.tagged() || right.tagged() || bases_differ(left, right) {
            (self.tag(left), self.tag(right))
        } else {
            (left.sql.clone(), right.sql.clone())
        };
        alike_tuples(left, right)
    }

    /// The values of the parts of a union, laid out alike.
    pub(super) fn alike(&mut self, values: &[Value]) -> Vec<Sql> {
        if alike_tagged(values) {
            values.iter().map(|value| self.tag(value)).collect()
        } else {
            values.iter().map(|value| value.sql.clone()).collect()
        }
    }

    /// The identity of a fact where it has the base `base`: its payload, or
    /// null for a fact of another base.
    pub(super) fn payload(
        &mut self,
        value: &Value,
        base: &BaseIdentity,
        carrier: PhysicalType,
    ) -> Sql {
        match &value.shape {
            Shape::Fact {
                base: Some(own), ..
            } => {
                if own == base {
                    value.sql.clone()
                } else {
                    Sql::null()
                }
            }
            Shape::Fact { base: None, .. } | Shape::Plain if !value.tagged() => value.sql.clone(),
            // Arm by arm: the payload of each fact of that base.
            Shape::Choice(arms) => {
                let arms = arms.clone();
                let branches = arms
                    .iter()
                    .map(|(when, arm)| {
                        // An alternative that is no fact of a base (Unit) has
                        // no payload.
                        let payload = match arm.bases().is_empty() && !arm.tagged() {
                            true => Sql::null(),
                            false => self.payload(arm, base, carrier),
                        };
                        (when.clone(), payload)
                    })
                    .collect::<Vec<_>>();
                Sql::case(branches, Sql::null())
            }
            _ => {
                let domain = self.domain_layout(base);
                let tagged = self.tag(value);
                Sql::case(
                    [(
                        Sql::value(
                            ValueOp::ShapeMatches(Layout::Identity(domain)),
                            [tagged.clone()],
                        ),
                        Sql::value(
                            ValueOp::Field {
                                position: 0,
                                carrier,
                            },
                            [tagged],
                        ),
                    )],
                    Sql::null(),
                )
            }
        }
    }
}

/// A value read back from a column (`sql`) that holds the value `template`
/// was: its components and the bases of its facts, without the rows it was
/// found in. A fact of an image is a fact of its key, not a row of it.
pub(super) fn reshaped(template: &Value, sql: Sql) -> Value {
    reshaped_layout(template, sql, template.tagged())
}

fn reshaped_layout(template: &Value, sql: Sql, tagged: bool) -> Value {
    let shape = match &template.shape {
        Shape::Tuple(layout, parts) => Shape::Tuple(
            *layout,
            parts
                .iter()
                .enumerate()
                .map(|(position, part)| {
                    let carrier = if tagged && !part.bases().is_empty() {
                        PhysicalType::Variant
                    } else {
                        part.sql.physical()
                    };
                    reshaped_layout(
                        part,
                        Sql::value(ValueOp::Field { position, carrier }, [sql.clone()]),
                        tagged,
                    )
                })
                .collect(),
        ),
        Shape::Choice(_) if !tagged && template.bases().len() == 1 => Shape::Fact {
            base: template.bases().pop(),
            rows: None,
        },
        Shape::Fact { base: Some(_), .. } if tagged => Shape::Tagged,
        Shape::Fact { base, .. } => Shape::Fact {
            base: base.clone(),
            rows: None,
        },
        _ if template.tagged() => Shape::Tagged,
        _ => Shape::Plain,
    };
    // An untagged value of no base is the fact of the image itself.
    let shape = match shape {
        Shape::Plain => Shape::Fact {
            base: None,
            rows: None,
        },
        shape => shape,
    };
    Value { sql, shape }
}

/// Whether `value` is missing (`negated`: present): for a choice of facts
/// of several bases, whether the fact of the alternative taken is (its
/// tagged layout need not be read).
pub(super) fn missing(value: &Value, negated: bool) -> Sql {
    match &value.shape {
        Shape::Choice(arms) if value.tagged() => Sql::case(
            arms.iter()
                .map(|(when, arm)| (when.clone(), missing(arm, negated))),
            Sql::bool(!negated),
        ),
        _ => value.sql.clone().is_null(negated),
    }
}

impl Planner<'_> {
    /// Whether a fact (of several bases) has the base `base`: never null.
    pub(super) fn of_base(&mut self, value: &Value, base: &BaseIdentity) -> Sql {
        match &value.shape {
            Shape::Fact {
                base: Some(own), ..
            } => match own == base {
                true => value.sql.clone().is_null(true),
                false => Sql::bool(false),
            },
            Shape::Choice(arms) => {
                let arms = arms.clone();
                let branches = arms
                    .iter()
                    .map(|(when, arm)| (when.clone(), self.of_base(arm, base)))
                    .collect::<Vec<_>>();
                Sql::case(branches, Sql::bool(false))
            }
            Shape::Tagged => {
                let domain = self.domain_layout(base);
                Sql::value(
                    ValueOp::ShapeMatches(Layout::Identity(domain)),
                    [value.sql.clone()],
                )
            }
            _ => Sql::bool(false),
        }
    }
}

/// Two tuples of one static type laid out with the product shape of the
/// right one: the roles
/// of a tuple are a static part of its type, not data, so a tuple read back
/// from stored fields and one built with named roles meet component by
/// component.
fn alike_tuples(left: Sql, right: Sql) -> (Sql, Sql) {
    fn product(value: &Sql) -> Option<(Layout, Vec<Sql>)> {
        use crate::sql::relation::Expression;
        match super::values::unshared(value).0.as_ref() {
            Expression::Value(ValueOp::Product(shape @ Layout::Product { .. }), parts) => {
                Some((*shape, parts.clone()))
            }
            Expression::Value(ValueOp::Scalar { .. }, parts) => product(&parts[0]),
            _ => None,
        }
    }
    let (Some((_, left_parts)), Some((right_shape, right_parts))) =
        (product(&left), product(&right))
    else {
        return (left, right);
    };
    if left_parts.len() != right_parts.len() {
        return (left, right);
    }
    // The right value is the stored one (a lookup's target, the groups of a
    // stage): the left takes its shape.
    let shape = right_shape;
    let mut lefts = Vec::new();
    let mut rights = Vec::new();
    for (left, right) in left_parts.into_iter().zip(right_parts) {
        let (left, right) = alike_tuples(left, right);
        lefts.push(left);
        rights.push(right);
    }
    (
        Sql::value(ValueOp::Product(shape), lefts),
        Sql::value(ValueOp::Product(shape), rights),
    )
}

/// Whether the values of the parts of a union carry their bases when laid
/// out alike: facts of several bases.
pub(super) fn alike_tagged(values: &[Value]) -> bool {
    let mut bases = Vec::new();
    for value in values {
        for base in value.bases() {
            if !bases.contains(&base) {
                bases.push(base);
            }
        }
    }
    bases.len() > 1 || values.iter().any(Value::tagged)
}

/// Whether two values are facts of different bases: equal payloads are
/// different facts.
pub(super) fn bases_differ(left: &Value, right: &Value) -> bool {
    let (left, right) = (left.bases(), right.bases());
    !left.is_empty()
        && !right.is_empty()
        && left
            .iter()
            .chain(&right)
            .any(|base| !left.contains(base) || !right.contains(base))
}

/// Whether a value is null on every row.
pub(super) fn always_null(value: &Sql) -> bool {
    use crate::sql::relation::Expression;
    match value.0.as_ref() {
        Expression::Shared(_, inner) => always_null(inner),
        Expression::Value(ValueOp::Scalar { .. }, parts) => always_null(&parts[0]),
        // A choice all of whose results are null.
        Expression::Value(ValueOp::Case, arms) if !arms.is_empty() => arms
            .iter()
            .skip(1)
            .step_by(2)
            .chain(arms.last())
            .all(always_null),
        _ => value.is_literal_null(),
    }
}

/// Whether a value may fail on some rows: it may raise and reads a column (a
/// value of literals fails on every row or on none).
pub(super) fn row_may_raise(value: &Sql) -> bool {
    use crate::sql::relation::Expression;
    if !value.may_raise() {
        return false;
    }
    let children: Vec<&Sql> = match value.0.as_ref() {
        // A conversion under its own guard fails only where its operand does.
        Expression::Value(ValueOp::Cast(_), children) if children.len() == 2 => {
            return row_may_raise(&children[0]);
        }
        Expression::Native(_, children) | Expression::Value(_, children) => {
            children.iter().collect()
        }
        Expression::Alias { value, .. }
        | Expression::Shared(_, value)
        | Expression::GroupAggregate(value) => {
            vec![value]
        }
        // A found column fails only where the key of its lookup does.
        Expression::Found(lookup, _) => {
            let mut fails = false;
            lookup.visit_probes(&mut |probe| fails |= row_may_raise(probe));
            return fails;
        }
        _ => Vec::new(),
    };
    if children.iter().any(|child| child.may_raise()) {
        return children.into_iter().any(row_may_raise);
    }
    // The failing operation is this node: it fails per row only when it reads
    // a column.
    let mut columns = 0;
    value.visit_columns(&mut |_| columns += 1);
    columns > 0
}

/// Whether a value is a flat total test (architecture §3.10, «Охрана»): a
/// comparison of one column with literals, possibly with a null default,
/// which is cheaper to repeat than to compute once in a stage.
pub(super) fn flat_test(value: &Sql) -> bool {
    use crate::sql::relation::Expression;
    fn leaf(value: &Sql) -> bool {
        match value.0.as_ref() {
            Expression::Value(ValueOp::Scalar { .. }, parts) => leaf(&parts[0]),
            Expression::Column(_) | Expression::Literal(_) => true,
            _ => false,
        }
    }
    fn compare(value: &Sql) -> bool {
        match value.0.as_ref() {
            Expression::Value(ValueOp::Scalar { .. }, parts) => compare(&parts[0]),
            // A boolean test compared with a literal is that test.
            Expression::Value(ValueOp::Equal(_), parts) => {
                parts.iter().all(|part| leaf(part) || compare(part))
            }
            Expression::Native(crate::sql::relation::NativeOp::Binary { .. }, parts) => {
                parts.iter().all(leaf)
            }
            _ => false,
        }
    }
    match value.0.as_ref() {
        Expression::Value(ValueOp::Scalar { .. }, parts) => flat_test(&parts[0]),
        Expression::Value(ValueOp::Coalesce, parts)
        | Expression::Native(crate::sql::relation::NativeOp::Coalesce, parts) => {
            matches!(parts.as_slice(), [test, default] if compare(test) && default.is_nonnull_literal())
        }
        _ => compare(value),
    }
}

/// Whether the value reads no column of any row.
pub(super) fn constant(value: &Sql) -> bool {
    let mut columns = 0;
    value.visit_columns(&mut |_| columns += 1);
    columns == 0 && !value.reads_lookup()
}
