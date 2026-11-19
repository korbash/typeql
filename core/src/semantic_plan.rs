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
use crate::temporal::Builtins;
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
    pub dtype: Type,
    pub temporal_type: Type,
    pub inference_type: Type,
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
    pub returns: Type,
    pub nullable: bool,
}
/// Complete binary semantics over typed operands.
pub(crate) fn binary<I, Source: Clone, P, S, Key: SourceKey>(
    operator: Operator,
    mut left: Operand<I, Source, Key>,
    mut right: Operand<I, Source, Key>,
    types: &crate::temporal::Types,
) -> Result<BinaryValue<I, Source, P, S>, crate::CoreError> {
    use crate::temporal::BinaryAction;
    let name = if operator == Operator::Concat {
        ".."
    } else {
        operator.as_str()
    };
    let temporal = crate::temporal::binary(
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
            let kind = operand.dtype.storage_kind()?;
            crate::metrics::require_kind(&kind, &[accepted], "", name)?;
        }
    }
    let nullable = left.nullable || right.nullable;
    let returns = if let Some(plan) = &temporal {
        plan.returns.clone()
    } else {
        let fallback = types.require(if operator == Operator::Concat {
            "String"
        } else {
            "Number"
        })?;
        crate::semantics::binary_type(
            crate::semantics::BinaryType {
                operator: Some(operator),
                left: &left.inference_type,
                right: &right.inference_type,
                integer: types.require("Integer")?,
                null: types.require("Null")?,
                left_literal_integral: left.literal_integral,
                right_literal_integral: right.literal_integral,
                nullable,
            },
        )?
        .unwrap_or_else(|| fallback.clone())
    };
    let date_input =
        |dtype: &Type| -> Result<bool, crate::CoreError> {
            Ok(matches!(
                dtype.storage_kind()?.as_str(),
                "date" | "month" | "year"
            ))
        };
    let lowering = match temporal.as_ref().map(|p| p.action) {
        Some(BinaryAction::Elapsed) => Binary {
            operator,
            temporal: TemporalBinary::Elapsed {
                left_date: date_input(&left.dtype)?,
                right_date: date_input(&right.dtype)?,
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
                left_date: date_input(&left.dtype)?,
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
    #[test]
    fn saved_cell_operands_use_binary_semantics_without_catalog_or_arena() {
        // No CoreContext is entered: any hidden catalog/Arena read would fail.
        use crate::semantic_plan::identity::BuiltinKind::*;
        let number = Type::builtin(Number);
        let mut integer = Type::syntax("refinement");
        integer.parent = number.clone();
        integer.predicate = "integer".into();
        let integer = Type::from(integer);
        let mut types: crate::temporal::Types = [Number, String, Null, Time, Duration, CalendarDuration]
            .into_iter().map(|kind| (kind.name().into(), Type::builtin(kind))).collect();
        types.insert("Integer".into(), integer.clone());
        let operand = |id: &str| Operand {
            expression: CellId(id.into()),
            formula: CellId(id.into()),
            dtype: integer.clone(),
            temporal_type: integer.clone(),
            inference_type: integer.clone(),
            shape: crate::model::MetricShape::Scalar,
            nullable: false,
            source: CellId(id.into()),
            source_key: "Item".to_owned(),
            parameter: false,
            literal: false,
            literal_integral: None,
        };
        let result: BinaryValue<_, _, (), ()> = binary(
            Operator::Add,
            operand("a"),
            operand("b"),
            &types,
        )
        .unwrap();
        assert_eq!(result.returns, integer);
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
    pub dtype: Type,
    pub nullable: bool,
}
/// Literal checks and construction are shared by native calls and saved inputs.
/// Arithmetic temporal operands retain the literal's actual carrier. A plain
/// number cannot become an instant or duration merely by sharing its receiver.
/// Other anchoring (including nominal comparisons) stays with its caller.
pub(crate) fn binary_literal<I,P,S>(
    kind:LiteralKind,value:&serde_json::Value,
    expected:&Type,types:&crate::temporal::Types,
)->Result<LiteralValue<I,P,S>,crate::CoreError> {
    let expected=if crate::temporal::is_temporal(expected,types)? {None}else{Some(expected)};
    literal(kind,value,expected,types,false)
}
pub(crate) fn literal<I, P, S>(
    kind: LiteralKind,
    value: &serde_json::Value,
    expected: Option<&Type>,
    types: &crate::temporal::Types,
    display_names: bool,
) -> Result<LiteralValue<I, P, S>, crate::CoreError> {
    let carrier = types.require(kind.builtin())?;
    let dtype = expected.unwrap_or(carrier);
    let is_null = matches!(kind, LiteralKind::Null);
    let actual_kind = carrier.storage_kind()?;
    let expected_kind = dtype.storage_kind()?;
    crate::metrics::require_literal(
        is_null,
        &actual_kind,
        Some(&expected_kind),
        if display_names { &actual_kind } else { "" },
        if display_names { &expected_kind } else { "" },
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
        dtype: dtype.clone(),
        nullable: is_null,
    })
}
