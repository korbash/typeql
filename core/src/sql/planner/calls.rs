//! Scalar calls of a formula: the operation table (`operations::SqlCall`)
//! identifies the call. Its SQL syntax is chosen here. The physical type of every
//! operand comes from its translated node.
use super::scope::RowsId;
use super::{defect, Planner, Result};
use crate::formula::{ExpressionKind, Operator};
use crate::operations::{SqlCall, ScalarOp};
use crate::semantic_plan::Expr;
use crate::sets::TextParser;
use crate::sql::relation::{Call, ValueOp};
use crate::sql::{scalar, scalar::PhysicalType, Sql};
use crate::storage::CellFormula;

impl Planner<'_> {
    pub(super) fn call(
        &mut self,
        formula: &CellFormula,
        name: &str,
        operands: &[Expr],
        rows: RowsId,
    ) -> Result<Sql> {
        let mut args = Vec::new();
        for operand in operands {
            args.push(self.expr(formula, operand, rows)?.sql);
        }
        let arg = |index: usize| {
            args.get(index).ok_or_else(|| {
                super::Failure::from(crate::CoreError::Invalid(format!(
                    "SQL call {name} has no argument {}",
                    index + 1
                )))
            })
        };
        let literal = |index: usize| match operands.get(index) {
            Some(Expr::Node(node)) => match &node.kind {
                ExpressionKind::Literal { value } => Some(value.clone()),
                _ => None,
            },
            _ => None,
        };
        let call = match SqlCall::from_name(name) {
            Some(SqlCall::Scalar(call)) => call,
            Some(SqlCall::Period { unit, utc: true }) => {
                return Ok(scalar::period(unit, scalar::in_utc(arg(0)?))?)
            }
            Some(SqlCall::Period { unit, utc: false }) => {
                return Ok(scalar::period(unit, arg(0)?.clone())?)
            }
            Some(SqlCall::DateDiff(unit)) => {
                return Ok(Sql::call(
                    Call::DateDiff,
                    [Sql::text(unit), arg(1)?.clone(), arg(0)?.clone()],
                ))
            }
            None => return defect(format!("call {name} outside the operation table")),
        };
        Ok(match call.operation() {
            ScalarOp::Cast(target) => {
                if target == PhysicalType::Date {
                    if let Some(value) = literal(0) {
                        if let Some(date) = scalar::date_literal(arg(0)?, &value) {
                            return Ok(date);
                        }
                    }
                }
                let source = arg(0)?.physical();
                if target == PhysicalType::Text && matches!(source, PhysicalType::Date | PhysicalType::Variant) {
                    // A cast on a flat union selects a payload of that kind.
                    // to_string() must instead format each present scalar.
                    super::display::text_of(arg(0)?.clone())?
                } else {
                    scalar::model_cast(arg(0)?, source, target, None)?
                }
            }
            ScalarOp::Conversion => {
                scalar::named_physical_conversion(name, &args).ok_or_else(|| {
                    crate::CoreError::Internal("conversion outside the conversion table".into())
                })?
            }
            ScalarOp::NumberText => {
                crate::sql::scalar_display_text(arg(0)?, &[crate::model::StorageKind::Number], false)?
            }
            // The text of a value read from a mixed (VARIANT) carrier.
            ScalarOp::Text => match arg(0)?.physical() {
                PhysicalType::Text => arg(0)?.clone(),
                _ => scalar::widen(arg(0)?, PhysicalType::Variant, PhysicalType::Text)?,
            },
            ScalarOp::IsUnit => Sql::value(ValueOp::IsUnit, [arg(0)?.clone()]),
            ScalarOp::Variant => Sql::value(ValueOp::Variant, [arg(0)?.clone()]),
            ScalarOp::TypeName => arg(0)?.clone().type_name(),
            ScalarOp::IsProduct => Sql::value(ValueOp::IsProduct, [arg(0)?.clone()]),
            ScalarOp::TryText(parser) => scalar::try_text(arg(0)?, parser)?,
            ScalarOp::Parse(parser) => {
                if parser == TextParser::Time && operands.len() == 1 {
                    if let Some(utc) = literal(0)
                        .as_ref()
                        .and_then(|value| value.as_str())
                        .and_then(crate::temporal::normalize_timestamp)
                    {
                        return Ok(scalar::timestamp_literal(&utc));
                    }
                }
                // A parse the type promises is total in SQL and without NULL
                // (`CastMode::Proven`): the promise is of facts, not of every
                // row it may be evaluated on (`operand_proof`).
                let promised = match operands {
                    [operand] => {
                        let null = crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
                        self.operand_proof(operand, rows, |dtype| parser.guaranteed_by(dtype, &null))?
                    }
                    _ => false,
                };
                let mode = if promised { scalar::CastMode::Proven } else { scalar::CastMode::Try };
                scalar::parse_text(arg(0)?, args.get(1), parser, mode)?
            }
            ScalarOp::ConvertTimezone => {
                Sql::call(Call::ConvertTimezone, [arg(1)?.clone(), arg(0)?.clone()])
            }
            ScalarOp::UtcDate => {
                let day = arg(0)?;
                scalar::widen(day, day.physical(), PhysicalType::Timestamp)?
            }
            ScalarOp::UtcWeek => scalar::utc_week(arg(0)?)?,
            ScalarOp::AddSeconds => {
                scalar::add_seconds(arg(0)?, arg(1)?, arg(0)?.physical() == PhysicalType::Date)?
            }
            ScalarOp::AddMonths => Sql::call(
                Call::DateAdd,
                [Sql::text("month"), arg(1)?.clone(), scalar::in_utc(arg(0)?)],
            ),
            ScalarOp::ElapsedSeconds => Sql::binary(
                Operator::Divide,
                Sql::call(
                    Call::DateDiff,
                    [Sql::text("nanosecond"), arg(1)?.clone(), arg(0)?.clone()],
                ),
                Sql::decimal(1000000000.0),
                true,
            ),
            ScalarOp::Tuple | ScalarOp::FactKey => {
                return defect(format!("call {name} as a scalar"))
            }
            ScalarOp::Function => {
                let Some(function) = Call::from_semantic(name) else {
                    return defect(format!("call {name} without SQL syntax"));
                };
                let result = Sql::call(function, args);
                // Rounding a DECFLOAT can leave its SQL carrier decimal.
                // Refine the rounded value before it enters a tuple or a
                // shared key, while the proof of integrality is available.
                if result.physical() == PhysicalType::Decimal
                    && crate::semantics::integer_operation(call, literal(1).and_then(|v| v.as_f64()))
                {
                    scalar::refine(&result, PhysicalType::Decimal, PhysicalType::Int, None)?
                } else {
                    result
                }
            }
        })
    }
}
