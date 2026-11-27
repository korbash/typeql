//! Scalar carriers shared by column binding, projection and dialect lowering.
use super::{
    Compiler, Expression, ExpressionKind, Guard, Id, Operator, Result, ScalarCall, Sql, SqlPart,
    SqlSyntax, StorageKind, FACT, KEY,
};
pub(crate) use crate::model::PhysicalType;
use crate::semantic_plan::{dates::Unit, identity::BuiltinKind, Type};
use crate::sets::{Node, Predicate};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Conversion {
    Exact,
    Lossy,
    Fallible,
}

pub(crate) enum LogicalScalar<'a> {
    Type(&'a Type),
    Declared(StorageKind),
}

impl<'a> From<&'a Type> for LogicalScalar<'a> {
    fn from(value: &'a Type) -> Self {
        Self::Type(value)
    }
}

impl From<StorageKind> for LogicalScalar<'_> {
    fn from(value: StorageKind) -> Self {
        Self::Declared(value)
    }
}

impl PhysicalType {
    pub(crate) fn logical<'a>(value: impl Into<LogicalScalar<'a>>) -> Result<Self> {
        let kind = match value.into() {
            LogicalScalar::Declared(kind) => kind,
            LogicalScalar::Type(dtype) => {
                let dtype = dtype.without_null(&Type::builtin(BuiltinKind::Null))?;
                let kind = dtype.storage_kind()?;
                if kind == StorageKind::Number {
                    let integer =
                        Type::refined(Type::builtin(BuiltinKind::Number), Predicate::Integer);
                    if dtype.subtype(&integer)? {
                        return Ok(Self::Int);
                    }
                }
                if kind == StorageKind::DateTime && date_only(&dtype) {
                    return Ok(Self::Date);
                }
                kind
            }
        };
        Ok(match kind {
            StorageKind::Boolean => Self::Bool,
            StorageKind::Number => Self::Decimal,
            StorageKind::String | StorageKind::Null => Self::Text,
            StorageKind::Date => Self::Date,
            StorageKind::DateTime => Self::Timestamp,
            StorageKind::Time => Self::Time,
            StorageKind::Any => Self::Variant,
            _ => return Err(format!("no SQL type for {kind}").into()),
        })
    }

    pub(crate) fn projection(self) -> &'static str {
        match self {
            Self::Bool => "boolean",
            Self::Int => "integer",
            Self::Decimal => "number",
            Self::Double => "double",
            Self::Text => "string",
            Self::Date => "date",
            Self::Timestamp => "datetime",
            Self::Time => "time",
            Self::Variant => "any",
        }
    }

    pub(super) fn variant_tag(self) -> &'static str {
        match self {
            Self::Int => "INTEGER",
            Self::Text => "VARCHAR",
            _ => self.name(),
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Bool => "BOOLEAN",
            Self::Int => "NUMBER(38,0)",
            Self::Decimal => "DECFLOAT",
            Self::Double => "DOUBLE",
            Self::Text => "VARCHAR",
            Self::Date => "DATE",
            Self::Timestamp => "TIMESTAMP_TZ",
            Self::Time => "TIME",
            Self::Variant => "VARIANT",
        }
    }

    pub(super) fn conversion(self, target: Self) -> Conversion {
        use Conversion::*;
        use PhysicalType::*;
        match (self, target) {
            (a, b) if a == b => Exact,
            (_, Variant) | (Int, Decimal) | (Date, Timestamp) | (Bool, Int) => Exact,
            (Int | Decimal, Double) | (Decimal, Int) | (Timestamp, Date | Time) => Lossy,
            (Int | Decimal | Double | Bool | Date | Timestamp | Time | Variant, Text) => Exact,
            _ => Fallible,
        }
    }

    pub(super) fn merge(left: Option<Self>, right: Option<Self>) -> Option<Self> {
        match (left, right) {
            (Some(left), Some(right)) => Some(left.common(right)),
            (None, other) | (other, None) => other,
        }
    }

    pub(super) fn common(self, other: Self) -> Self {
        match (self, other) {
            (left, right) if left == right => left,
            (Self::Int, Self::Decimal) | (Self::Decimal, Self::Int) => Self::Decimal,
            (Self::Date, Self::Timestamp) | (Self::Timestamp, Self::Date) => Self::Timestamp,
            _ => Self::Variant,
        }
    }
}

