//! Saved inputs for the same semantic operation bodies as declaration calls.
//! No Lua, storage lookups, current name lookups or persistent scratch metadata.
use super::{
    values::{Completed, ExpressionPlan, MetricPlan, MetricType, Source, StaticType, Value},
    Expr, LiteralKind, Operand, Type,
};
#[cfg(test)]
use crate::formula::ExpressionKind;
use crate::{
    formula::{Expression, Operator},
    operations::Evaluation,
    storage::{
        cell_operation::{self, Method, Operation},
        CellFormula, CellId, CellInput,
    },
};
use std::collections::BTreeMap;
type Result<T> = std::result::Result<T, crate::CoreError>;
mod aggregate;
mod application;
mod basic;
mod case;
mod declarations;
mod implementation;
mod inference;
mod membership;
mod metric_family;
mod name_cycles;
mod product;
mod scopes;
mod selection;
mod support;
mod top;
mod union;
mod window;

#[cfg(test)]
pub(crate) use selection::NameConflict;
pub(crate) use selection::{NameBinding, Selection, SelectionCondition};
pub(crate) struct Evaluator {
    builtins: BTreeMap<String, Type>,
}
struct Input {
    cell: CellId,
    formula: CellFormula,
    value: Completed,
}
fn metric(input: &Input) -> Result<(&MetricPlan, &MetricType)> {
    match (&input.value.value, &input.value.r#type) {
        (Value::Metric(plan), StaticType::Metric(dtype)) => Ok((plan, dtype)),
        _ => Err("binary operation requires a metric".into()),
    }
}
impl Evaluator {
    pub(crate) fn new(types: &BTreeMap<String, Type>) -> Result<Self> {
        Ok(Self {
            builtins: types.clone(),
        })
    }
    pub(crate) fn evaluate(
        &mut self,
        formula: &CellFormula,
        mut fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        use Operation::*;
        let value = match &formula.operation {
            Defined | Witness => self.support(formula, &mut fetch),
            GroupKey(role) => self.group_key(formula, role, &mut fetch),
            ImplementationRead(_) | ImplementationColumn(_) => {
                self.implementation(formula, &mut fetch)
            }
            Error(cause) => Completed::new(Value::Error(cause.clone().into()), StaticType::Error),
            OneOf => self.union(formula, &mut fetch),
            Case => self.case(formula, &mut fetch),
            Binary { operator, operands } => self.binary(formula, *operator, operands, &mut fetch),
            Product {
                pair,
                named,
                fields,
            } => self.product(formula, *pair, *named, fields, &mut fetch),
            GroupPopulation(by) => self.group_population(formula, by, &mut fetch),
            CubeLevel => self.cube_level(formula, &mut fetch),
            Call { method, arguments } => match method.evaluator() {
                Evaluation::Aggregate => self.aggregate(formula, *method, arguments, &mut fetch),
                Evaluation::Cube => self.cube_key(formula, arguments, &mut fetch),
                Evaluation::Membership => {
                    self.membership_call(formula, *method == Method::IsNot, arguments, &mut fetch)
                }
                Evaluation::Parameter => self.parameter(formula, arguments, &mut fetch),
                Evaluation::Apply => self.application_call(formula, arguments, &mut fetch),
                Evaluation::Lookup => self.lookup_call(formula, *method, arguments, &mut fetch),
                Evaluation::Window => self.window(formula, *method, arguments, &mut fetch),
                Evaluation::Top => self.top(formula, arguments, &mut fetch),
                Evaluation::Case => Err(crate::CoreError::Internal(
                    "case uses a separate formula recipe".into(),
                )),
                Evaluation::Basic(_) => self.basic(formula, Some(*method), arguments, &mut fetch),
            },
            Unary(_) => self.basic(formula, None, &[], &mut fetch),
            MetricFamily { key, groups } => {
                self.metric_family(formula, key, groups.as_ref(), &mut fetch)
            }
            Scope(_)
            | Member(_)
            | Interface(_)
            | NamedValue { .. }
            | Set(_)
            | SetExpression { .. }
            | Dimension { .. }
            | SourceField { .. }
            | Literal(_)
            | TypedLiteral { .. }
            | Formula { .. }
            | LiftLiteral
            | Namespace(_)
            | CodeExport(_)
            | Composition(_) => self.declaration(formula, &mut fetch),
            #[cfg(test)]
            Fixture(operation, _) => {
                return Err(crate::CoreError::Internal(format!(
                    "cell operation {operation} has no saved evaluator"
                )))
            }
        };
        let value = match value {
            Err(crate::CoreError::Invalid(cause)) => {
                Completed::new(Value::Error(cause.into()), StaticType::Error)?
            }
            Err(crate::CoreError::Semantic(error)) => {
                Completed::new(Value::Error(error), StaticType::Error)?
            }
            other => other?,
        };
        value.validate_inputs(formula)?;
        Ok(value)
    }
    fn binary(
        &mut self,
        formula: &CellFormula,
        operator: Operator,
        literals: &[Option<cell_operation::Scalar>; 2],
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        use crate::temporal::Builtins;
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            let CellInput::Cell(cell) = input else {
                continue;
            };
            let (input_formula, value) = fetch(cell)?;
            value.validate_inputs(&input_formula)?;
            if let Value::Error(cause) = &value.value {
                return Completed::new(Value::Error(cause.clone()), StaticType::Error);
            }
            inputs.push(Input {
                cell: cell.clone(),
                formula: input_formula,
                value,
            });
        }
        let first_type = inputs
            .iter()
            .find_map(|input| metric(input).ok().map(|(_, dtype)| dtype))
            .ok_or("binary operation requires a metric")?;
        let null = self.builtins.require("Null")?;
        let first_result = first_type.result.clone();
        let expected = crate::semantics::scalar(&first_result, null, false)?.dtype;
        let mut next = inputs.iter();
        let mut operands = Vec::new();
        for literal in literals {
            let Some(literal) = literal else {
                let input = next.next().ok_or_else(|| {
                    crate::CoreError::Internal("binary formula lost a cell operand".into())
                })?;
                operands.push(self.basic_input(input, fetch)?.value);
                continue;
            };
            {
                let kind = literal.kind;
                let value = &literal.value;
                let plan = super::binary_literal(kind, value, &expected, &self.builtins)?;
                let carrier = self.builtins.require(kind.builtin())?;
                let dtype = if matches!(kind, LiteralKind::Null) {
                    carrier.to_owned()
                } else {
                    carrier.literal(value)?
                };
                let arg = plan.plan;
                operands.push(Operand {
                    expression: arg,

                    dtype: plan.dtype,
                    value_type: dtype,
                    shape: crate::model::MetricShape::Scalar,
                    nullable: plan.nullable,
                    source: Source::Unit,
                    source_key: Source::Unit.comparison_key()?,
                    parameter: false,
                    literal: true,
                    literal_integral: None,
                });
            }
        }
        if next.next().is_some() {
            return Err(crate::CoreError::Internal(
                "binary formula has extra cell operands".into(),
            ));
        }
        let mut operands = operands.into_iter();
        let result = super::binary(
            operator,
            operands.next().unwrap(),
            operands.next().unwrap(),
            &self.builtins,
        )?;
        let scalar = crate::semantics::scalar(&result.returns, null, result.nullable)?;
        let domain = match &result.source {
            Source::Input(id) => metric(
                inputs
                    .iter()
                    .find(|i| i.cell == *id)
                    .ok_or("binary source is not an input")?,
            )?
            .1
            .domain
            .clone(),
            Source::Unit => first_type.domain.clone(),
            _ => {
                return Err(crate::CoreError::Internal(
                    "binary produced an undeclared source".into(),
                ))
            }
        };
        let properties =
            inferred_properties(crate::model::MetricShape::Scalar, scalar.nullable, &inputs);
        let value = MetricPlan {
            shape: crate::model::MetricShape::Scalar,
            source: result.source,
            expression: result.expression,

            properties,
            unique: false,
        };
        Completed::new(
            Value::Metric(value),
            StaticType::Metric(MetricType {
                domain,
                result: scalar.returns,
            }),
        )
    }
}

