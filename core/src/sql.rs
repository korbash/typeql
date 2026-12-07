//! SQL of display requests: the planner builds a relational query from cell
//! plans and recovery records; the relational passes place it and print it.
use crate::model::{Column, StorageKind};
use crate::operations::{ScalarCall, SqlSyntax};
use serde::{Deserialize, Serialize};

pub(crate) mod planner;
mod relation;
pub(crate) const SHAPE_MATCHES: &str = "matches_value_shape";
pub(crate) mod scalar;
#[cfg(test)]
mod tests;
use relation::{Call, Guard, GuardTest, NativeOp, Shape, Sql, ValueOp};
use scalar::{recover, typed_null, widen, PhysicalType};

type Result<T> = std::result::Result<T, crate::CoreError>;

fn numbered_name(prefix: &str, index: usize) -> String {
    let mut name = String::from(prefix);
    name.push_str(&index.to_string());
    name
}

fn literal(value: &crate::datum::Datum) -> Result<Sql> {
    use crate::datum::Datum;
    let value = match value {
        Datum::Null => return Ok(Sql::null()),
        Datum::Boolean(v) => Sql::bool(*v),
        Datum::Integer(v) => Sql::int(*v),
        Datum::Unsigned(v) => Sql::int(*v),
        Datum::Number(v) if v.is_finite() => {
            let decimal = v.to_string();
            // An exponent literal would be read as FLOAT by Snowflake.
            // Use fixed-point syntax when it fits NUMBER and DECFLOAT otherwise.
            if decimal.bytes().filter(u8::is_ascii_digit).count() > 38 {
                scalar::decimal_literal(&Sql::text(decimal))
            } else {
                Sql::decimal(*v)
            }
        }
        Datum::String(v) => Sql::text(v.clone()),
        _ => {
            return Err(crate::CoreError::Internal(
                "unsupported SQL literal type".into(),
            ))
        }
    };
    let physical = value.physical();
    Ok(value.typed_nullable(physical, false))
}

fn scalar_display_text(value: &Sql, kinds: &[StorageKind], promote_date: bool) -> Result<Sql> {
    let mask = kinds.iter().fold(0, |mask, kind| {
        mask | match kind {
            StorageKind::Date => 1,
            StorageKind::DateTime => 2,
            StorageKind::Boolean => 4,
            StorageKind::Time => 8,
            StorageKind::Number => 16,
            _ => 0,
        }
    });
    Ok(Sql::value(ValueOp::Display { mask, promote_date }, [value.clone()]))
}

fn decimal_operand(value: &Sql, source: Option<PhysicalType>) -> Result<Sql> {
    if let Some(source @ (PhysicalType::Int | PhysicalType::Decimal)) = source {
        return widen(value, source, PhysicalType::Decimal);
    }
    if source == Some(PhysicalType::Double) {
        return Ok(value.into());
    }
    recover(value, PhysicalType::Variant, PhysicalType::Decimal)
}

fn stored_element(value: Sql, position: usize) -> Sql {
    Sql::call(Call::Get, [value, Sql::int(position as u64)])
}