/// Conversion proofs belong to the operation that consumes them.
pub(super) enum CastPolicy<'a> {
    Exact,
    Guarded(&'a Guard),
    Try,
    Explicit,
    /// The logical result has already been narrowed to Integer. The decimal
    /// operand is only its SQL carrier, for example FLOOR on a Decimal input.
    RefinedInteger(Option<&'a Guard>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum CastMode {
    Exact,
    Guarded,
    Try,
    Explicit,
    RefineInteger,
}

pub(super) fn convert(
    value: &Sql,
    source: PhysicalType,
    target: PhysicalType,
    policy: CastPolicy<'_>,
) -> Result<Sql> {
    if source == target {
        return Ok(value.clone());
    }
    if value.is_literal_null() {
        return Ok(typed_null(target));
    }
    let conversion = source.conversion(target);
    let (mode, guard) = match (conversion, policy) {
        (Conversion::Exact, _) => (CastMode::Exact, None),
        (Conversion::Fallible, CastPolicy::Try) => (CastMode::Try, None),
        (Conversion::Fallible, CastPolicy::Guarded(guard)) => {
            (CastMode::Guarded, Some(guard.fragment()))
        }
        (Conversion::Lossy, CastPolicy::Explicit) => (CastMode::Explicit, None),
        (Conversion::Lossy, CastPolicy::RefinedInteger(guard))
            if source == PhysicalType::Decimal && target == PhysicalType::Int =>
        {
            (CastMode::RefineInteger, guard.map(SqlPart::fragment))
        }
        _ => {
            return Err(format!(
                "no checked SQL conversion from {} to {}",
                source.name(),
                target.name()
            )
            .into())
        }
    };
    let op = if target == PhysicalType::Variant {
        super::relation::ValueOp::Variant
    } else {
        super::relation::ValueOp::Cast {
            source,
            target,
            mode,
        }
    };
    Ok(Sql::value(op, [value.clone()].into_iter().chain(guard)))
}

pub(crate) fn refinement(value: Id, carrier: PhysicalType) -> Expression {
    Expression {
        meta: crate::formula::Metadata {
            physical_type: Some(carrier),
            ..Default::default()
        },
        kind: ExpressionKind::Call {
            name: "scalar_refinement".into(),
            arguments: vec![value],
        },
    }
}

pub(super) fn typed_null(target: PhysicalType) -> Sql {
    Sql::value(super::ValueOp::TypedNull(target), [])
}

pub(super) fn print_null(
    target: PhysicalType,
    out: &mut std::fmt::Formatter<'_>,
) -> std::fmt::Result {
    write!(out, "CAST(NULL AS {})", target.name())
}

pub(super) fn guarded(condition: Sql) -> Guard {
    Guard {
        outer: None,
        test: super::GuardTest::Condition(condition),
    }
}

pub(super) fn cast_scalar(
    value: &Sql,
    source: PhysicalType,
    target: PhysicalType,
    mode: CastMode,
) -> Sql {
    let name = target.name();
    match (target, mode) {
        (PhysicalType::Text, _) if source == PhysicalType::Variant => {
            sql!("TO_VARCHAR(", value, ")")
        }
        (PhysicalType::Timestamp, _) if source == PhysicalType::Date => {
            sql!(
                "TO_TIMESTAMP_TZ(TO_CHAR(",
                value,
                ", 'YYYY-MM-DD') || 'T00:00:00+00:00')"
            )
        }
        (PhysicalType::Text, _) if source == PhysicalType::Timestamp => sql!(
            "TO_CHAR(CONVERT_TIMEZONE('UTC', ",
            value,
            r###"), 'YYYY-MM-DD"T"HH24:MI:SS.FF9"Z"')"###
        ),
        (PhysicalType::Text, _) if source == PhysicalType::Date => {
            sql!("TO_CHAR(", value, ", 'YYYY-MM-DD')")
        }
        (PhysicalType::Decimal, CastMode::Try) if source == PhysicalType::Text => {
            sql!("TRY_TO_DECFLOAT(", value, ")")
        }
        (PhysicalType::Decimal, CastMode::Try) => {
            sql!("TRY_TO_DECFLOAT(TO_VARCHAR(", value, "))")
        }
        (PhysicalType::Variant, _) => sql!("TO_VARIANT(", value, ")"),
        (_, CastMode::Try) if source == PhysicalType::Text => {
            sql!("TRY_CAST(", value, " AS ", name, ")")
        }
        (_, CastMode::Try) => sql!("TRY_CAST(TO_VARCHAR(", value, ") AS ", name, ")"),
        _ => sql!("CAST(", value, " AS ", name, ")"),
    }
}

fn date_only(dtype: &Type) -> bool {
    match dtype.set_node() {
        Some(Node::Literal { primitive, .. }) => date_only(primitive),
        Some(Node::Union { parts }) => parts.iter().all(date_only),
        Some(Node::Intersection { parts }) => parts.iter().any(date_only),
        _ => matches!(
            dtype.predicate(),
            Some(Predicate::Temporal {
                unit: Some(Unit::Day | Unit::Week | Unit::Month | Unit::Quarter | Unit::Year),
                ..
            })
        ),
    }
}

impl Compiler {
    pub(super) fn scalar_carrier(&mut self, id: Id) -> Result<Option<PhysicalType>> {
        Ok(self.expression_properties(id)?.carrier)
    }

    pub(super) fn infer_carrier(
        &mut self,
        expression: &Expression,
    ) -> Result<Option<PhysicalType>> {
        use crate::datum::Datum;
        use ExpressionKind::*;
        use PhysicalType as P;
        if let Some(carrier) = expression.meta.physical_type {
            if !matches!(expression.kind, In { .. } | InQuery { .. }) {
                return Ok(Some(carrier));
            }
        }
        let typed_column = |plan, name: &str| {
            Ok::<_, crate::CoreError>(
                self.plan(plan)?
                    .schema
                    .iter()
                    .find(|column| column.name == name)
                    .and_then(|column| column.physical_type),
            )
        };
        Ok(match expression.kind.clone() {
            Field { plan, name } => typed_column(plan, &name)?,
            Property { name, .. } => match expression.meta.target_plan {
                Some(plan) => typed_column(plan, &name)?,
                None => None,
            },
            MetricRelation { value, .. } => self.scalar_carrier(value)?,
            KeyedValue { carrier, .. } => self.scalar_carrier(carrier)?,
            Literal {
                value: Datum::Boolean(_),
            }
            | Compare { .. }
            | Boolean { .. }
            | NullCheck { .. }
            | In { .. }
            | InQuery { .. } => Some(P::Bool),
            Literal {
                value: Datum::Integer(_) | Datum::Unsigned(_),
            } => Some(P::Int),
            Literal {
                value: Datum::Number(_),
            } => Some(P::Decimal),
            Literal {
                value: Datum::String(_),
            } => Some(P::Text),
            Unit {} => Some(P::Variant),
            Null {} | Literal { value: Datum::Null } => None,
            Case { branches, default } => self.common_physical(
                branches
                    .iter()
                    .map(|branch| branch.then_value)
                    .chain([default]),
            )?,
            Coalesce { arguments } => self.common_physical(arguments)?,
            Binary {
                operator: Operator::Divide,
                ..
            } => Some(P::Decimal),
            Binary { left, right, .. } => self.common_physical([left, right])?,
            Call { name, arguments } => match name.as_str() {
                "normalize_time_carrier" => self.scalar_carrier(arguments[0])?.map(|source| {
                    if source == P::Date {
                        P::Timestamp
                    } else {
                        source
                    }
                }),
                "to_number" | "cast_number" | "lookup_number" => Some(P::Decimal),
                "to_double" => Some(P::Double),
                "cast_string" | "number_text" | "to_varchar" | "lookup_text" => Some(P::Text),
                "cast_date" | "to_date" | "utc_week" => Some(P::Date),
                "to_timestamp" | "cast_timestamp" | "to_timestamp_tz" | "utc_date" => {
                    Some(P::Timestamp)
                }
                "utc_period_day" | "utc_period_week" | "utc_period_month"
                | "utc_period_quarter" | "utc_period_year" | "period_day" | "period_week"
                | "period_month" | "period_quarter" | "period_year" => Some(P::Date),
                "utc_period_second" | "utc_period_minute" | "utc_period_hour" | "period_second"
                | "period_minute" | "period_hour" => Some(P::Timestamp),
                "tuple" | "to_variant" | KEY => Some(P::Variant),
                _ => ScalarCall::from_name(&name).and_then(|call| {
                    if let SqlSyntax::Cast(target) = call.syntax() {
                        return Some(target);
                    }
                    // The scalar operation table is also the result contract
                    // for a value carried into a tuple or a union.
                    match call.signature().1 {
                        "Bool" => Some(P::Bool),
                        "Number" => Some(P::Decimal),
                        "String" => Some(P::Text),
                        "Date" => Some(P::Date),
                        "Time" => Some(P::Timestamp),
                        "TimeOfDay" => Some(P::Time),
                        _ => None,
                    }
                }),
            },
            Aggregate {
                name: crate::formula::Aggregate::Count | crate::formula::Aggregate::Uniq,
                ..
            } => Some(P::Int),
            Aggregate {
                name: crate::formula::Aggregate::Avg,
                ..
            } => Some(P::Decimal),
            Aggregate { metric, .. } => self.scalar_carrier(metric)?,
            _ => None,
        })
    }

    fn common_physical(
        &mut self,
        values: impl IntoIterator<Item = Id>,
    ) -> Result<Option<PhysicalType>> {
        let mut common = None;
        for id in values {
            common = PhysicalType::merge(common, self.scalar_carrier(id)?);
        }
        Ok(common)
    }

    pub(super) fn statically_tagged(
        &mut self,
        mut value: Id,
    ) -> Result<Option<(&'static str, Id)>> {
        loop {
            match self.expr(value)?.kind {
                ExpressionKind::Call { name, arguments } if name == "to_variant" => {
                    let [carrier] = arguments.as_slice() else {
                        return Ok(None);
                    };
                    value = *carrier;
                }
                ExpressionKind::Call { name, .. } if name == "tuple" || name == KEY => {
                    return Ok(Some(("ARRAY", value)));
                }
                ExpressionKind::Unit {} => return Ok(Some(("ARRAY", value))),
                _ => break,
            }
        }
        Ok(self
            .scalar_carrier(value)?
            .filter(|carrier| *carrier != PhysicalType::Variant)
            .map(|carrier| (carrier.variant_tag(), value)))
    }

    /// Whether a rendered value can be SQL NULL. Only bound non-null
    /// columns, fact keys and non-null literals are known to be present.
    pub(super) fn may_be_null(&mut self, id: Id) -> Result<bool> {
        Ok(self.expression_properties(id)?.nullable)
    }

    pub(super) fn infer_nullability(&mut self, expression: &Expression) -> Result<bool> {
        Ok(match &expression.kind {
            ExpressionKind::Field { name, .. } if name == KEY || name == FACT => false,
            ExpressionKind::Field { plan, name } => self
                .plan(*plan)?
                .schema
                .iter()
                .find(|column| column.name == *name)
                .is_none_or(|column| column.nullable),
            ExpressionKind::Literal { value } => value.is_null(),
            ExpressionKind::Unit {} => false,
            ExpressionKind::Parameter { .. } => expression
                .meta
                .value_type
                .as_ref()
                .is_none_or(|data| data.nullable),
            // A fact key is null exactly when its carrier is null.
            ExpressionKind::Call { name, arguments } if name == KEY => match arguments.get(1) {
                Some(&carrier) => self.may_be_null(carrier)?,
                None => false,
            },
            ExpressionKind::Call { name, .. } => name != "tuple",
            _ => true,
        })
    }
}

fn decimal_double(value: &Sql) -> Sql {
    // Snowflake's positional format can round small DOUBLEs to zero and can
    // switch to scientific notation for large ones. TME is its text-minimal
    // scientific format. Move the decimal point without rounding its digits.
    let scientific = sql!("TO_CHAR(", value, ", 'TME')");
    let mantissa = sql!("SPLIT_PART(", scientific, ", 'E', 1)");
    let digits = sql!("REPLACE(LTRIM(", mantissa, ", '-'), '.', '')");
    let point = sql!("(1 + ", scientific_exponent(&scientific), ")");
    let sign = sql!("CASE WHEN ", value, " < 0 THEN '-' ELSE '' END");
    sql!(
        "CASE ",
        value,
        " WHEN TO_DOUBLE('NaN') THEN 'NaN' WHEN TO_DOUBLE('inf') THEN 'inf' WHEN TO_DOUBLE('-inf') THEN '-inf' ELSE (",
        sign,
        " || ",
        place_decimal_point(&digits, &point),
        ") END"
    )
}

fn decimal_fixed(value: &Sql) -> Sql {
    // Snowflake keeps the scale of NUMBER when converting to VARCHAR, e.g.
    // 42.00::NUMBER(10,2) displays as 42.00 and AVG may display 1.500000.
    // Strip the fractional padding while preserving integers such as 420.
    let text = sql!("TO_VARCHAR(", value, ")");
    sql!(
        "CASE WHEN ",
        text,
        " LIKE '%.%' THEN RTRIM(RTRIM(",
        text,
        ", '0'), '.') ELSE ",
        text,
        " END"
    )
}

fn decimal_variant(value: &Sql) -> Sql {
    // VARIANT can serialize a fixed-point value with an exponent. Casting the
    // whole value to NUMBER would apply one fixed scale and could round it.
    // Normalize the coefficient as digits, keeping the original scale in
    // the decimal-point position.
    let scientific = sql!("UPPER(TO_VARCHAR(", value, "))");
    let mantissa = sql!("SPLIT_PART(", scientific, ", 'E', 1)");
    let unsigned = sql!("LTRIM(", mantissa, ", '-')");
    let original = sql!("REPLACE(", unsigned, ", '.', '')");
    let coefficient = sql!("COALESCE(NULLIF(LTRIM(", original, ", '0'), ''), '0')");
    let digits = sql!("RTRIM(", coefficient, ", '0')");
    let point = sql!(
        "(LENGTH(SPLIT_PART(",
        unsigned,
        ", '.', 1)) + ",
        scientific_exponent(&scientific),
        " - LENGTH(",
        original,
        ") + LENGTH(",
        coefficient,
        "))"
    );
    let sign = sql!("CASE WHEN ", mantissa, " LIKE '-%' THEN '-' ELSE '' END");
    let scientific = sql!(
        "CASE WHEN ",
        digits,
        " = '' THEN '0' ELSE (",
        sign,
        " || ",
        place_decimal_point(&digits, &point),
        ") END"
    );
    sql!(
        "CASE WHEN UPPER(TO_VARCHAR(",
        value,
        ")) LIKE '%E%' THEN ",
        scientific,
        " ELSE ",
        decimal_fixed(value),
        " END"
    )
}

fn scientific_exponent(scientific: &Sql) -> Sql {
    let text = sql!("SPLIT_PART(", scientific, ", 'E', 2)");
    cast_scalar(&text, PhysicalType::Text, PhysicalType::Int, CastMode::Try)
}

fn place_decimal_point(digits: &Sql, point: &Sql) -> Sql {
    sql!(
        "CASE WHEN ",
        point,
        " <= 0 THEN '0.' || REPEAT('0', -",
        point,
        ") || ",
        digits,
        " WHEN ",
        point,
        " >= LENGTH(",
        digits,
        ") THEN ",
        digits,
        " || REPEAT('0', ",
        point,
        " - LENGTH(",
        digits,
        ")) ELSE SUBSTR(",
        digits,
        ", 1, ",
        point,
        ") || '.' || SUBSTR(",
        digits,
        ", ",
        point,
        " + 1) END"
    )
}

/// Canonical display for a payload whose physical type is already known.
pub(super) fn display(value: &Sql, physical: PhysicalType, mask: u8) -> Sql {
    use PhysicalType::*;
    match physical {
        Int => sql!("TO_VARCHAR(", value, ")"),
        Decimal => decimal_variant(value),
        Double => decimal_double(value),
        Text => value.clone(),
        Bool => sql!(
            "CASE WHEN ",
            value,
            " IS NULL THEN NULL WHEN ",
            value,
            " THEN 'true' ELSE 'false' END"
        ),
        Date => sql!("TO_CHAR(", value, ", 'YYYY-MM-DD')"),
        Timestamp if mask & 2 != 0 => sql!(
            r###"TO_CHAR(CONVERT_TIMEZONE('UTC', "###,
            value,
            r###"), 'YYYY-MM-DD"T"HH24:MI:SS.FF9TZH:TZM')"###
        ),
        Timestamp => display(
            &cast_scalar(value, Timestamp, Date, CastMode::Explicit),
            Date,
            mask,
        ),
        Time => sql!("TO_CHAR(", value, ", 'HH24:MI:SS.FF9')"),
        Variant => display_variant(value, mask),
    }
}

fn display_variant(value: &Sql, mask: u8) -> Sql {
    use PhysicalType::*;
    let mut sql = sql!("CASE TYPEOF(TO_VARIANT(", value, "))");
    for (physical, enabled) in [
        (Bool, mask & 4 != 0),
        (Date, mask & 1 != 0),
        (Time, mask & 8 != 0),
        (Timestamp, mask & 3 != 0),
        (Double, mask & 16 != 0),
    ] {
        if enabled {
            // The emitted CASE tests this payload's carrier before a cast.
            let payload = cast_scalar(value, Variant, physical, CastMode::Guarded);
            let text = display(&payload, physical, mask);
            let tags: &[_] = if physical == Timestamp {
                &["TIMESTAMP_NTZ", "TIMESTAMP_LTZ", "TIMESTAMP_TZ"]
            } else {
                &[physical.variant_tag()]
            };
            for tag in tags {
                sql.push(sql!(" WHEN '", *tag, "' THEN ", text));
            }
        }
    }
    if mask & 16 != 0 {
        let decimal = decimal_variant(value);
        sql.push(sql!(
            " WHEN 'DECIMAL' THEN ",
            decimal,
            " WHEN 'DECFLOAT' THEN ",
            decimal,
            " WHEN 'INTEGER' THEN ",
            decimal_fixed(value)
        ));
    }
    sql.push(sql!(" ELSE TO_VARCHAR(", value, ") END"));
    sql
}

pub(super) fn date_literal(value: &Sql, datum: &crate::datum::Datum) -> Option<Sql> {
    let text = datum.as_str().filter(|text| text.len() == 10)?;
    crate::temporal::timestamp_parts(text)?;
    Some(
        cast_scalar(
            value,
            PhysicalType::Text,
            PhysicalType::Date,
            CastMode::Exact,
        )
        .typed_nullable(PhysicalType::Date, false),
    )
}

pub(super) fn decimal_literal(value: &Sql) -> Sql {
    sql!("TO_DECFLOAT(", value, ")").typed_nullable(PhysicalType::Decimal, false)
}

pub(super) fn decimal_dividend(value: &Sql) -> Sql {
    cast_scalar(
        value,
        PhysicalType::Decimal,
        PhysicalType::Decimal,
        CastMode::Exact,
    )
}

pub(super) fn temporal_fill(target: PhysicalType, value: &'static str) -> Sql {
    cast_scalar(
        &Sql::from(value),
        PhysicalType::Text,
        target,
        CastMode::Exact,
    )
}

pub(super) fn one_of_conflict(count: &Sql) -> Sql {
    sql!("CASE WHEN ", count, " = 1 THEN 1 ELSE TO_DOUBLE('TypeQL one_of: conflicting metric values for one fact; variants=' || TO_VARCHAR(", count, ")) END = 1")
}

pub(super) fn parse_number(value: &Sql, format: Option<&Sql>) -> Result<Sql> {
    if let Some(format) = format {
        Ok(sql!("TRY_TO_DECFLOAT(", value, ", ", format, ")").typed(PhysicalType::Decimal))
    } else {
        convert(
            value,
            PhysicalType::Text,
            PhysicalType::Decimal,
            CastPolicy::Try,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn implicit_conversion_rejects_loss_even_inside_a_guard() {
        let value = Sql::column("row", "integer");
        let guard = guarded(Sql::column("row", "selected"));
        for policy in [
            CastPolicy::Exact,
            CastPolicy::Guarded(&guard),
            CastPolicy::Try,
        ] {
            assert!(convert(&value, PhysicalType::Int, PhysicalType::Double, policy).is_err());
        }
        assert!(convert(
            &value,
            PhysicalType::Int,
            PhysicalType::Double,
            CastPolicy::Explicit
        )
        .is_ok());
    }
}
