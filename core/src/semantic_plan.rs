//! Operation plans use formal inputs of the containing cell formula.
use crate::formula::ExpressionKind;
use crate::formula::{Expression, Metadata, Operator};
use crate::storage::CellId;
use values::{ResolvedSourceKey, Source};
pub(crate) mod aggregate;
pub(crate) mod application;
pub(crate) mod basic;
pub(crate) mod dates;
pub(crate) mod domains;
pub(crate) mod evaluation;
pub(crate) mod identity;
pub(crate) mod inference;
pub(crate) mod membership;
pub(crate) mod presentation;
pub(crate) mod product;
mod types;
pub(crate) mod values;
use crate::temporal::Builtins;
use serde::{Deserialize, Serialize};
pub(crate) use types::{CubeAxis, CubeSchema, Type};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Lookup {
    Asof { next: bool },
    Inverse,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Expr {
    Input(CellId),
    Apply {
        function: CellId,
        receiver: CellId,
    },
    Lookup {
        function: CellId,
        receiver: CellId,
        lookup: Lookup,
    },
    /// A product component retains its containing Cell as the formal input.
    PairElement {
        input: CellId,
        index: usize,
    },
    Node(Box<Expression<Expr, Source, Source>>),
}
impl Expr {
    fn call(name: &str, arguments: Vec<Self>) -> Self {
        Self::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Call {
                name: name.into(),
                arguments,
            },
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
    pub(crate) fn plan(self, left: Expr, right: Expr) -> Expr {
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
                    Expr::Node(Box::new(Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Unary {
                            operator: Operator::Subtract,
                            operand: right,
                        },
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
            TemporalBinary::Ordinary => Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Binary {
                    operator: self.operator,
                    left,
                    right,
                },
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
        let a = CellId::fixture("a");
        let b = CellId::fixture("b");
        let Expr::Node(node) = (Binary {
            operator: Operator::Add,
            temporal: TemporalBinary::Ordinary,
            date_result: false,
        })
        .plan(Expr::Input(a.clone()), Expr::Input(b.clone())) else {
            panic!("binary node")
        };
        let Expression {
            kind:
                ExpressionKind::Binary {
                    operator,
                    left,
                    right,
                    ..
                },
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

/// A typed operand with its expression and exact logical source.
pub(crate) struct Operand {
    pub expression: Expr,
    pub dtype: Type,
    pub value_type: Type,
    pub shape: crate::model::MetricShape,
    pub nullable: bool,
    pub source: Source,
    pub source_key: ResolvedSourceKey,
    pub parameter: bool,
    pub literal: bool,
    pub literal_integral: Option<bool>,
}
pub(crate) struct BinaryValue {
    pub expression: Expr,
    pub source: Source,
    pub returns: Type,
    pub nullable: bool,
}
/// Complete binary semantics over typed operands.
pub(crate) fn binary(
    operator: Operator,
    mut left: Operand,
    mut right: Operand,
    types: &crate::temporal::Types,
) -> Result<BinaryValue, crate::CoreError> {
    use crate::temporal::BinaryAction;
    let name = if operator == Operator::Concat {
        ".."
    } else {
        operator.as_str()
    };
    let temporal = crate::temporal::binary(name, &left.value_type, &right.value_type, types)?;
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
            crate::storage_kind::StorageKind::String
        } else {
            crate::storage_kind::StorageKind::Number
        };
        for operand in [&left, &right] {
            crate::metrics::require_scalar(operand.shape, name)?;
            let kind = operand.dtype.storage_kind()?;
            crate::metrics::require_kind(kind, &[accepted], "", name)?;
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
        crate::semantics::binary_type(crate::semantics::BinaryType {
            operator: Some(operator),
            left: &left.value_type,
            right: &right.value_type,
            integer: types.require("Integer")?,
            null: types.require("Null")?,
            left_literal_integral: left.literal_integral,
            right_literal_integral: right.literal_integral,
            nullable,
        })?
        .unwrap_or_else(|| fallback.clone())
    };
    let date_input = |dtype: &Type| -> Result<bool, crate::CoreError> {
        Ok(matches!(
            dtype.storage_kind()?,
            crate::storage_kind::StorageKind::Date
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
    fn binary_semantics_accepts_explicit_operands() {
        use crate::semantic_plan::identity::BuiltinKind::*;
        let number = Type::builtin(Number);
        let integer = Type::refined(number.clone(), crate::sets::Predicate::Integer);
        let mut types: crate::temporal::Types =
            [Number, String, Null, Time, Duration, CalendarDuration]
                .into_iter()
                .map(|kind| (kind.name().into(), Type::builtin(kind)))
                .collect();
        types.insert("Integer".into(), integer.clone());
        let operand = |id: &str| Operand {
            expression: Expr::Input(CellId::fixture(id)),
            dtype: integer.clone(),
            value_type: integer.clone(),
            shape: crate::model::MetricShape::Scalar,
            nullable: false,
            source: Source::Input(CellId::fixture(id)),
            source_key: ResolvedSourceKey::fixture("Item"),
            parameter: false,
            literal: false,
            literal_integral: None,
        };
        let result: BinaryValue =
            binary(Operator::Add, operand("a"), operand("b"), &types).unwrap();
        assert_eq!(result.returns, integer);
        assert!(!result.nullable);
        assert!(matches!(result.source, Source::Input(id) if id == CellId::fixture("a")));
        let Expr::Node(node) = result.expression else {
            panic!("owned binary result")
        };
        let Expression {
            kind: ExpressionKind::Binary { left, right, .. },
            ..
        } = *node
        else {
            panic!("binary AST")
        };
        assert!(matches!(left,Expr::Input(id) if id==CellId::fixture("a")));
        assert!(matches!(right,Expr::Input(id) if id==CellId::fixture("b")));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum LiteralKind {
    #[serde(rename = "nil")]
    Null,
    Boolean,
    Number,
    String,
}
impl LiteralKind {
    pub(crate) fn builtin(self) -> &'static str {
        match self {
            Self::Null => "Null",
            Self::Boolean => "Bool",
            Self::Number => "Number",
            Self::String => "String",
        }
    }
}
pub(crate) struct LiteralValue {
    pub plan: Expr,
    pub dtype: Type,
    pub nullable: bool,
}
/// Arithmetic temporal operands retain the literal's actual carrier. A plain
/// number cannot become an instant or duration merely by sharing its receiver.
/// Other anchoring (including nominal comparisons) stays with its caller.
pub(crate) fn binary_literal(
    kind: LiteralKind,
    value: &crate::datum::Datum,
    expected: &Type,
    types: &crate::temporal::Types,
) -> Result<LiteralValue, crate::CoreError> {
    let expected = if crate::temporal::is_temporal(expected, types)? {
        None
    } else {
        Some(expected)
    };
    literal(kind, value, expected, types, false)
}
pub(crate) fn literal(
    kind: LiteralKind,
    value: &crate::datum::Datum,
    expected: Option<&Type>,
    types: &crate::temporal::Types,
    display_names: bool,
) -> Result<LiteralValue, crate::CoreError> {
    let carrier = types.require(kind.builtin())?;
    let dtype = expected.unwrap_or(carrier);
    let is_null = matches!(kind, LiteralKind::Null);
    let actual_kind = carrier.storage_kind()?;
    let expected_kind = dtype.storage_kind()?;
    crate::metrics::require_literal(is_null, actual_kind, expected_kind, display_names)?;
    let plan = if is_null {
        Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Null {},
        }))
    } else {
        let nonfinite = value
            .get("nonfinite")
            .and_then(crate::datum::Datum::as_bool)
            == Some(true);
        Expr::Node(Box::new(Expression {
            meta: Metadata {
                nonfinite: nonfinite.then_some(true),
                ..Default::default()
            },
            kind: ExpressionKind::Literal {
                value: if nonfinite {
                    crate::datum::Datum::Null
                } else {
                    value.clone()
                },
            },
        }))
    };
    Ok(LiteralValue {
        plan,
        dtype: dtype.clone(),
        nullable: is_null,
    })
}
