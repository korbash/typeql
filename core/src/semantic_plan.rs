//! Owned operation plans. Input leaves are formal inputs of the containing
//! formula; nested nodes never introduce stored cell edges or native ids.
use crate::formula::{Expression, FormulaSource, Metadata, Operator};
pub(crate) mod identity;
pub(crate) mod saved;
pub(crate) mod domains;
pub(crate) mod basic;
pub(crate) mod dates;
pub(crate) mod membership;
pub(crate) mod product;
pub(crate) mod aggregate;
pub(crate) mod application;
pub(crate) mod inference;
pub(crate) mod presentation;
mod types;
pub(crate) mod values;
use serde::{Deserialize, Serialize};
pub(crate) use types::{CubeAxis, CubeSchema, Type};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Lookup {
    Asof { next: bool },
    Inverse,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(bound(deserialize = "I: Deserialize<'de>, P: Deserialize<'de>, S: Deserialize<'de>"))]
pub(crate) enum Expr<I, P = (), S = ()> {
    Input(I),
    Apply { function: I, receiver: I },
    Lookup { function: I, receiver: I, lookup: Lookup },
    /// A product component retains its containing Cell as the formal input.
    PairElement { input: I, index: usize },
    Node(Box<Expression<Expr<I, P, S>, P, S>>),
}
impl<I, P, S> Expr<I, P, S> {
    fn call(name: &str, arguments: Vec<Self>) -> Self {
        Self::Node(Box::new(Expression::Call {
            meta: Metadata::default(),
            name: name.into(),
            arguments,
        }))
    }
    fn instant(self, calendar_date: bool) -> Self {
        if calendar_date {
            Self::call("utc_date", vec![self])
        } else {
            self
        }
    }
}
// This adapter is the only allocation of temporary Arena ids for an owned
// expression. Saved results use CellId leaves and never call it for traversal.
impl Expr<usize, usize, FormulaSource> {
    pub(crate) fn intern(self) -> Result<usize, crate::CoreError> {
        match self {
            Self::Input(id) => Ok(id),
            Self::PairElement{..} => Err(crate::CoreError::Internal("pair component needs the cell adapter".into())),
            Self::Apply{..} => Err(crate::CoreError::Internal("owned application needs the cell adapter".into())),
            Self::Lookup{..} => Err(crate::CoreError::Internal("owned lookup needs the cell adapter".into())),
            Self::Node(node) => {
                let node = node.try_map_refs(&mut |child| child.intern(), &mut Ok, &mut Ok)?;
                crate::context::with(|c| c.arena.borrow_mut().intern_typed(node))
            }
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) enum TemporalBinary {
    Ordinary,
    Elapsed {
        left_date: bool,
        right_date: bool,
    },
    Add {
        calendar_months: bool,
        negate: bool,
        left_date: bool,
    },
}
#[derive(Clone, Copy)]
pub(crate) struct Binary {
    pub operator: Operator,
    pub temporal: TemporalBinary,
    pub date_result: bool,
}
impl Binary {
    /// The same owned algebra is used for declaration arguments and saved
    /// formula inputs. All type/source checks precede this final lowering.
    pub(crate) fn plan<I, P, S>(self, left: I, right: I) -> Expr<I, P, S> {
        let left = Expr::Input(left);
        let right = Expr::Input(right);
        let plan = match self.temporal {
            TemporalBinary::Elapsed {
                left_date,
                right_date,
            } => Expr::call(
                "elapsed_seconds",
                vec![left.instant(left_date), right.instant(right_date)],
            ),
            TemporalBinary::Add {
                calendar_months,
                negate,
                left_date,
            } => {
                let right = if negate {
                    Expr::Node(Box::new(Expression::Unary {
                        meta: Metadata::default(),
                        operator: Operator::Subtract,
                        operand: right,
                    }))
                } else {
                    right
                };
                Expr::call(
                    if calendar_months {
                        "add_calendar_months"
                    } else {
                        "add_elapsed_seconds"
                    },
                    vec![left.instant(left_date), right],
                )
            }
            TemporalBinary::Ordinary => Expr::Node(Box::new(Expression::Binary {
                meta: Metadata::default(),
                operator: self.operator,
                left,
                right,
            })),
        };
        if self.date_result {
            Expr::call("cast_date", vec![plan])
        } else {
            plan
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::CellId;
    #[test]
    fn binary_plan_has_only_its_formal_cell_inputs_and_nested_owned_nodes() {
        let a = CellId("a".into());
        let b = CellId("b".into());
        let Expr::Node(node) = (Binary {
            operator: Operator::Add,
            temporal: TemporalBinary::Ordinary,
            date_result: false,
        })
        .plan::<_, (), ()>(a.clone(), b.clone()) else {
            panic!("binary node")
        };
        let Expression::Binary {
            operator,
            left,
            right,
            ..
        } = *node
        else {
            panic!("binary operation")
        };
        assert_eq!(operator, Operator::Add);
        assert!(matches!(left,Expr::Input(id) if id==a));
        assert!(matches!(right,Expr::Input(id) if id==b));
    }
}

/// An input operand is a semantic value and a formal leaf. Its source is supplied
/// by an adapter; operation semantics never consult Catalog or native records.
pub(crate) trait SourceKey: PartialEq + std::fmt::Display {
    fn is_unit(&self) -> bool;
}
impl SourceKey for String {
    fn is_unit(&self) -> bool {
        self == "unit"
    }
}
pub(crate) struct Operand<I, Source, Key = String> {
    pub expression: I,
    pub formula: I,
    pub dtype: String,
    pub temporal_type: String,
    pub inference_type: String,
    pub shape: crate::model::MetricShape,
    pub nullable: bool,
    pub source: Source,
    pub source_key: Key,
    pub parameter: bool,
    pub literal: bool,
    pub literal_integral: Option<bool>,
}
pub(crate) struct BinaryValue<I, Source, P, S> {
    pub expression: Expr<I, P, S>,
    pub formula: Expr<I, P, S>,
    pub source: Source,
    pub returns: String,
    pub nullable: bool,
}
/// Complete binary semantics over typed operands. The inference callback is the
/// existing type cache boundary, not another semantic implementation or graph.
pub(crate) fn binary<I, Source: Clone, P, S, Key: SourceKey>(
    engine: &mut crate::sets::Engine,
    operator: Operator,
    mut left: Operand<I, Source, Key>,
    mut right: Operand<I, Source, Key>,
    types: &impl crate::temporal::Builtins,
    mut infer: impl FnMut(
        &mut crate::sets::Engine,
        crate::semantics::BinaryType<'_>,
    ) -> Result<Option<String>, crate::CoreError>,
) -> Result<BinaryValue<I, Source, P, S>, crate::CoreError> {
    use crate::temporal::BinaryAction;
    let name = if operator == Operator::Concat {
        ".."
    } else {
        operator.as_str()
    };
    let temporal = crate::temporal::binary(
        engine,
        name,
        &left.temporal_type,
        &right.temporal_type,
        types,
    )?;
    if temporal.as_ref().is_some_and(|p| p.swap) {
        std::mem::swap(&mut left, &mut right);
    }
    let source = if !left.source_key.is_unit() || right.source_key.is_unit() {
        left.source.clone()
    } else {
        right.source.clone()
    };
    let source_key = if !left.source_key.is_unit() {
        &left.source_key
    } else {
        &right.source_key
    };
    if temporal.is_none() && !left.literal && !right.literal {
        for operand in [&left, &right] {
            if operand.source_key != *source_key
                && !operand.source_key.is_unit()
                && !operand.parameter
            {
                return Err(format!(
                    "metric source mismatch: {} vs {}",
                    operand.source_key, source_key
                )
                .into());
            }
        }
    }
    if temporal.is_none() {
        let accepted = if operator == Operator::Concat {
            "string"
        } else {
            "number"
        };
        for operand in [&left, &right] {
            crate::metrics::require_scalar(operand.shape, name)?;
            let kind = crate::semantics::storage_kind(engine, &operand.dtype)?;
            crate::metrics::require_kind(&kind, &[accepted], "", name)?;
        }
    }
    let nullable = left.nullable || right.nullable;
    let returns = if let Some(plan) = &temporal {
        plan.returns.clone()
    } else {
        let fallback = types.get(if operator == Operator::Concat {
            "String"
        } else {
            "Number"
        })?;
        infer(
            engine,
            crate::semantics::BinaryType {
                operator: Some(operator),
                left: &left.inference_type,
                right: &right.inference_type,
                integer: types.get("Integer")?,
                null: types.get("Null")?,
                left_literal_integral: left.literal_integral,
                right_literal_integral: right.literal_integral,
                nullable,
            },
        )?
        .unwrap_or_else(|| fallback.into())
    };
    let date_input =
        |engine: &mut crate::sets::Engine, dtype: &str| -> Result<bool, crate::CoreError> {
            Ok(matches!(
                crate::semantics::storage_kind(engine, dtype)?.as_str(),
                "date" | "month" | "year"
            ))
        };
    let lowering = match temporal.as_ref().map(|p| p.action) {
        Some(BinaryAction::Elapsed) => Binary {
            operator,
            temporal: TemporalBinary::Elapsed {
                left_date: date_input(engine, &left.dtype)?,
                right_date: date_input(engine, &right.dtype)?,
            },
            date_result: false,
        },
        Some(BinaryAction::Add {
            calendar_months,
            negate,
            date_result,
        }) => Binary {
            operator,
            temporal: TemporalBinary::Add {
                calendar_months,
                negate,
                left_date: date_input(engine, &left.dtype)?,
            },
            date_result,
        },
        _ => Binary {
            operator,
            temporal: TemporalBinary::Ordinary,
            date_result: false,
        },
    };
    Ok(BinaryValue {
        expression: lowering.plan(left.expression, right.expression),
        formula: lowering.plan(left.formula, right.formula),
        source,
        returns,
        nullable,
    })
}

#[cfg(test)]
mod binary_tests {
    use super::*;
    use crate::storage::CellId;
    use std::collections::BTreeMap;
    #[test]
    fn saved_cell_operands_use_binary_semantics_without_catalog_or_arena() {
        // No CoreContext is entered: any hidden catalog/Arena read would fail.
        let mut engine = crate::sets::Engine::default();
        for node in serde_json::json!([
            {"key":"0","tag":"empty"},{"key":"1","tag":"any"},
            {"key":"number","tag":"atom","name":"Number","primitive":"number"},
            {"key":"integer","tag":"refinement","parent":"number","predicate":"integer"},
            {"key":"string","tag":"atom","name":"String","primitive":"string"},
            {"key":"null","tag":"atom","name":"Null","primitive":"null"}
        ])
        .as_array()
        .unwrap()
        {
            engine
                .insert(serde_json::from_value(node.clone()).unwrap())
                .unwrap();
        }
        let types = crate::temporal::Types(BTreeMap::from([
            ("Number".into(), "number".into()),
            ("Integer".into(), "integer".into()),
            ("String".into(), "string".into()),
            ("Null".into(), "null".into()),
            ("Time".into(), "0".into()),
            ("Duration".into(), "0".into()),
            ("CalendarDuration".into(), "0".into()),
        ]));
        let operand = |id: &str| Operand {
            expression: CellId(id.into()),
            formula: CellId(id.into()),
            dtype: "integer".into(),
            temporal_type: "integer".into(),
            inference_type: "integer".into(),
            shape: crate::model::MetricShape::Scalar,
            nullable: false,
            source: CellId(id.into()),
            source_key: "Item".to_owned(),
            parameter: false,
            literal: false,
            literal_integral: None,
        };
        let result: BinaryValue<_, _, (), ()> = binary(
            &mut engine,
            Operator::Add,
            operand("a"),
            operand("b"),
            &types,
            crate::semantics::binary_type,
        )
        .unwrap();
        assert_eq!(result.returns, "integer");
        assert!(!result.nullable);
        assert_eq!(result.source, CellId("a".into()));
        let Expr::Node(node) = result.expression else {
            panic!("owned binary result")
        };
        let Expression::Binary { left, right, .. } = *node else {
            panic!("binary AST")
        };
        assert!(matches!(left,Expr::Input(id) if id==CellId("a".into())));
        assert!(matches!(right,Expr::Input(id) if id==CellId("b".into())));
    }
}

#[derive(Clone, Copy)]
pub(crate) enum LiteralKind {
    Null,
    Boolean,
    Number,
    String,
}
impl LiteralKind {
    pub(crate) fn parse(kind: &str) -> Result<Self, crate::CoreError> {
        match kind {
            "nil" => Ok(Self::Null),
            "boolean" => Ok(Self::Boolean),
            "number" => Ok(Self::Number),
            "string" => Ok(Self::String),
            _ => Err(format!("unsupported TypeQL literal type {kind}").into()),
        }
    }
    pub(crate) fn builtin(self) -> &'static str {
        match self {
            Self::Null => "Null",
            Self::Boolean => "Bool",
            Self::Number => "Number",
            Self::String => "String",
        }
    }
}
pub(crate) struct LiteralValue<I, P, S> {
    pub plan: Expr<I, P, S>,
    pub dtype: String,
    pub nullable: bool,
}
/// Literal checks and construction are shared by native calls and saved inputs.
/// Arithmetic temporal operands retain the literal's actual carrier. A plain
/// number cannot become an instant or duration merely by sharing its receiver.
/// Other anchoring (including nominal comparisons) stays with its caller.
pub(crate) fn binary_literal<I,P,S>(
    engine:&mut crate::sets::Engine,kind:LiteralKind,value:&serde_json::Value,
    expected:&str,types:&impl crate::temporal::Builtins,
)->Result<LiteralValue<I,P,S>,crate::CoreError> {
    let expected=if crate::temporal::is_temporal(engine,expected,types)? {None}else{Some(expected)};
    literal(engine,kind,value,expected,types,false)
}
pub(crate) fn literal<I, P, S>(
    engine: &mut crate::sets::Engine,
    kind: LiteralKind,
    value: &serde_json::Value,
    expected: Option<&str>,
    types: &impl crate::temporal::Builtins,
    display_names: bool,
) -> Result<LiteralValue<I, P, S>, crate::CoreError> {
    let carrier = types.get(kind.builtin())?;
    let dtype = expected.unwrap_or(carrier);
    let is_null = matches!(kind, LiteralKind::Null);
    let actual_kind = crate::semantics::storage_kind(engine, carrier)?;
    let expected_kind = crate::semantics::storage_kind(engine, dtype)?;
    crate::metrics::require_literal(
        is_null,
        &actual_kind,
        Some(&expected_kind),
        if display_names { carrier } else { "" },
        if display_names { dtype } else { "" },
    )?;
    let plan = if is_null {
        Expr::Node(Box::new(Expression::Null {
            meta: Metadata::default(),
        }))
    } else {
        let nonfinite = value["nonfinite"] == true;
        Expr::Node(Box::new(Expression::Literal {
            meta: Metadata {
                nonfinite: nonfinite.then_some(true),
                ..Default::default()
            },
            value: if nonfinite {
                serde_json::Value::Null
            } else {
                value.clone()
            },
        }))
    };
    Ok(LiteralValue {
        plan,
        dtype: dtype.into(),
        nullable: is_null,
    })
}
