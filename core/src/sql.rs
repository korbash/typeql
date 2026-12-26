//! SQL of display requests: the planner builds a relational query from cell
//! plans and recovery records; the relational passes place it and print it.
use crate::model::{Column, StorageKind};
use serde::{Deserialize, Serialize};

pub(crate) mod data_tests;
pub(crate) mod document;
pub(crate) use data_tests::fact_predicate;
pub(crate) mod planner;
mod refresh_impact;
pub(crate) mod refresh_input;
pub(crate) mod refresh_integrity;
pub(crate) mod refresh_write;
mod relation;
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
    storage: Option<&crate::model::DocumentFormat>,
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
            let product = decode_stored(value.clone(), storage, product, path, discriminator, shape)?;
            let scalar = decode_stored(value, storage, scalar, path, discriminator, shape)?;
            Sql::case([(is_array, product)], scalar)
        }
        StoredKey::Product { .. } if path.is_empty() && document::fixed(layout) => {
            document::decode(value, storage, layout, shape)?
        }
        StoredKey::Product { fields } => {
            let mut values = Vec::with_capacity(fields.len());
            for (index, (_, key)) in fields.iter().enumerate() {
                let element = stored_element(value.clone(), index);
                path.push(index);
                values.push(decode_stored(element, storage, key, path, discriminator, shape)?);
                path.pop();
            }
            let roles = fields.iter().map(|(role, _)| role.clone()).collect::<Vec<_>>();
            let product = Sql::value(ValueOp::Product(shape(&roles)), values);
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

/// One source operand of a normalized SELECT. The UTF-8 byte range covers
/// only the relation, never an alias, predicate or user value. A batches
/// read refers to its owner. None requests the whole row, Some(empty) its
/// multiplicity only.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct RelationRead {
    pub scan: String,
    pub batches: bool,
    pub columns: Option<std::collections::BTreeSet<String>>,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CompiledQuery {
    /// Carried only by the internal saved-read response, not the public UI.
    #[serde(skip)]
    pub reads: Vec<RelationRead>,
    pub dialect: String,
    pub sql: String,
    pub parameters: Vec<Parameter>,
    pub result_columns: Vec<ResultColumn>,
    /// The choice of tables of every recovery record the query reads that
    /// has alternatives (docs/sql-generation.md §7 p. 0).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materializations: Vec<MaterializationChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<crate::statistics::search::SearchReport>,
}

/// Why a query reads these tables of one set (semantics §5.4.2): what it
/// reads on the set's facts, the chosen tables and the sets of tables
/// considered and rejected.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct MaterializationChoice {
    /// The set the record recovers.
    pub set: String,
    /// The properties the query reads on the facts of the set.
    pub demand: Vec<String>,
    /// The chosen tables, by `namespace.name`.
    pub tables: Vec<String>,
    /// The table that enumerates the facts.
    pub enumerator: String,
    /// The table each demanded property is read from.
    pub sources: std::collections::BTreeMap<String, String>,
    /// The number of covering sets of tables minimal by inclusion: the
    /// alternatives a forced choice cycles through.
    pub alternatives: usize,
    /// Whether the choice was forced (a check of row independence).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forced: bool,
    /// The cover search was incomplete or needed a greedy fallback.
    /// The selected implementation is not certified least.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approximate: bool,
    pub rejected: Vec<RejectedTables>,
    /// The stages of aggregates over the same input and key as the set (an
    /// image) whose rows are read from its tables instead of grouping the
    /// input (semantics §5.4.2, item 4): their measures and whether this
    /// choice reads them (`table`) or, forced, builds them (`input`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<StageChoice>,
}

/// A stage of aggregates a record of its image can serve.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct StageChoice {
    pub measures: Vec<String>,
    pub source: String,
}

/// A considered set of tables and why it lost.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct RejectedTables {
    pub tables: Vec<String>,
    pub reason: String,
}

/// The output schema after all display conversions and set operations.
#[derive(Clone, Debug, Deserialize, Serialize)]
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

impl From<crate::model::PhysicalType> for ResultColumnType {
    fn from(physical: crate::model::PhysicalType) -> Self {
        use crate::model::PhysicalType;
        match physical {
            PhysicalType::Bool => ResultColumnType::Bool,
            PhysicalType::Int => ResultColumnType::Integer,
            PhysicalType::Decimal => ResultColumnType::Number,
            PhysicalType::Double => ResultColumnType::Double,
            PhysicalType::Text => ResultColumnType::String,
            PhysicalType::Date => ResultColumnType::Day,
            PhysicalType::Timestamp => ResultColumnType::DateTime,
            PhysicalType::Time => ResultColumnType::Time,
            PhysicalType::Variant => ResultColumnType::Variant,
        }
    }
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