fn inferred_properties<'a>(
    shape: crate::model::MetricShape,
    nullable: bool,
    inputs: impl IntoIterator<Item = &'a Input>,
) -> crate::metric_properties::Properties {
    use crate::metric_properties::{infer_properties, PropertyDeclaration};
    let parents = inputs
        .into_iter()
        .filter_map(|input| metric(input).ok().map(|(plan, _)| plan.parent_properties()))
        .collect::<Vec<_>>();
    infer_properties(
        PropertyDeclaration {
            shape,
            nullable: Some(nullable),
            explicit_returns: false,
            unused: false,
            unused_origins: None,
            name: None,
        },
        &parents,
    )
}

#[cfg(test)]
mod tests {
    mod aggregate;
    mod application;
    mod case;
    mod dates;
    mod dimension_product;
    mod membership;
    mod projection;
    mod sql_fixture;
    mod union;
    use super::*;
    use crate::storage::cell_operation::{
        Argument as Syntax, Component, Datum, FieldKind, Member, Scalar,
    };
    use crate::{formula::Metadata, metric_properties::Properties, semantic_plan::values::SetPlan};
    use serde_json::{json, Value as Json};
    fn setup() -> (BTreeMap<String, Type>, Type) {
        use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind as K, NominalDeclKey};
        let mut types: BTreeMap<String, Type> = [
            K::Number,
            K::String,
            K::Bool,
            K::Null,
            K::Unit,
            K::Time,
            K::Duration,
            K::CalendarDuration,
        ]
        .into_iter()
        .map(|kind| (kind.name().into(), Type::builtin(kind)))
        .collect();
        let integer = Type::refined(types["Number"].clone(), crate::sets::Predicate::Integer);
        types.insert("Integer".into(), integer);
        let item = Type::Base(BaseIdentity::Declared(NominalDeclKey {
            namespace: "demo".into(),
            name: "Item".into(),
        }));
        (types, item)
    }
    type Cells = BTreeMap<CellId, (CellFormula, Completed)>;
    fn file_selection(
        cells: &mut Cells,
        receiver: &CellId,
        name: Option<&str>,
        method: Option<&str>,
        imports: Vec<crate::scope::Import>,
    ) -> (CellFormula, crate::storage::CellNameKey, CellId) {
        let key = crate::storage::CellNameKey::FileScope("fixture.lua".into());
        let scope = crate::scope::FileScope { imports };
        let cell = insert(
            cells,
            CellFormula {
                operation: Operation::Scope(scope.clone()),
                inputs: vec![],
            },
            Completed::new(Value::Scope(scope), StaticType::Scope).unwrap(),
        );
        let access = cell_operation::AccessScope {
            key: key.clone(),
            qualified: false,
        };
        let operation = if method.is_some() {
            Operation::Interface(cell_operation::Interface {
                name: name.map(str::to_owned),
                ..cell_operation::Interface::new(access)
            })
        } else {
            Operation::Member(cell_operation::Member {
                name: name.map(str::to_owned),
                scope: Some(access),
                ..Default::default()
            })
        };
        (
            CellFormula {
                operation,
                inputs: vec![
                    CellInput::Cell(receiver.clone()),
                    CellInput::Cell(cell.clone()),
                    CellInput::Name(key.clone()),
                ],
            },
            key,
            cell,
        )
    }
    fn imported(namespace: &str) -> crate::scope::Import {
        crate::scope::Import {
            namespace: namespace.into(),
            views: vec![],
        }
    }
    fn name_rows(
        key: &crate::storage::CellNameKey,
        bindings: &BTreeMap<crate::storage::CellNameKey, Vec<CellId>>,
    ) -> Vec<(crate::storage::CellNameKey, CellId)> {
        use crate::storage::CellNameKey;
        if let CellNameKey::NamespaceMembers { namespace } = key {
            bindings
                .iter()
                .filter(|(key, _)| key.member().is_some_and(|(scope, _)| scope == namespace))
                .flat_map(|(key, cells)| cells.iter().map(|cell| (key.clone(), *cell)))
                .collect()
        } else {
            bindings
                .get(key)
                .into_iter()
                .flatten()
                .map(|cell| (key.clone(), *cell))
                .collect()
        }
    }

    fn insert(cells: &mut Cells, formula: CellFormula, value: Completed) -> CellId {
        value.validate_inputs(&formula).unwrap();
        let id = formula.id().unwrap();
        cells.insert(id.clone(), (formula, value));
        id
    }
    fn domain(cells: &mut Cells, dtype: &Type) -> CellId {
        insert(
            cells,
            CellFormula {
                operation: Operation::Dimension {
                    declaration: crate::semantic_plan::identity::NominalDeclKey {
                        namespace: "demo".into(),
                        name: "Item".into(),
                    },
                    identity: None,
                },
                inputs: vec![],
            },
            Completed::new(
                Value::Set {
                    plan: SetPlan::Static(dtype.clone()),
                    source: Some(Source::Nominal {
                        domain: dtype.clone(),
                    }),
                },
                StaticType::Set(dtype.clone()),
            )
            .unwrap(),
        )
    }
    fn constant(
        cells: &mut Cells,
        domain: &CellId,
        domain_type: &Type,
        returns: &Type,
        value: i64,
    ) -> CellId {
        let expression = Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Literal {
                value: value.into(),
            },
        }));
        insert(
            cells,
            CellFormula {
                operation: Operation::Fixture(
                    "constant-metric".into(),
                    Datum::from(json!({"value":value,"returns":"Integer"})),
                ),
                inputs: vec![CellInput::Cell(domain.clone())],
            },
            Completed::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source: Source::Input(domain.clone()),

                    expression,
                    properties: Properties {
                        nullable: false,
                        unused: false,
                        unused_origins: None,
                    },
                    unique: false,
                }),
                StaticType::Metric(MetricType {
                    domain: domain_type.clone(),
                    result: returns.clone(),
                }),
            )
            .unwrap(),
        )
    }
    fn add(a: &CellId, b: &CellId) -> CellFormula {
        CellFormula {
            operation: Operation::Binary {
                operator: crate::formula::Operator::Add,
                operands: [None, None],
            },
            inputs: vec![CellInput::Cell(a.clone()), CellInput::Cell(b.clone())],
        }
    }
    fn evaluate(evaluator: &mut Evaluator, formula: &CellFormula, cells: &Cells) -> Completed {
        evaluator
            .evaluate(formula, |id| {
                cells
                    .get(id)
                    .cloned()
                    .ok_or_else(|| crate::CoreError::Internal("missing test cell".into()))
            })
            .unwrap()
    }
    #[test]
    fn saved_product_error_without_an_explicit_return_type_remains_selectable() {
        let (types, item) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &item);
        let cause = "product components must have the same source";
        let body = insert(
            &mut cells,
            CellFormula {
                operation: Operation::Product {
                    pair: false,
                    named: false,
                    fields: vec![],
                },
                inputs: vec![],
            },
            Completed::new(Value::Error(cause.into()), StaticType::Error).unwrap(),
        );
        let declaration = CellFormula {
            operation: Operation::Formula {
                unique: false,
                cube_measure: false,
            },
            inputs: vec![CellInput::Cell(domain.clone()), CellInput::Cell(body)],
        };
        let error = evaluate(&mut evaluator, &declaration, &cells);
        let declaration = insert(&mut cells, declaration, error);
        let key = crate::storage::CellNameKey::object("demo", "broken");
        let optional = item.union(&types["Null"]).unwrap();
        let receiver = insert(
            &mut cells,
            CellFormula {
                operation: Operation::Fixture("test-optional-domain".into(), Datum::Null),
                inputs: vec![],
            },
            Completed::new(
                Value::Set {
                    plan: SetPlan::Static(optional.clone()),
                    source: None,
                },
                StaticType::Set(optional),
            )
            .unwrap(),
        );
        for operation in ["member", "lookup-read"] {
            let (formula, scope_key, scope_cell) = file_selection(
                &mut cells,
                &receiver,
                Some("broken"),
                (operation == "lookup-read").then_some("interface"),
                vec![imported("demo")],
            );
            let bindings = BTreeMap::from([
                (key.clone(), vec![declaration.clone()]),
                (scope_key, vec![scope_cell]),
            ]);
            let selected = evaluator
                .select(
                    &formula,
                    |key| Ok(name_rows(key, &bindings)),
                    |id| Ok(cells[id].clone()),
                )
                .unwrap();
            assert!(selected
                .inputs
                .contains(&CellInput::Cell(declaration.clone())));
            let value = evaluate(&mut evaluator, &selected, &cells);
            if operation == "member" {
                assert!(matches!(value.value,Value::Error(message)if message==cause));
            } else {
                assert!(
                    matches!(value.value,Value::Composition{members,..}if members==vec![("broken".into(),declaration.clone())])
                );
            }
        }
    }
    #[test]
    fn saved_product_source_guards_and_error_repair_keep_the_original_formula() {
        use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
        let (types, item) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let a = domain(&mut cells, &item);
        let first = constant(&mut cells, &a, &item, &types["Number"], 3);
        let other = Type::Base(BaseIdentity::Declared(NominalDeclKey {
            namespace: "demo".into(),
            name: "Other".into(),
        }));
        let b = insert(
            &mut cells,
            CellFormula {
                operation: Operation::Fixture("other-domain".into(), Datum::String("Other".into())),
                inputs: vec![],
            },
            Completed::new(
                Value::Set {
                    plan: SetPlan::Static(other.clone()),
                    source: Some(Source::Nominal {
                        domain: other.clone(),
                    }),
                },
                StaticType::Set(other.clone()),
            )
            .unwrap(),
        );
        let unrelated = constant(&mut cells, &b, &other, &types["Number"], 5);
        let make = |right| CellFormula {
            operation: Operation::Product {
                pair: false,
                named: false,
                fields: vec![
                    Component {
                        name: None,
                        value: Syntax::Input(0),
                    },
                    Component {
                        name: None,
                        value: Syntax::Input(1),
                    },
                ],
            },
            inputs: vec![CellInput::Cell(first.clone()), CellInput::Cell(right)],
        };
        let invalid = make(unrelated);
        let rejected = evaluate(&mut evaluator, &invalid, &cells);
        let Value::Error(cause) = &rejected.value else {
            panic!("{rejected:?}")
        };
        assert!(cause.contains("same source"));
        let bad = insert(&mut cells, invalid.clone(), rejected.clone());
        let dependent = CellFormula {
            operation: Operation::Product {
                pair: true,
                named: false,
                fields: vec![
                    Component {
                        name: None,
                        value: Syntax::Input(0),
                    },
                    Component {
                        name: None,
                        value: Syntax::Scalar(Scalar {
                            kind: LiteralKind::Number,
                            value: Datum::Integer(0),
                        }),
                    },
                ],
            },
            inputs: vec![CellInput::Cell(bad)],
        };
        let inherited = evaluate(&mut evaluator, &dependent, &cells);
        assert_eq!(
            crate::storage::canonical_key(&inherited).unwrap(),
            crate::storage::canonical_key(&rejected).unwrap()
        );
        let good = constant(&mut cells, &a, &item, &types["Integer"], 7);
        let repaired = make(good);
        assert_eq!(invalid.operation, repaired.operation);
        assert_ne!(invalid.id().unwrap(), repaired.id().unwrap());
        let result = evaluate(&mut evaluator, &repaired, &cells);
        let StaticType::Metric(dtype) = &result.r#type else {
            panic!("{result:?}")
        };
        assert_eq!(
            crate::storage::canonical_key(&dtype.domain).unwrap(),
            crate::storage::canonical_key(&item).unwrap()
        );
        result.validate_inputs(&repaired).unwrap();
        let mut pair = repaired.clone();
        let Operation::Product { pair: shape, .. } = &mut pair.operation else {
            panic!("product")
        };
        *shape = true;
        assert_ne!(repaired.id().unwrap(), pair.id().unwrap());
        assert!(
            matches!(evaluate(&mut evaluator,&pair,&cells).value,Value::Metric(plan) if matches!(plan.shape, crate::model::MetricShape::Pair { components: 2, .. }))
        );
        let mut named = repaired.clone();
        let Operation::Product {
            named: is_named,
            fields,
            ..
        } = &mut named.operation
        else {
            panic!("product")
        };
        *is_named = true;
        for field in fields {
            field.name = Some("a".into());
        }
        assert!(
            matches!(evaluate(&mut evaluator,&named,&cells).value,Value::Error(cause) if cause.contains("duplicate"))
        );
    }
    #[test]
    fn saved_product_preserves_exact_literals_and_ordered_shape() {
        let (types, _) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let formula = CellFormula {
            operation: Operation::Product {
                pair: false,
                named: true,
                fields: vec![
                    Component {
                        name: Some("amount".into()),
                        value: Syntax::Scalar(Scalar {
                            kind: LiteralKind::Number,
                            value: Datum::Integer(0),
                        }),
                    },
                    Component {
                        name: Some("flag".into()),
                        value: Syntax::Scalar(Scalar {
                            kind: LiteralKind::Boolean,
                            value: Datum::Boolean(false),
                        }),
                    },
                    Component {
                        name: Some("note".into()),
                        value: Syntax::Scalar(Scalar {
                            kind: LiteralKind::String,
                            value: Datum::String("".into()),
                        }),
                    },
                ],
            },
            inputs: vec![],
        };
        let result = evaluate(&mut evaluator, &formula, &Cells::new());
        let StaticType::Metric(dtype) = &result.r#type else {
            panic!("{result:?}")
        };
        let key = dtype.result.clone();
        let Some(crate::sets::Node::Product { fields, .. }) = key.set_node() else {
            panic!("product")
        };
        assert_eq!(
            fields
                .iter()
                .map(|field| field.name.as_str())
                .collect::<Vec<_>>(),
            vec!["amount", "flag", "note"]
        );
        let Value::Metric(plan) = &result.value else {
            panic!("metric")
        };
        assert!(matches!(plan.source, Source::Unit));
        assert!(!plan.properties.nullable);
        result.validate_inputs(&formula).unwrap();
        let mut other = formula.clone();
        let Operation::Product { fields, .. } = &mut other.operation else {
            panic!("product")
        };
        let cell_operation::Argument::Scalar(scalar) = &mut fields[1].value else {
            panic!("scalar")
        };
        scalar.value = cell_operation::Datum::Boolean(true);
        assert_ne!(formula.id().unwrap(), other.id().unwrap());
        assert_ne!(
            result.type_hash,
            evaluate(&mut evaluator, &other, &Cells::new()).type_hash
        );
    }
    #[test]
    fn coalesce_null_fallback_retains_domain_and_distinct_formula_hashes() {
        use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        for (value, kind, carrier) in [
            (json!(0), LiteralKind::Number, "Number"),
            (json!(false), LiteralKind::Boolean, "Bool"),
            (json!(""), LiteralKind::String, "String"),
        ] {
            let null_expr = Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Null {},
            }));
            let null = insert(
                &mut cells,
                CellFormula {
                    operation: Operation::Fixture(
                        "test-null".into(),
                        Datum::from(json!({"carrier":carrier})),
                    ),
                    inputs: vec![CellInput::Cell(domain.clone())],
                },
                Completed::new(
                    Value::Metric(MetricPlan {
                        shape: crate::model::MetricShape::Scalar,
                        source: Source::Input(domain.clone()),
                        expression: null_expr,
                        properties: Properties {
                            nullable: true,
                            unused: false,
                            unused_origins: None,
                        },
                        unique: false,
                    }),
                    StaticType::Metric(MetricType {
                        domain: dtype.clone(),
                        result: types["Null"].clone(),
                    }),
                )
                .unwrap(),
            );
            let formula = CellFormula {
                operation: Operation::Call {
                    method: Method::Coalesce,
                    arguments: vec![Syntax::Scalar(Scalar {
                        kind,
                        value: Datum::from(json!(value)),
                    })],
                },
                inputs: vec![CellInput::Cell(null)],
            };
            let result = evaluate(&mut evaluator, &formula, &cells);
            let StaticType::Metric(t) = &result.r#type else {
                panic!("{result:?}")
            };
            assert_eq!(
                crate::storage::canonical_key(&t.domain).unwrap(),
                crate::storage::canonical_key(&dtype).unwrap()
            );
            let actual = t.result.clone();
            let expected = evaluator.builtins[carrier]
                .literal(&value.clone().into())
                .unwrap();
            assert!(actual.subtype(&expected).unwrap() && expected.subtype(&actual).unwrap());
            let Value::Metric(plan) = &result.value else {
                panic!("metric")
            };
            assert!(!plan.properties.nullable);
            let formula_id = formula.id().unwrap();
            let type_hash = result.type_hash.clone();
            let total = insert(&mut cells, formula.clone(), result);
            let compile = |table: &str| {
                let graph = sql_fixture::dimension(&cells, &total, "fallback", |_, _| {
                    serde_json::from_value::<crate::model::Relation>(json!({
                        "id":0,"tag":"table","name":"items","table":table,"schema":[]
                    }))
                    .unwrap()
                })
                .unwrap();
                crate::sql::compile_graph(graph).unwrap().sql
            };
            assert_ne!(compile("one.items"), compile("two.items"));
            assert_eq!(cells[&total].0.id().unwrap(), formula_id);
            assert_eq!(
                cells[&total].1.type_hash, type_hash,
                "physical binding cannot decide logical coalesce type"
            );
            for (receiver_type, is_null) in [
                (types["Null"].clone(), true),
                (
                    Type::Base(BaseIdentity::Declared(NominalDeclKey {
                        namespace: "demo".into(),
                        name: "Outside".into(),
                    })),
                    false,
                ),
            ] {
                let receiver = insert(
                    &mut cells,
                    CellFormula {
                        operation: Operation::Fixture(
                            "test-receiver".into(),
                            Datum::from(json!({"type":receiver_type})),
                        ),
                        inputs: vec![],
                    },
                    Completed::new(
                        Value::Set {
                            plan: SetPlan::Static(receiver_type.clone()),
                            source: Some(Source::Nominal {
                                domain: receiver_type.clone(),
                            }),
                        },
                        StaticType::Set(receiver_type.clone()),
                    )
                    .unwrap(),
                );
                let application = CellFormula {
                    operation: Operation::Member(Member::default()),
                    inputs: vec![CellInput::Cell(receiver), CellInput::Cell(total.clone())],
                };
                let applied = evaluate(&mut evaluator, &application, &cells);
                if !is_null {
                    assert!(
                        matches!(applied.value,Value::Error(cause) if cause.contains("not applicable to receiver domain"))
                    );
                    continue;
                }
                let StaticType::Metric(t) = applied.r#type else {
                    panic!("applied metric")
                };
                let actual = t.result.clone();
                let null = evaluator.builtins["Null"].clone();
                assert!(actual.subtype(&null).unwrap() && null.subtype(&actual).unwrap());
            }
            let different = CellFormula {
                operation: Operation::Call {
                    method: Method::Coalesce,
                    arguments: vec![
                        Syntax::Scalar(Scalar {
                            kind,
                            value: Datum::from(json!(value)),
                        }),
                        Syntax::NULL,
                    ],
                },
                ..formula
            };
            assert_ne!(
                different.id().unwrap(),
                formula_id,
                "ordered input/literals enter CellId even with the same inferred result"
            );
        }
    }
    #[test]
    fn saved_conditionals_preserve_false_zero_empty_and_null_else_paths() {
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        for condition in [json!(true), json!(false), json!(null)] {
            for (value, kind, carrier) in [
                (json!(0), LiteralKind::Number, "Number"),
                (json!(false), LiteralKind::Boolean, "Bool"),
                (json!(""), LiteralKind::String, "String"),
            ] {
                let expression = Expr::Node(Box::new(if condition.is_null() {
                    Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Null {},
                    }
                } else {
                    Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Literal {
                            value: condition.clone().into(),
                        },
                    }
                }));
                let flag = insert(
                    &mut cells,
                    CellFormula {
                        operation: Operation::Fixture(
                            "test-condition".into(),
                            Datum::from(condition.clone()),
                        ),
                        inputs: vec![CellInput::Cell(domain.clone())],
                    },
                    Completed::new(
                        Value::Metric(MetricPlan {
                            shape: crate::model::MetricShape::Scalar,
                            source: Source::Input(domain.clone()),
                            expression,
                            properties: Properties {
                                nullable: condition.is_null(),
                                unused: false,
                                unused_origins: None,
                            },
                            unique: false,
                        }),
                        StaticType::Metric(MetricType {
                            domain: dtype.clone(),
                            result: types[if condition.is_null() { "Null" } else { "Bool" }]
                                .clone(),
                        }),
                    )
                    .unwrap(),
                );
                let expression = Expr::Node(Box::new(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Literal {
                        value: value.clone().into(),
                    },
                }));
                let data = insert(
                    &mut cells,
                    CellFormula {
                        operation: Operation::Fixture(
                            "test-data".into(),
                            Datum::from(value.clone()),
                        ),
                        inputs: vec![CellInput::Cell(domain.clone())],
                    },
                    Completed::new(
                        Value::Metric(MetricPlan {
                            shape: crate::model::MetricShape::Scalar,
                            source: Source::Input(domain.clone()),
                            expression,
                            properties: Properties {
                                nullable: false,
                                unused: false,
                                unused_origins: None,
                            },
                            unique: false,
                        }),
                        StaticType::Metric(MetricType {
                            domain: dtype.clone(),
                            result: types[carrier].clone(),
                        }),
                    )
                    .unwrap(),
                );
                for formula in [
                    CellFormula {
                        operation: Operation::Call {
                            method: Method::Choose,
                            arguments: vec![
                                Syntax::Scalar(Scalar {
                                    kind,
                                    value: Datum::from(json!(value)),
                                }),
                                Syntax::NULL,
                            ],
                        },
                        inputs: vec![CellInput::Cell(flag.clone())],
                    },
                    CellFormula {
                        operation: Operation::Call {
                            method: Method::Choose,
                            arguments: vec![Syntax::Input(1), Syntax::NULL],
                        },
                        inputs: vec![CellInput::Cell(flag), CellInput::Cell(data)],
                    },
                ] {
                    let result = evaluate(&mut evaluator, &formula, &cells);
                    let StaticType::Metric(t) = &result.r#type else {
                        panic!("{result:?}")
                    };
                    assert_eq!(
                        crate::storage::canonical_key(&t.domain).unwrap(),
                        crate::storage::canonical_key(&dtype).unwrap()
                    );
                    let actual = t.result.clone();
                    assert_eq!(
                        crate::membership::accepts(
                            &actual,
                            &Datum::from(value.clone()),
                            &evaluator.builtins
                        )
                        .unwrap(),
                        condition == json!(true)
                    );
                    let null = evaluator.builtins["Null"].clone();
                    assert_eq!(!actual.disjoint(&null).unwrap(), condition != json!(true));
                    let Value::Metric(plan) = &result.value else {
                        panic!("metric")
                    };
                    assert!(
                        matches!(&plan.expression,Expr::Node(n) if matches!(**n,Expression { kind: ExpressionKind::Case {..}, .. }))
                    );
                    let total = insert(&mut cells, formula, result);
                    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
                    for (receiver_type, is_null) in [
                        (types["Null"].clone(), true),
                        (
                            Type::Base(BaseIdentity::Declared(NominalDeclKey {
                                namespace: "demo".into(),
                                name: "Outside".into(),
                            })),
                            false,
                        ),
                    ] {
                        let receiver = insert(
                            &mut cells,
                            CellFormula {
                                operation: Operation::Fixture(
                                    "test-receiver".into(),
                                    Datum::from(json!({"type":receiver_type})),
                                ),
                                inputs: vec![],
                            },
                            Completed::new(
                                Value::Set {
                                    plan: SetPlan::Static(receiver_type.clone()),
                                    source: Some(Source::Nominal {
                                        domain: receiver_type.clone(),
                                    }),
                                },
                                StaticType::Set(receiver_type),
                            )
                            .unwrap(),
                        );
                        let application = CellFormula {
                            operation: Operation::Member(Member::default()),
                            inputs: vec![CellInput::Cell(receiver), CellInput::Cell(total.clone())],
                        };
                        let applied = evaluate(&mut evaluator, &application, &cells);
                        if !is_null {
                            assert!(
                                matches!(applied.value,Value::Error(cause) if cause.contains("not applicable to receiver domain"))
                            );
                            continue;
                        }
                        let StaticType::Metric(t) = applied.r#type else {
                            panic!("application")
                        };
                        let actual = t.result.clone();
                        assert!(actual.subtype(&null).unwrap() && null.subtype(&actual).unwrap());
                    }
                }
            }
        }
    }
    #[test]
    fn saved_coalesce_uses_ordered_inference_with_local_inputs() {
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 0);
        let formula = CellFormula {
            operation: Operation::Call {
                method: Method::Coalesce,
                arguments: vec![Syntax::Scalar(Scalar {
                    kind: LiteralKind::Number,
                    value: Datum::Integer(9),
                })],
            },
            inputs: vec![CellInput::Cell(a)],
        };
        let result = evaluate(&mut evaluator, &formula, &cells);
        let StaticType::Metric(t) = &result.r#type else {
            panic!("metric type")
        };
        let actual = t.result.clone();
        let null = evaluator.builtins["Null"].clone();
        assert!(actual.disjoint(&null).unwrap());
        assert!(
            crate::membership::accepts(&actual, &Datum::Integer(0), &evaluator.builtins).unwrap()
        );
        assert!(
            !crate::membership::accepts(&actual, &Datum::Integer(9), &evaluator.builtins).unwrap()
        );
        let wrong = CellFormula {
            operation: Operation::Call {
                method: Method::Coalesce,
                arguments: vec![Syntax::Scalar(Scalar {
                    kind: LiteralKind::String,
                    value: Datum::String("bad".into()),
                })],
            },
            ..formula.clone()
        };
        let failed = evaluate(&mut evaluator, &wrong, &cells);
        assert!(matches!(failed.value, Value::Error(_)));
        assert!(matches!(
            wrong.operation,
            Operation::Call {
                method: Method::Coalesce,
                ..
            }
        ));
        let primary = insert(&mut cells, wrong, failed.clone());
        let dependent = CellFormula {
            operation: Operation::Call {
                method: Method::Coalesce,
                arguments: vec![Syntax::Scalar(Scalar {
                    kind: LiteralKind::Number,
                    value: Datum::Integer(1),
                })],
            },
            inputs: vec![CellInput::Cell(primary)],
        };
        assert_eq!(
            format!("{:?}", evaluate(&mut evaluator, &dependent, &cells).value),
            format!("{:?}", failed.value)
        );
        let Value::Metric(plan) = result.value else {
            panic!("metric plan")
        };
        let Expr::Node(n) = plan.expression else {
            panic!("owned plan")
        };
        assert!(
            matches!(*n,Expression { kind: ExpressionKind::Coalesce {arguments,..}, .. } if arguments.len()==2)
        );
    }
    #[test]
    fn saved_chain_recomputes_values_with_stable_types_and_direct_input_leaves() {
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 1);
        let b = constant(&mut cells, &domain, &dtype, &types["Integer"], 2);
        let e = constant(&mut cells, &domain, &dtype, &types["Integer"], 4);
        let formula_c = add(&a, &b);
        let result_c = evaluate(&mut evaluator, &formula_c, &cells);
        assert!(matches!(result_c.value, Value::Metric(_)));
        let c = insert(&mut cells, formula_c, result_c.clone());
        let formula_d = add(&c, &e);
        let result_d = evaluate(&mut evaluator, &formula_d, &cells);
        result_d.validate_inputs(&formula_d).unwrap();
        let Value::Metric(plan) = result_d.value else {
            panic!("successful source-compatible descendant")
        };
        assert!(matches!(plan.source,Source::Input(id) if id==c));
        let Expr::Node(expression) = plan.expression else {
            panic!("owned binary expression")
        };
        let Expression {
            kind: ExpressionKind::Binary { left, right, .. },
            ..
        } = *expression
        else {
            panic!("binary expression")
        };
        assert!(matches!(left,Expr::Input(id) if id==c));
        assert!(matches!(right,Expr::Input(id) if id==e));
        let changed_a = constant(&mut cells, &domain, &dtype, &types["Integer"], 3);
        let changed_formula = add(&changed_a, &b);
        let changed = evaluate(&mut evaluator, &changed_formula, &cells);
        assert_ne!(changed_formula.id().unwrap(), c);
        assert_eq!(changed.type_hash, result_c.type_hash);
    }
    #[test]
    fn literal_operands_are_owned_nodes_without_synthetic_cell_edges() {
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 2);
        let formula = CellFormula {
            operation: Operation::Binary {
                operator: crate::formula::Operator::Add,
                operands: [
                    None,
                    Some(Scalar {
                        kind: LiteralKind::Number,
                        value: Datum::Integer(1),
                    }),
                ],
            },
            inputs: vec![CellInput::Cell(a.clone())],
        };
        let result = evaluate(&mut evaluator, &formula, &cells);
        result.validate_inputs(&formula).unwrap();
        let Value::Metric(plan) = result.value else {
            panic!("metric")
        };
        let Expr::Node(node) = plan.expression else {
            panic!("binary")
        };
        let Expression {
            kind: ExpressionKind::Binary { right, .. },
            ..
        } = *node
        else {
            panic!("binary")
        };
        let Expr::Node(node) = right else {
            panic!("literal stays owned")
        };
        assert!(
            matches!(*node,Expression { kind: ExpressionKind::Literal {value,..}, .. } if value==1.into())
        );
    }
    #[test]
    fn unsupported_and_internal_failures_never_become_completed_model_errors() {
        let (types, _) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let formula = CellFormula {
            operation: Operation::Fixture("not-ported".into(), Datum::Null),
            inputs: vec![],
        };
        assert!(matches!(
            evaluator.evaluate(&formula, |_| panic!("unsupported must fail before reading")),
            Err(crate::CoreError::Internal(_))
        ));
        let formula = CellFormula {
            operation: Operation::Formula {
                unique: false,
                cube_measure: false,
            },
            inputs: vec![CellInput::Cell(CellId::fixture("missing"))],
        };
        assert!(
            matches!(evaluator.evaluate(&formula, |_|Err(crate::CoreError::Internal("broken store".into()))),Err(crate::CoreError::Internal(cause)) if cause=="broken store")
        );
    }

    #[test]
    fn saved_dependents_keep_the_original_error_without_calling_semantics_again() {
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        let b = constant(&mut cells, &domain, &dtype, &types["Integer"], 2);
        let cause = "no applicable metric named missing";
        let broken = insert(
            &mut cells,
            CellFormula {
                operation: Operation::Member(Member {
                    name: Some("missing".into()),
                    ..Default::default()
                }),
                inputs: vec![
                    CellInput::Cell(domain),
                    CellInput::Name(crate::storage::CellNameKey::object("demo", "missing")),
                ],
            },
            Completed::new(Value::Error(cause.into()), StaticType::Error).unwrap(),
        );
        let formula = add(&broken, &b);
        let result = evaluator
            .evaluate(&formula, |id| Ok(cells[id].clone()))
            .unwrap();
        assert!(matches!(result.value,Value::Error(message) if message==cause));
        assert!(matches!(
            formula.operation,
            Operation::Binary {
                operands: [None, None],
                ..
            }
        ));
    }
    #[test]
    fn a_checked_name_miss_repairs_the_saved_member_without_lua_and_losers_can_become_ambiguous() {
        use crate::storage::CellNameKey;
        let (types, dtype) = setup();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 2);
        let b = constant(&mut cells, &domain, &dtype, &types["Integer"], 3);
        let key_a = CellNameKey::object("provider", "a");
        let key_b = CellNameKey::object("other", "a");
        let (formula, scope_key, scope_cell) = file_selection(
            &mut cells,
            &domain,
            Some("a"),
            None,
            vec![imported("provider"), imported("other")],
        );
        let mut bindings = BTreeMap::from([(scope_key, vec![scope_cell])]);
        let mut evaluator = Evaluator::new(&types).unwrap();
        let missing = evaluator
            .evaluate(&formula, |id| Ok(cells[id].clone()))
            .unwrap();
        assert!(matches!(missing.value,Value::Error(cause) if cause=="no metric a"));
        bindings.insert(key_a.clone(), vec![a.clone()]);
        let selected = evaluator
            .select(
                &formula,
                |key| Ok(name_rows(key, &bindings)),
                |id| Ok(cells[id].clone()),
            )
            .unwrap();
        assert_eq!(selected.inputs[1], CellInput::Cell(a.clone()));
        assert_ne!(selected.id().unwrap(), formula.id().unwrap());
        let repaired = evaluator
            .evaluate(&selected, |id| Ok(cells[id].clone()))
            .unwrap();
        assert!(matches!(repaired.value, Value::Metric(_)));
        repaired.validate_inputs(&selected).unwrap();
        bindings.insert(key_b.clone(), vec![b.clone()]);
        let ambiguous = evaluator
            .select(
                &selected,
                |key| Ok(name_rows(key, &bindings)),
                |id| Ok(cells[id].clone()),
            )
            .unwrap();
        let failed = evaluator
            .evaluate(&ambiguous, |id| Ok(cells[id].clone()))
            .unwrap();
        assert!(matches!(failed.value,Value::Error(cause) if cause=="ambiguous metric a"));
        // The selected old immutable result did not consult current bindings.
        assert!(matches!(repaired.value, Value::Metric(_)));
    }

    #[test]
    fn direct_input_saved_chain_compiles_like_the_flat_owned_plan_with_local_inputs() {
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        let field = |cells: &mut Cells, name: &str| {
            let expression = Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Field {
                    plan: Source::Input(domain.clone()),
                    name: name.into(),
                },
            }));
            insert(
                cells,
                CellFormula {
                    operation: Operation::SourceField {
                        key: crate::semantic_plan::identity::MetricDeclKey {
                            namespace: "demo".into(),
                            name: name.into(),
                            domain,
                        },
                        kind: FieldKind::Source,
                        unique: false,
                        unused: false,
                    },
                    inputs: vec![CellInput::Cell(domain.clone())],
                },
                Completed::new(
                    Value::Metric(MetricPlan {
                        shape: crate::model::MetricShape::Scalar,
                        source: Source::Input(domain.clone()),
                        expression,
                        properties: Properties {
                            nullable: false,
                            unused: false,
                            unused_origins: None,
                        },
                        unique: false,
                    }),
                    StaticType::Metric(MetricType {
                        domain: dtype.clone(),
                        result: types["Integer"].clone(),
                    }),
                )
                .unwrap(),
            )
        };
        let a = field(&mut cells, "a");
        let b = field(&mut cells, "b");
        let e = field(&mut cells, "e");
        let formula_c = add(&a, &b);
        let result_c = evaluate(&mut evaluator, &formula_c, &cells);
        let c = insert(&mut cells, formula_c, result_c);
        let formula_d = add(&c, &e);
        let result_d = evaluate(&mut evaluator, &formula_d, &cells);
        let d = insert(&mut cells, formula_d.clone(), result_d.clone());
        let mut flat = result_d.clone();
        let Value::Metric(plan) = &mut flat.value else {
            panic!("metric")
        };
        let expression = Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Binary {
                operator: Operator::Add,
                left: Expr::Node(Box::new(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Binary {
                        operator: Operator::Add,
                        left: Expr::Input(a.clone()),
                        right: Expr::Input(b.clone()),
                    },
                })),
                right: Expr::Input(e.clone()),
            },
        }));
        plan.expression = expression;
        plan.source = Source::Input(a.clone());
        let flat = insert(
            &mut cells,
            CellFormula {
                operation: Operation::Fixture("owned-flat".into(), Datum::Null),
                inputs: vec![CellInput::Cell(a), CellInput::Cell(b), CellInput::Cell(e)],
            },
            flat,
        );
        let compile = |id: &CellId, table: &str| {
            let graph=sql_fixture::dimension(&cells, id, "total",|_,_|serde_json::from_value::<crate::model::Relation>(json!({
                "id":0,"tag":"table","name":"items","table":table,"identity":"id","schema":[
                    {"name":"a","kind":"number","physical":{"table":table,"column":"a"}},{"name":"b","kind":"number","physical":{"table":table,"column":"b"}},{"name":"e","kind":"number","physical":{"table":table,"column":"e"}}
                ]})).unwrap()).unwrap();
            assert_eq!(
                graph.plans.len(),
                2,
                "one representation and one recovery share the nominal source"
            );
            assert_eq!(
                graph
                    .plans
                    .iter()
                    .filter(|plan| matches!(plan.plan, crate::model::Plan::Table { .. }))
                    .count(),
                1
            );
            crate::sql::compile_graph(graph).unwrap().sql
        };
        assert_eq!(compile(&d, "one.items"), compile(&flat, "one.items"));
        assert_ne!(compile(&d, "one.items"), compile(&d, "two.items"));
        assert_eq!(cells[&d].0, formula_d);
        assert_eq!(cells[&d].1.type_hash, result_d.type_hash);
        assert_eq!(
            formula_d.inputs,
            vec![CellInput::Cell(c), formula_d.inputs[1].clone()]
        );
        cells[&d].1.validate_inputs(&formula_d).unwrap();
    }

    #[test]
    fn lookup_checks_domains_and_unselected_body_edits_keep_identity() {
        use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
        let (types, broad_type) = setup();
        let mut cells = Cells::new();
        let narrow_type = Type::OpaqueSubset {
            declaration: NominalDeclKey {
                namespace: "demo".into(),
                name: "Narrow".into(),
            },
            parent: Box::new(broad_type.clone()),
        };
        let other_type = Type::Base(BaseIdentity::Declared(NominalDeclKey {
            namespace: "demo".into(),
            name: "Other".into(),
        }));
        let put_domain = |cells: &mut Cells, dtype: &Type, label: &str| {
            insert(
                cells,
                CellFormula {
                    operation: Operation::Dimension {
                        declaration: crate::semantic_plan::identity::NominalDeclKey {
                            namespace: "demo".into(),
                            name: label.into(),
                        },
                        identity: None,
                    },
                    inputs: vec![],
                },
                Completed::new(
                    Value::Set {
                        plan: SetPlan::Static(dtype.clone()),
                        source: Some(Source::Nominal {
                            domain: dtype.clone(),
                        }),
                    },
                    StaticType::Set(dtype.clone()),
                )
                .unwrap(),
            )
        };
        let broad_domain = put_domain(&mut cells, &broad_type, "Broad");
        let narrow_domain = put_domain(&mut cells, &narrow_type, "Narrow");
        let other_domain = put_domain(&mut cells, &other_type, "Other");
        let broad = constant(&mut cells, &broad_domain, &broad_type, &types["Integer"], 1);
        let narrow = constant(
            &mut cells,
            &narrow_domain,
            &narrow_type,
            &types["Integer"],
            2,
        );
        let other1 = constant(&mut cells, &other_domain, &other_type, &types["Integer"], 1);
        let other2 = constant(&mut cells, &other_domain, &other_type, &types["Integer"], 2);
        let broad_key = crate::storage::CellNameKey::object("arbitrary", "broad");
        let later_key = crate::storage::CellNameKey::object("arbitrary", "later");
        let mut import = imported("arbitrary");
        import.views.push(crate::scope::View {
            rename: [
                ("broad".into(), "choice".into()),
                ("later".into(), "choice".into()),
            ]
            .into(),
            ..Default::default()
        });
        let (formula, scope_key, scope_cell) = file_selection(
            &mut cells,
            &narrow_domain,
            Some("choice"),
            Some("resolve"),
            vec![import],
        );
        let mut bindings = BTreeMap::from([
            (broad_key.clone(), vec![broad.clone()]),
            (later_key.clone(), vec![]),
            (scope_key.clone(), vec![scope_cell.clone()]),
        ]);
        let mut evaluator = Evaluator::new(&types).unwrap();
        let select = |evaluator: &mut Evaluator,
                      formula: &CellFormula,
                      bindings: &BTreeMap<_, Vec<CellId>>| {
            evaluator
                .select(
                    formula,
                    |key| Ok(name_rows(key, bindings)),
                    |id| Ok(cells[id].clone()),
                )
                .unwrap()
        };
        let first = select(&mut evaluator, &formula, &bindings);
        assert_eq!(
            first
                .inputs
                .iter()
                .filter(|input| matches!(input, CellInput::Cell(_)))
                .count(),
            3
        );
        for selected in [&narrow_domain, &broad, &scope_cell] {
            assert!(
                first.inputs.contains(&CellInput::Cell(selected.clone())),
                "receiver, selected broad metric and scope must all remain inputs"
            );
        }
        assert!(
            first.inputs.contains(&CellInput::Name(later_key.clone())),
            "the missing alternative remains a checked Name dependency"
        );
        bindings.insert(later_key.clone(), vec![other1.clone()]);
        let conflict = select(&mut evaluator, &first, &bindings);
        assert_eq!(
            first.id().unwrap(),
            conflict.id().unwrap(),
            "a disjoint candidate does not change the selected input"
        );
        assert!(matches!(
            evaluate(&mut evaluator, &conflict, &cells).value,
            Value::Composition { .. }
        ));
        bindings.insert(later_key.clone(), vec![other2.clone()]);
        let changed = select(&mut evaluator, &conflict, &bindings);
        assert_eq!(
            conflict.id().unwrap(),
            changed.id().unwrap(),
            "unselected bodies are not selected inputs"
        );
        bindings.insert(later_key.clone(), vec![narrow.clone()]);
        let nested = select(&mut evaluator, &changed, &bindings);
        assert_ne!(
            first.id().unwrap(),
            nested.id().unwrap(),
            "the fully covering narrower declaration wins"
        );
        assert!(nested.inputs.contains(&CellInput::Cell(narrow.clone())));
        bindings.insert(later_key.clone(), vec![]);
        assert_eq!(
            first.id().unwrap(),
            select(&mut evaluator, &nested, &bindings).id().unwrap()
        );
        // Exercise the real reverse index too: unchanged selection must leave
        // every checked Name user alive for a later applicable retarget.
        let db = crate::storage::Store::memory().unwrap();
        fn save(db: &crate::storage::Store, cells: &Cells, id: &CellId) {
            if db.cell_formula(id).unwrap().is_some() {
                return;
            }
            for input in &cells[id].0.inputs {
                if let CellInput::Cell(input) = input {
                    save(db, cells, input);
                }
            }
            assert_eq!(db.cell_put(&cells[id].0).unwrap(), *id);
            db.cell_complete(id, &cells[id].1).unwrap();
        }
        for id in cells.keys() {
            save(&db, &cells, id);
        }
        db.cell_put_name(
            &scope_key,
            &crate::storage::CellName {
                source: None,
                cell: scope_cell,
                metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
            },
        )
        .unwrap();
        db.cell_put_name(
            &broad_key,
            &crate::storage::CellName {
                source: None,
                cell: broad,
                metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
            },
        )
        .unwrap();
        let read = db.cell_put(&first).unwrap();
        let value = evaluate(&mut evaluator, &first, &cells);
        db.cell_complete(&read, &value).unwrap();
        db.cell_bind(
            "fixture",
            "lookup",
            &crate::storage::CellName {
                source: None,
                cell: read,
                metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
            },
        )
        .unwrap();
        let wave = |evaluator: &mut Evaluator| {
            db.cell_substitute(
                BTreeMap::new(),
                &std::collections::BTreeSet::from([later_key.clone()]),
                |formula, _| Ok(formula.clone()),
                |formula| {
                    let formula = evaluator.select(
                        formula,
                        |key| db.cell_selector_bindings(key),
                        |id| {
                            Ok((
                                db.cell_formula(id)?.ok_or("missing selection formula")?,
                                db.cell_result_required(id)?,
                            ))
                        },
                    )?;
                    let value = evaluator.evaluate(&formula, |id| {
                        Ok((db.cell_formula(id)?.unwrap(), db.cell_result_required(id)?))
                    })?;
                    Ok((formula, value))
                },
            )
            .unwrap()
        };
        db.cell_put_name(
            &later_key,
            &crate::storage::CellName {
                source: None,
                cell: other1.clone(),
                metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
            },
        )
        .unwrap();
        let changed = wave(&mut evaluator);
        assert!(
            changed.replacements.is_empty(),
            "an unchanged selection does not create a replacement"
        );

        assert!(db
            .name_users(&later_key)
            .unwrap()
            .contains(&crate::storage::CellUser::Cell(conflict.id().unwrap())));
        assert!(db
            .cell_retarget_candidate(&later_key, "fixture", &other1, &other2)
            .unwrap());
        assert!(wave(&mut evaluator).replacements.is_empty());
        db.cell_delete_name(&later_key).unwrap();
        let repaired = wave(&mut evaluator);
        assert!(
            repaired.replacements.is_empty(),
            "removing an inapplicable candidate leaves the original selection alive"
        );
    }

    #[test]
    fn universal_literal_formulas_are_source_free_and_nominal_formulas_retain_their_population() {
        let (types, item) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();

        let any = Type::any();
        let mut set = |dtype: Type, _tag: &str| {
            insert(
                &mut cells,
                CellFormula {
                    operation: Operation::Set(cell_operation::SetRecipe::Structural(dtype.clone())),
                    inputs: vec![],
                },
                Completed::new(
                    Value::Set {
                        plan: SetPlan::Static(dtype.clone()),
                        source: None,
                    },
                    StaticType::Set(dtype),
                )
                .unwrap(),
            )
        };
        let any_cell = set(any.clone(), "any");
        let null_type = set(types["Null"].clone(), "null");
        let literal = CellFormula {
            operation: Operation::Literal(Datum::Null),
            inputs: vec![CellInput::Cell(null_type)],
        };
        let value = evaluate(&mut evaluator, &literal, &cells);
        let literal = insert(&mut cells, literal, value);
        let formula = CellFormula {
            operation: Operation::Formula {
                unique: false,
                cube_measure: false,
            },
            inputs: vec![CellInput::Cell(any_cell), CellInput::Cell(literal)],
        };
        let result = evaluate(&mut evaluator, &formula, &cells);
        let StaticType::Metric(dtype) = &result.r#type else {
            panic!("{result:?}")
        };
        assert_eq!(dtype.domain.hash().unwrap(), any.hash().unwrap());
        assert_eq!(dtype.result.hash().unwrap(), types["Null"].hash().unwrap());
        assert!(matches!(&result.value,Value::Metric(plan) if matches!(plan.source,Source::Unit)));
        let constant = insert(&mut cells, formula.clone(), result);
        let graph = sql_fixture::dimension(&cells, &constant, "missing", |_, _| {
            panic!("null constant must not need a physical source")
        })
        .unwrap();
        assert!(graph.plans.is_empty());
        assert_eq!(graph.source, crate::model::Source::Unit);
        let domain = domain(&mut cells, &item);
        for (value, carrier) in [
            (json!(false), "Bool"),
            (json!(0), "Integer"),
            (json!(""), "String"),
            (Json::Null, "Null"),
        ] {
            let dtype = types[carrier].clone();
            let type_cell = insert(
                &mut cells,
                CellFormula {
                    operation: Operation::Fixture("test-type".into(), Datum::from(json!(carrier))),
                    inputs: vec![],
                },
                Completed::new(
                    Value::Set {
                        plan: SetPlan::Static(dtype.clone()),
                        source: None,
                    },
                    StaticType::Set(dtype),
                )
                .unwrap(),
            );
            let literal = CellFormula {
                operation: Operation::Literal(Datum::from(value)),
                inputs: vec![CellInput::Cell(type_cell)],
            };
            let result = evaluate(&mut evaluator, &literal, &cells);
            let literal = insert(&mut cells, literal, result);
            for (formal, source_free) in [
                (&formula.inputs[0], true),
                (&CellInput::Cell(domain.clone()), false),
            ] {
                let formula = CellFormula {
                    operation: Operation::Formula {
                        unique: false,
                        cube_measure: false,
                    },
                    inputs: vec![formal.clone(), CellInput::Cell(literal.clone())],
                };
                let result = evaluate(&mut evaluator, &formula, &cells);
                let Value::Metric(plan) = result.value else {
                    panic!("literal formula")
                };
                assert_eq!(
                    matches!(plan.source, Source::Unit),
                    source_free,
                    "{carrier}"
                );
                if !source_free {
                    assert!(matches!(plan.source,Source::Input(ref id) if id==&domain));
                }
            }
        }
        let applied = CellFormula {
            operation: Operation::Member(Member::default()),
            inputs: vec![CellInput::Cell(domain), CellInput::Cell(constant)],
        };
        let result = evaluate(&mut evaluator, &applied, &cells);
        assert!(matches!(result.value, Value::Metric(_)), "{result:?}");
        let StaticType::Metric(dtype) = result.r#type else {
            panic!("metric")
        };
        assert_eq!(dtype.result.hash().unwrap(), types["Null"].hash().unwrap());
    }

    #[test]
    fn saved_basic_operations_share_types_plans_and_primary_errors_with_local_inputs() {
        let (types, dtype) = setup();
        let mut evaluator = Evaluator::new(&types).unwrap();
        let mut cells = Cells::new();
        let domain = domain(&mut cells, &dtype);
        let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 0);
        let formula = |operation| CellFormula {
            operation,
            inputs: vec![CellInput::Cell(a.clone())],
        };
        for (formula, expected, tag, nullable) in [
            (
                formula(Operation::Unary(Operator::Subtract)),
                "Number",
                "unary",
                false,
            ),
            (
                formula(cell_operation::Operation::Call {
                    method: cell_operation::Method::Floor,
                    arguments: vec![],
                }),
                "Integer",
                "call",
                false,
            ),
            (
                formula(cell_operation::Operation::Call {
                    method: cell_operation::Method::Round,
                    arguments: vec![],
                }),
                "Integer",
                "call",
                false,
            ),
            (
                formula(cell_operation::Operation::Call {
                    method: cell_operation::Method::Round,
                    arguments: vec![cell_operation::Argument::Scalar(cell_operation::Scalar {
                        kind: LiteralKind::Number,
                        value: cell_operation::Datum::Integer(2),
                    })],
                }),
                "Number",
                "call",
                false,
            ),
            (
                formula(cell_operation::Operation::Call {
                    method: cell_operation::Method::Round,
                    arguments: vec![cell_operation::Argument::NULL],
                }),
                "Integer",
                "call",
                true,
            ),
            (
                formula(cell_operation::Operation::Call {
                    method: cell_operation::Method::Is,
                    arguments: vec![],
                }),
                "Bool",
                "null_check",
                false,
            ),
        ] {
            let result = evaluate(&mut evaluator, &formula, &cells);
            result.validate_inputs(&formula).unwrap();
            let StaticType::Metric(dtype) = &result.r#type else {
                panic!("{result:?}")
            };
            let actual = dtype.result.clone();
            let mut wanted = types[expected].clone();
            if nullable {
                wanted = wanted
                    .union(evaluator.builtins.get("Null").unwrap())
                    .unwrap();
            }
            assert!(
                actual.subtype(&wanted).unwrap() && wanted.subtype(&actual).unwrap(),
                "{actual:?} != {wanted:?}"
            );
            let Value::Metric(plan) = &result.value else {
                panic!("metric")
            };
            assert_eq!(plan.properties.nullable, nullable);
            let Expr::Node(node) = &plan.expression else {
                panic!("owned expression")
            };
            assert_eq!(
                match node.as_ref() {
                    Expression {
                        kind: ExpressionKind::Unary { .. },
                        ..
                    } => "unary",
                    Expression {
                        kind: ExpressionKind::Compare { .. },
                        ..
                    } => "compare",
                    Expression {
                        kind: ExpressionKind::NullCheck { .. },
                        ..
                    } => "null_check",
                    Expression {
                        kind: ExpressionKind::Call { .. },
                        ..
                    } => "call",
                    _ => "other",
                },
                tag
            );
            let repeated = evaluate(&mut evaluator, &formula, &cells);
            assert_eq!(result.type_hash, repeated.type_hash);
        }
        for (method, hint) in [("eq", "x:is()"), ("ne", "x:is_not()")] {
            let formula = formula(cell_operation::Operation::Call {
                method: cell_operation::Method::from_name(method).unwrap(),
                arguments: vec![cell_operation::Argument::NULL],
            });
            let result = evaluate(&mut evaluator, &formula, &cells);
            assert!(matches!(result.value,Value::Error(cause) if cause.contains(hint)));
        }
        for (value, returns) in [
            (json!(false), "Bool"),
            (json!(0), "Integer"),
            (json!(""), "String"),
            (json!(null), "Null"),
        ] {
            let expression = Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Literal {
                    value: value.clone().into(),
                },
            }));
            let cell = insert(
                &mut cells,
                CellFormula {
                    operation: Operation::Fixture("test-value".into(), Datum::from(value.clone())),
                    inputs: vec![CellInput::Cell(domain.clone())],
                },
                Completed::new(
                    Value::Metric(MetricPlan {
                        shape: crate::model::MetricShape::Scalar,
                        source: Source::Input(domain.clone()),
                        expression: expression.clone(),
                        properties: Properties {
                            nullable: value.is_null(),
                            unused: false,
                            unused_origins: None,
                        },
                        unique: false,
                    }),
                    StaticType::Metric(MetricType {
                        domain: dtype.clone(),
                        result: types[returns].clone(),
                    }),
                )
                .unwrap(),
            );
            let check = CellFormula {
                operation: Operation::Call {
                    method: Method::Is,
                    arguments: vec![],
                },
                inputs: vec![CellInput::Cell(cell.clone())],
            };
            let result = evaluate(&mut evaluator, &check, &cells);
            let Value::Metric(plan) = result.value else {
                panic!("null check")
            };
            assert!(!plan.properties.nullable);
            assert!(
                matches!(plan.expression,Expr::Node(node) if matches!(node.as_ref(),Expression { kind: ExpressionKind::NullCheck {value:Expr::Input(id),..}, .. } if id==&cell))
            );
            let unary = CellFormula {
                operation: Operation::Call {
                    method: Method::Not,
                    arguments: vec![],
                },
                inputs: vec![CellInput::Cell(cell)],
            };
            if returns == "Bool" {
                assert!(matches!(
                    evaluate(&mut evaluator, &unary, &cells).value,
                    Value::Metric(_)
                ));
            }
        }
    }
}