fn decode_stored(
    value: Sql,
    layout: &crate::model::StoredKey,
    path: &mut Vec<usize>,
    discriminator: &impl Fn(&[usize]) -> Option<Sql>,
    shape: &mut impl FnMut(&[String]) -> Shape,
) -> Result<Sql> {
    use crate::model::StoredKey;
    use PhysicalType as P;
    Ok(match layout {
        StoredKey::Scalar(P::Variant) | StoredKey::Nominal(_) => value,
        StoredKey::Scalar(carrier) => recover(&value, P::Variant, *carrier)?,
        StoredKey::ScalarUnion { kinds, unit: true } if kinds.is_empty() => Sql::case(
            [(
                value.is_null(true),
                Sql::value(ValueOp::Product(Shape::Unit), []),
            )],
            Sql::null(),
        ),
        StoredKey::ScalarUnion { kinds, unit } => {
            let mask = kinds
                .iter()
                .fold(0u16, |mask, kind| mask | (1 << (*kind as u8)));
            let tag = discriminator(path).ok_or_else(|| {
                crate::CoreError::Internal("mixed physical reading has no discriminator".into())
            })?;
            Sql::value(ValueOp::Decode { mask, unit: *unit }, [value, tag])
        }
        StoredKey::ScalarOrProduct { scalar, product } => {
            let tag = discriminator(path).ok_or_else(|| {
                crate::CoreError::Internal("mixed physical reading has no discriminator".into())
            })?;
            let is_array = Sql::binary(
                crate::formula::Operator::Equal,
                tag,
                Sql::text("ARRAY"),
                true,
            );
            let product = decode_stored(value.clone(), product, path, discriminator, shape)?;
            let scalar = decode_stored(value, scalar, path, discriminator, shape)?;
            Sql::case([(is_array, product)], scalar)
        }
        StoredKey::Product { roles, .. } => {
            let count = roles.len().max(2);
            let mut fields = Vec::with_capacity(count);
            for index in 0..count {
                // Stored arrays use the existing binary codec. Only this
                // decoder follows its slots, then emits the logical roles.
                let mut key = layout;
                let mut element = value.clone();
                let position = path.len();
                let prefix = count - (index + 1).max(2);
                for side in std::iter::repeat_n(0, prefix).chain([usize::from(index != 0)]) {
                    let StoredKey::Product { left, right, .. } = key else {
                        return Err(crate::CoreError::Internal("invalid storage tuple layout".into()));
                    };
                    key = if side == 0 { left } else { right };
                    element = stored_element(element, side);
                    path.push(side);
                }
                fields.push(decode_stored(element, key, path, discriminator, shape)?);
                path.truncate(position);
            }
            let product = Sql::value(ValueOp::Product(shape(roles)), fields);
            Sql::case([(value.is_null(true), product)], Sql::null())
        }
    })
}

fn catalog_value(column: &Column, value: &crate::datum::Datum) -> Result<Sql> {
    let Some(target) = column.physical_type else {
        return if value.is_null()
            || matches!(
                column.kind,
                StorageKind::Date | StorageKind::DateTime | StorageKind::Time
            ) {
            let target = PhysicalType::logical(column.kind)?;
            recover(&literal(value)?, PhysicalType::Text, target)
        } else {
            literal(value)
        };
    };
    if value.is_null() {
        return Ok(typed_null(target));
    }
    if target == PhysicalType::Decimal {
        return Ok(literal(value)?.typed(target));
    }
    if matches!(
        target,
        PhysicalType::Date | PhysicalType::Timestamp | PhysicalType::Time
    ) {
        if target == PhysicalType::Timestamp {
            let text = value.as_str().ok_or_else(|| {
                crate::CoreError::Internal("catalog timestamp must be text".into())
            })?;
            if let Some(utc) = crate::temporal::normalize_timestamp(text) {
                return Ok(scalar::timestamp_literal(&utc));
            }
            return Ok(scalar::timestamp_text(&literal(value)?, None, scalar::CastMode::Checked));
        }
        return recover(&literal(value)?, PhysicalType::Text, target);
    }
    if target == PhysicalType::Variant {
        return Ok(Sql::value(ValueOp::Variant, [literal(value)?]));
    }
    literal(value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ParameterRole {
    Value,
    RangeStart,
    RangeEnd,
    Set,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ParameterEncoding {
    JsonArray,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Parameter {
    pub name: String,
    pub binding: String,
    pub value_type: Option<String>,
    pub role: ParameterRole,
    pub parameter: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoding: Option<ParameterEncoding>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CompiledQuery {
    pub dialect: String,
    pub sql: String,
    pub parameters: Vec<Parameter>,
    pub result_columns: Vec<ResultColumn>,
}

/// The output schema after all display conversions and set operations.
#[derive(Debug, Deserialize, Serialize)]
pub struct ResultColumn {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ResultColumnType,
    pub nullable: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub enum ResultColumnType {
    Bool,
    Integer,
    Number,
    Double,
    String,
    Day,
    DateTime,
    Time,
    Variant,
}

/// `read_<12 hex>` of a stable hash of the physical table name.
fn table_alias(table: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(table.as_bytes());
    let hex = digest
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("read_{hex}")
}
