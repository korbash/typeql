//! SQL lowering over a closed graph, with plan IDs for sources and semantic targets.
use crate::formula::{Aggregate, ExpressionKind, Operator, Window};
use crate::model::{FactDomain, StorageKind};
use crate::operations::{ScalarCall, SqlSyntax};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

#[macro_use]
mod relation;
mod branches;
mod facts;
pub(crate) use facts::tuple_role_tag;
pub(crate) mod scalar;
use facts::{has_fact_domain, KeyShape, FACT, KEY};
use relation::{
    Clause, ColumnRef, From, Guard, GuardTest, JoinClause, JoinKey, JoinOperand, JoinSql, Query,
    RelationRef, Select, Sql, SqlPart, ValueOp,
};
use scalar::{convert, CastPolicy, Conversion, PhysicalType};

type Id = usize;
type Result<T> = std::result::Result<T, crate::CoreError>;

pub use crate::formula::Expression;
pub use crate::model::{Column, Plan, Relation, Source};
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Entry {
    pub name: String,
    pub expression: Id,
}
#[derive(Clone, Debug)]
pub struct Graph {
    pub expressions: crate::formula::Expressions,
    pub plans: Vec<Relation>,
    pub entries: Vec<Entry>,
    pub source: Source,
}

pub fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
pub fn qualified(value: &str) -> String {
    value.split('.').map(quote).collect::<Vec<_>>().join(".")
}
fn label(value: &str) -> String {
    value
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}
fn literal(value: &crate::datum::Datum) -> Result<Sql> {
    use crate::datum::Datum;
    use PhysicalType as P;
    let (text, physical) = match value {
        Datum::Null => return Ok(Sql::null()),
        Datum::Boolean(v) => (if *v { "TRUE" } else { "FALSE" }.to_owned(), P::Bool),
        Datum::Integer(v) => (v.to_string(), P::Int),
        Datum::Unsigned(v) => (v.to_string(), P::Int),
        Datum::Number(v) if v.is_finite() => {
            let mut decimal = v.to_string();
            // An exponent literal would be read as FLOAT by Snowflake.
            // Use a fixed-point literal when it fits NUMBER, and retain the
            // decimal digits with DECFLOAT only outside that range.
            if decimal.bytes().filter(u8::is_ascii_digit).count() > 38 {
                return Ok(sql!("TO_DECFLOAT(", literal(&decimal.into())?, ")").typed(P::Decimal));
            }
            if !decimal.contains('.') {
                decimal.push_str(".0");
            }
            (decimal, P::Decimal)
        }
        Datum::String(v) => (
            format!("'{}'", v.replace('\\', "\\\\").replace('\'', "''")),
            P::Text,
        ),
        _ => return Err("unsupported SQL literal type".into()),
    };
    Ok(Sql::from(text).typed(physical))
}

fn sql_type(kind: StorageKind) -> Result<&'static str> {
    Ok(PhysicalType::storage(kind)?.name())
}

fn timestamp_text(value: &Sql, format: Option<&Sql>) -> Sql {
    if let Some(format) = format {
        let has_offset = sql!("CONTAINS(UPPER(", format, "), 'TZH')");
        return Sql::case(
            [(
                has_offset,
                sql!("TO_TIMESTAMP_TZ(", value, ", ", format, ")"),
            )],
            sql!(
                "TO_TIMESTAMP_TZ(",
                value,
                " || ' +00:00', ",
                format,
                " || ' TZH:TZM')"
            ),
        );
    }
    let value = sql!("TRIM(", value, ")");
    let time = sql!("SUBSTR(", value, ", 11)");
    let has_offset = sql!(
        "(UPPER(SUBSTR(",
        value,
        ", -1)) = 'Z' OR CONTAINS(",
        time,
        ", '+') OR CONTAINS(",
        time,
        ", '-'))"
    );
    let input = Sql::case(
        [
            (has_offset, value.clone()),
            (
                sql!("LENGTH(", value, ") = 10"),
                sql!(value, " || ' 00:00:00+00:00'"),
            ),
        ],
        sql!(value, " || '+00:00'"),
    );
    sql!("TO_TIMESTAMP_TZ(", input, ")")
}

fn decimal_double(value: &Sql) -> Sql {
    // Snowflake's positional format can round small DOUBLEs to zero and can
    // switch to scientific notation for large ones. TME is its text-minimal
    // scientific format. Move the decimal point without rounding its digits.
    let value = sql!("TO_DOUBLE(", value, ")");
    let scientific = sql!("TO_CHAR(", value, ", 'TME')");
    let mantissa = sql!("SPLIT_PART(", scientific, ", 'E', 1)");
    let digits = sql!("REPLACE(LTRIM(", mantissa, ", '-'), '.', '')");
    let point = sql!(
        "(1 + CAST(SPLIT_PART(",
        scientific,
        ", 'E', 2) AS INTEGER))"
    );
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
    // Only the integer coefficient is converted to NUMBER(38,0), while the
    // original scale is retained separately in the decimal-point position.
    let scientific = sql!("UPPER(TO_VARCHAR(", value, "))");
    let mantissa = sql!("SPLIT_PART(", scientific, ", 'E', 1)");
    let unsigned = sql!("LTRIM(", mantissa, ", '-')");
    let original = sql!("REPLACE(", unsigned, ", '.', '')");
    let coefficient = sql!("TO_VARCHAR(TO_NUMBER(", original, ", 38, 0))");
    let digits = sql!("RTRIM(", coefficient, ", '0')");
    let point = sql!(
        "(LENGTH(SPLIT_PART(",
        unsigned,
        ", '.', 1)) + CAST(SPLIT_PART(",
        scientific,
        ", 'E', 2) AS INTEGER) - LENGTH(",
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

fn display_date(value: &Sql) -> Sql {
    // Snowflake can convert a TIMESTAMP to DATE after it is extracted from
    // VARIANT. Converting a VARIANT that contains a TIMESTAMP directly fails.
    let variant = sql!("TO_VARIANT(", value, ")");
    sql!(
        "CASE WHEN TYPEOF(",
        variant,
        ") IN ('TIMESTAMP_NTZ', 'TIMESTAMP_LTZ', 'TIMESTAMP_TZ') THEN CAST(TO_TIMESTAMP_TZ(",
        variant,
        ") AS DATE) ELSE CAST(",
        value,
        " AS DATE) END"
    )
}

fn display_text(value: &Sql, kind: StorageKind) -> Result<Sql> {
    Ok(match kind {
        StorageKind::String => sql!("TO_VARCHAR(", value, ")"),
        StorageKind::Number => sql!(
            "CASE TYPEOF(TO_VARIANT(",
            value,
            ")) WHEN 'DOUBLE' THEN ",
            decimal_double(value),
            " WHEN 'DECIMAL' THEN ",
            decimal_variant(value),
            " WHEN 'DECFLOAT' THEN ",
            decimal_variant(value),
            " ELSE ",
            decimal_fixed(value),
            " END"
        ),
        StorageKind::Boolean => sql!(
            "CASE WHEN ",
            value,
            " IS NULL THEN NULL WHEN CAST(",
            value,
            " AS BOOLEAN) THEN 'true' ELSE 'false' END"
        ),
        StorageKind::Date => sql!("TO_CHAR(", display_date(value), ", 'YYYY-MM-DD')"),
        StorageKind::DateTime => {
            sql!(
                r###"TO_CHAR(CONVERT_TIMEZONE('UTC', CAST("###,
                value,
                r###" AS TIMESTAMP_TZ)), 'YYYY-MM-DD"T"HH24:MI:SS.FF9TZH:TZM')"###
            )
        }
        StorageKind::Time => sql!("TO_CHAR(CAST(", value, " AS TIME), 'HH24:MI:SS.FF9')"),
        _ => return Err(format!("no canonical display text for {kind}").into()),
    })
}

fn scalar_display_text(value: &Sql, kinds: &[StorageKind]) -> Result<Sql> {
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
    Ok(Sql::value(ValueOp::Display(mask), [value.clone()]))
}

fn display_physical(value: &Sql, mask: u8) -> Result<Sql> {
    let mut sql = sql!("CASE TYPEOF(TO_VARIANT(", value, "))");
    for (kind, sql_type) in [
        (StorageKind::Boolean, "BOOLEAN"),
        (StorageKind::Date, "DATE"),
        (StorageKind::Time, "TIME"),
    ] {
        if mask
            & match kind {
                StorageKind::Date => 1,
                StorageKind::Boolean => 4,
                _ => 8,
            }
            != 0
        {
            sql.push(sql!(
                " WHEN '",
                sql_type,
                "' THEN ",
                display_text(value, kind)?
            ));
        }
    }
    // A Day can be represented physically as a timestamp. The possible
    // static result types tell us whether that carrier represents a date.
    let timestamp = if mask & 2 != 0 {
        Some(StorageKind::DateTime)
    } else if mask & 1 != 0 {
        Some(StorageKind::Date)
    } else {
        None
    };
    if let Some(kind) = timestamp {
        let text = display_text(value, kind)?;
        for storage in ["TIMESTAMP_NTZ", "TIMESTAMP_LTZ", "TIMESTAMP_TZ"] {
            sql.push(sql!(" WHEN '", storage, "' THEN ", text));
        }
    }
    if mask & 16 != 0 {
        sql.push(sql!(
            " WHEN 'DOUBLE' THEN ",
            decimal_double(value),
            " WHEN 'DECIMAL' THEN ",
            decimal_variant(value),
            " WHEN 'DECFLOAT' THEN ",
            decimal_variant(value),
            " WHEN 'INTEGER' THEN ",
            decimal_fixed(value)
        ));
    }
    sql.push(sql!(" ELSE TO_VARCHAR(", value, ") END"));
    Ok(sql)
}
/// Indents every line of `sql` that starts outside a quoted literal or
/// identifier; text inside `'...'` and `"..."` (newlines, tabs, `\r`) is kept
/// byte for byte.
fn indent(sql: &str) -> String {
    let sql = sql.strip_suffix('\n').unwrap_or(sql);
    let mut result = String::with_capacity(sql.len() + 2);
    let mut quote: Option<char> = None;
    let mut escaped = false;
    result.push_str("  ");
    for c in sql.chars() {
        match quote {
            Some('\'') if escaped => escaped = false,
            Some('\'') if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c == '\n' => {
                result.push_str("\n  ");
                continue;
            }
            None => {}
        }
        result.push(c);
    }
    result
}

fn variant_carrier(kind: Option<StorageKind>, value: Sql) -> Sql {
    if kind == Some(StorageKind::Any) {
        Sql::value(ValueOp::Variant, [value])
    } else {
        value
    }
}

fn decimal_operand(value: &Sql, source: Option<PhysicalType>) -> Result<Sql> {
    if let Some(source @ (PhysicalType::Int | PhysicalType::Decimal)) = source {
        return convert(value, source, PhysicalType::Decimal, CastPolicy::Exact);
    }
    if source == Some(PhysicalType::Double) {
        return Ok(value.into());
    }
    convert(
        value,
        PhysicalType::Variant,
        PhysicalType::Decimal,
        CastPolicy::Proven,
    )
}

fn decode_stored(value: Sql, layout: &crate::model::StoredKey, tag: Option<Sql>) -> Result<Sql> {
    use crate::model::StoredKey;
    use PhysicalType as P;
    Ok(match layout {
        StoredKey::Scalar(P::Variant) | StoredKey::Nominal(_) => value,
        StoredKey::Scalar(carrier) => convert(&value, P::Variant, *carrier, CastPolicy::Proven)?,
        StoredKey::ScalarUnion { kinds, unit } => {
            let mask = kinds
                .iter()
                .fold(0u16, |mask, kind| mask | (1 << (*kind as u8)));
            Sql::value(
                ValueOp::Decode { mask, unit: *unit },
                [value].into_iter().chain(tag),
            )
        }
        StoredKey::Product { left, right, .. } => {
            let mut parts = Vec::new();
            for (position, layout) in [left, right].into_iter().enumerate() {
                let leaf = Sql::value(
                    ValueOp::Field {
                        position,
                        carrier: Some(P::Variant),
                    },
                    [value.clone()],
                );
                parts.push(decode_stored(leaf, layout, None)?);
            }
            Sql::case([(value.is_null(true), Sql::product(parts))], Sql::null())
        }
    })
}

fn read_column(table: &str, column: &Column, tag: Option<&str>) -> Result<Sql> {
    let physical = column
        .physical
        .as_ref()
        .ok_or("table field has no physical column")?;
    let raw = Sql::column(table, physical);
    if let Some(layout) = &column.stored_key {
        return decode_stored(
            raw.typed(PhysicalType::Variant),
            layout,
            tag.map(|name| Sql::column(table, name).typed(PhysicalType::Text)),
        );
    }
    Ok(match column.physical_type {
        Some(carrier) => raw.typed(carrier),
        None => raw,
    })
}

fn catalog_value(column: &Column, value: &crate::datum::Datum) -> Result<Sql> {
    let Some(target) = column.physical_type else {
        return if value.is_null()
            || matches!(
                column.kind,
                StorageKind::Date | StorageKind::DateTime | StorageKind::Time
            ) {
            Ok(sql!(
                "CAST(",
                literal(value)?,
                " AS ",
                sql_type(column.kind)?,
                ")"
            ))
        } else {
            literal(value)
        };
    };
    if value.is_null() {
        return Ok(sql!("CAST(NULL AS ", target.name(), ")").typed(target));
    }
    if target == PhysicalType::Decimal {
        return Ok(literal(value)?.typed(target));
    }
    if matches!(
        target,
        PhysicalType::Date | PhysicalType::Timestamp | PhysicalType::Time
    ) {
        if target == PhysicalType::Timestamp {
            let text = value.as_str().ok_or("catalog timestamp must be text")?;
            if let Some(utc) = crate::temporal::normalize_timestamp(text) {
                return Ok(sql!("TO_TIMESTAMP_TZ(", literal(&utc.into())?, ")").typed(target));
            }
            return Ok(timestamp_text(&literal(value)?, None).typed(target));
        }
        return convert(
            &literal(value)?,
            PhysicalType::Text,
            target,
            CastPolicy::Proven,
        );
    }
    if target == PhysicalType::Variant {
        return Ok(Sql::value(ValueOp::Variant, [literal(value)?]));
    }
    literal(value)
}

#[derive(Default)]
struct Renderer {
    context: HashMap<Id, String>,
    joins: Vec<Join>,
    lookups: HashMap<LookupKey, LookupColumn>,
    semantic: HashMap<SemanticJoinKey, usize>,
    computed: BTreeMap<SharedLookup, usize>,
    overrides: HashMap<usize, Sql>,
    reusable: HashMap<usize, Sql>,
    input_filters: HashSet<usize>,
    guard: Option<Arc<Guard>>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct ProbeKey {
    expression: usize,
    guard: Option<Arc<Guard>>,
}

impl ProbeKey {
    /// A result computed in an enclosing guard is available to its nested
    /// guards. Reusing it does not change where its probe is evaluated.
    fn available<T>(&self, mut find: impl FnMut(&Self) -> Option<T>) -> Option<T> {
        let mut scope = self.clone();
        loop {
            if let Some(value) = find(&scope) {
                return Some(value);
            }
            scope.guard = scope.guard?.outer.clone();
        }
    }
}

struct JoinProbe {
    key: ProbeKey,
    operand: JoinOperand,
}

#[derive(PartialEq, Eq, Hash)]
enum LookupKey {
    Membership {
        relation: RelationRef,
        value: ProbeKey,
    },
    Metric {
        probe: ProbeKey,
        expression: usize,
    },
    Rank {
        relation: RelationRef,
        value: ProbeKey,
    },
}

struct LookupColumn {
    alias: String,
    column: String,
}

impl LookupColumn {
    fn qualified(&self) -> Sql {
        Sql::column(&self.alias, &self.column)
    }
}

#[derive(PartialEq, Eq, Hash)]
struct SemanticJoinKey {
    plan: Id,
    probe: ProbeKey,
    key_column: String,
    inner: bool,
}

#[derive(PartialEq, Eq, Hash)]
struct AggregateStageKey {
    input: Option<Box<Source>>,
    group_key: Option<usize>,
    filters: BTreeSet<usize>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum PopulationKey {
    Plan(Id),
    Unit,
    Group {
        input: Box<PopulationKey>,
        key: Option<usize>,
        filter: Option<usize>,
    },
    Filter {
        input: Box<PopulationKey>,
        predicate: usize,
    },
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SharedLookup {
    probe: ProbeKey,
    population: PopulationKey,
    key: usize,
    window: bool,
}

struct MetricJoin {
    source: Source,
    alias: String,
    name: String,
    parent: JoinProbe,
    group_key: Id,
    window: bool,
    asof: Option<crate::formula::AsofFallback>,
    entries: Vec<Entry>,
}

#[derive(Default)]
struct PhysicalRead {
    columns: BTreeSet<String>,
    type_columns: BTreeMap<String, String>,
    consumers: usize,
}

enum Join {
    Sql(JoinClause),
    Metric(MetricJoin),
    Semantic {
        plan: Id,
        alias: String,
        parent: JoinProbe,
        identity: String,
        fields: BTreeSet<String>,
        inner: bool,
    },
}
impl Renderer {
    fn when(&self, test: GuardTest) -> Arc<Guard> {
        Arc::new(Guard {
            outer: self.guard.clone(),
            test,
        })
    }

    fn at(plan: Id, alias: String) -> Self {
        Self {
            context: HashMap::from([(plan, alias)]),
            ..Self::default()
        }
    }
}
struct Compiler {
    graph: Graph,
    required_fields: HashMap<(Id, Vec<Id>), BTreeSet<String>>,
    tuple_fields: HashMap<(Id, String, usize), Id>,
    plans: HashMap<Id, std::sync::Arc<Relation>>,
    keys: HashMap<Id, usize>,
    expressions_by_key: HashMap<Expression, usize>,
    key_visiting: HashSet<Id>,
    alias_index: usize,
    aliases: HashMap<(Id, String), String>,
    ctes: Vec<(String, Query)>,
    cte_by_query: HashMap<Query, String>,
    sql_names: HashMap<Query, String>,
    plan_sql: HashMap<(Id, String), Query>,
    compiling: HashSet<(Id, String)>,
    fact_domains: HashMap<FactDomain, String>,
    fact_dependencies: HashMap<Id, BTreeSet<String>>,
    fact_shapes: HashMap<Id, Option<KeyShape>>,
    reuse_check: HashMap<Id, bool>,
    properties: HashMap<Id, u8>,
    property_visiting: HashSet<Id>,
    disjoint_unions: HashMap<Vec<Id>, bool>,
    overflowable_shared: HashSet<usize>,
    physical_types: std::cell::RefCell<HashMap<Id, Option<PhysicalType>>>,
    unit_plan: Option<Id>,
    reads: BTreeMap<String, PhysicalRead>,
}
impl Compiler {
    /// Conservative query-local test. Reads have already crossed the typed
    /// binding boundary. These operations may still reject a value at runtime.
    fn may_raise(&mut self, id: Id) -> Result<bool> {
        Ok(self.expression_properties(id)? & Self::FALLIBLE != 0)
    }

    const FALLIBLE: u8 = 1;
    const STAGE: u8 = 2;
    const ARITHMETIC: u8 = 4;
    const WINDOW: u8 = 8;

    fn expression_properties(&mut self, id: Id) -> Result<u8> {
        if let Some(&properties) = self.properties.get(&id) {
            return Ok(properties);
        }
        if !self.property_visiting.insert(id) {
            return Err("cyclic SQL expression graph".into());
        }
        let kind = &self.expression(id)?.kind;
        let mut properties = match kind {
            ExpressionKind::Aggregate { .. }
            | ExpressionKind::Group { .. }
            | ExpressionKind::Top { .. }
            | ExpressionKind::TopKey { .. } => Self::STAGE,
            ExpressionKind::Window { .. } => Self::STAGE | Self::WINDOW,
            ExpressionKind::Binary { .. } => Self::ARITHMETIC,
            _ => 0,
        };
        if self.can_raise(kind) {
            properties |= Self::FALLIBLE;
        }
        for child in self.children(id)? {
            properties |= self.expression_properties(child)?;
        }
        self.property_visiting.remove(&id);
        self.properties.insert(id, properties);
        Ok(properties)
    }

    fn can_raise(&self, kind: &ExpressionKind) -> bool {
        match kind {
            ExpressionKind::Call { name, arguments } => {
                if matches!(
                    name.as_str(),
                    "to_timestamp" | "to_timestamp_tz" | "cast_date"
                ) && arguments.len() == 1
                    && self.expression(arguments[0]).is_ok_and(|expression| {
                        matches!(&expression.kind, ExpressionKind::Literal { value }
                        if value.as_str().is_some_and(|value| {
                            crate::temporal::timestamp_parts(value).is_some()
                        }))
                    })
                {
                    return false;
                }
                if let Some(numeric) = name.strip_prefix("cast_refined_") {
                    let target = PhysicalType::from_projection(numeric);
                    let source = arguments
                        .first()
                        .and_then(|id| self.physical(*id).ok().flatten());
                    return match (source, target) {
                        (Some(source), Some(target)) => {
                            source.conversion(target) != Conversion::Exact
                        }
                        _ => true,
                    };
                }
                name.starts_with("tuple_left_")
                    || name.starts_with("tuple_right_")
                    || name.starts_with("tuple_element_")
                    || name.starts_with("cast_")
                    || matches!(
                        name.as_str(),
                        "to_double" | "to_date" | "to_timestamp" | "to_timestamp_tz" | "to_time"
                    )
            }
            _ => false,
        }
    }

    fn join_probe(&mut self, id: Id, r: &mut Renderer) -> Result<JoinProbe> {
        let value = self.render(id, r)?;
        let guard = if r.guard.is_some() && self.may_raise(id)? {
            r.guard.clone()
        } else {
            None
        };
        Ok(JoinProbe {
            key: ProbeKey {
                expression: self.key(id)?,
                guard: guard.clone(),
            },
            operand: JoinOperand { value, guard },
        })
    }

    fn render_predicates(&mut self, predicates: &[Id], r: &mut Renderer) -> Result<Vec<Sql>> {
        let outer = r.guard.clone();
        let mut conditions = Vec::new();
        for &predicate in predicates {
            let may_raise = self.may_raise(predicate)?;
            let guarded = !conditions.is_empty() && may_raise;
            if guarded {
                r.guard = outer.clone();
                r.guard = Some(r.when(GuardTest::Conjunction(conditions.clone())));
            }
            let mut value = self.render(predicate, r)?;
            if guarded {
                let guard = r.guard.as_deref().unwrap();
                value = sql!("CASE WHEN ", guard, " THEN ", value, " ELSE FALSE END");
                conditions.clear();
                r.guard = outer.clone();
            } else if !may_raise {
                value = Sql::value(ValueOp::MovablePredicate, [value]);
            }
            conditions.push(value);
        }
        r.guard = outer;
        Ok(conditions)
    }

    fn new(graph: Graph) -> Self {
        let plans = graph
            .plans
            .iter()
            .map(|p| (p.id, std::sync::Arc::new(p.clone())))
            .collect();
        Self {
            graph,
            required_fields: HashMap::new(),
            tuple_fields: HashMap::new(),
            plans,
            keys: HashMap::new(),
            expressions_by_key: HashMap::new(),
            key_visiting: HashSet::new(),
            alias_index: 0,
            aliases: HashMap::new(),
            ctes: Vec::new(),
            cte_by_query: HashMap::new(),
            sql_names: HashMap::new(),
            plan_sql: HashMap::new(),
            compiling: HashSet::new(),
            fact_domains: HashMap::new(),
            fact_dependencies: HashMap::new(),
            fact_shapes: HashMap::new(),
            reuse_check: HashMap::new(),
            properties: HashMap::new(),
            property_visiting: HashSet::new(),
            disjoint_unions: HashMap::new(),
            overflowable_shared: HashSet::new(),
            physical_types: Default::default(),
            unit_plan: None,
            reads: BTreeMap::new(),
        }
    }
    fn source_plan(&mut self, source: &Source) -> Option<Id> {
        match source {
            Source::Plan { id, .. } => return Some(*id),
            Source::Group { input, .. } | Source::Filter { input, .. } => {
                return self.source_plan(input);
            }
            Source::Unit => {}
        }
        let plan = *self.unit_plan.get_or_insert_with(|| {
            let id = self.plans.keys().max().copied().unwrap_or(0) + 1;
            self.plans.insert(
                id,
                std::sync::Arc::new(Relation {
                    id,
                    plan: Plan::Values {
                        rows: vec![BTreeMap::new()],
                    },
                    name: "Unit".into(),
                    schema: vec![],
                    identity: None,
                    fact_domain: None,
                    row_key: None,
                }),
            );
            id
        });
        Some(plan)
    }
    fn expr(&self, id: Id) -> Result<Expression> {
        self.expression(id).cloned()
    }
    fn expression(&self, id: Id) -> Result<&Expression> {
        self.graph
            .expressions
            .get(id)
            .ok_or_else(|| crate::CoreError::Invalid(format!("unknown expression {id}")))
    }
    fn plan(&self, id: Id) -> Result<Relation> {
        Ok((*self.shared_plan(id)?).clone())
    }
    fn shared_plan(&self, id: Id) -> Result<std::sync::Arc<Relation>> {
        self.plans
            .get(&id)
            .cloned()
            .ok_or_else(|| crate::CoreError::Invalid(format!("unknown plan {id}")))
    }
    fn key(&mut self, id: Id) -> Result<usize> {
        if let Some(key) = self.keys.get(&id) {
            return Ok(*key);
        }
        if !self.key_visiting.insert(id) {
            return Err("cyclic SQL expression graph".into());
        }
        let Expression { meta, kind } = self.expr(id)?;
        let kind = kind.try_map_refs(&mut |child| self.key(child), &mut Ok, &mut Ok)?;
        let next = self.expressions_by_key.len();
        let key = *self
            .expressions_by_key
            .entry(Expression { meta, kind })
            .or_insert(next);
        self.key_visiting.remove(&id);
        self.keys.insert(id, key);
        Ok(key)
    }
    fn children(&self, id: Id) -> Result<Vec<Id>> {
        let e = self.expression(id)?;
        let mut children = match &e.kind {
            ExpressionKind::Group { .. } => Vec::new(),
            ExpressionKind::InQuery { value, .. } | ExpressionKind::RangeContains { value, .. } => {
                vec![*value]
            }
            ExpressionKind::Property { parent, .. }
            | ExpressionKind::MetricRelation { parent, .. } => vec![*parent],
            ExpressionKind::In { value, candidates } => {
                let mut local = vec![*value];
                for id in candidates {
                    if *id > 0
                        && !matches!(self.expression(*id)?.kind, ExpressionKind::Parameter { .. })
                    {
                        local.push(*id);
                    }
                }
                local
            }
            kind => {
                let mut local = Vec::new();
                kind.visit_refs(
                    &mut |child| {
                        local.push(*child);
                        Ok(())
                    },
                    &mut |_| Ok(()),
                    &mut |_| Ok(()),
                )?;
                local
            }
        };
        children.retain(|child| *child > 0);
        Ok(children)
    }
    fn walk(&self, id: Id, out: &mut Vec<Id>) -> Result<()> {
        self.walk_roots(&[id], out, &mut |_, _| {})
    }
    fn walk_roots(
        &self,
        roots: &[Id],
        out: &mut Vec<Id>,
        edge: &mut impl FnMut(Id, Id),
    ) -> Result<()> {
        fn visit(
            c: &Compiler,
            id: Id,
            out: &mut Vec<Id>,
            seen: &mut HashSet<Id>,
            active: &mut HashSet<Id>,
            edge: &mut impl FnMut(Id, Id),
        ) -> Result<()> {
            if active.contains(&id) {
                return Err("cyclic SQL expression graph".into());
            }
            if !seen.insert(id) {
                return Ok(());
            }
            active.insert(id);
            out.push(id);
            for child in c.children(id)? {
                edge(id, child);
                visit(c, child, out, seen, active, edge)?;
            }
            active.remove(&id);
            Ok(())
        }
        let mut seen = HashSet::new();
        let mut active = HashSet::new();
        for &id in roots {
            visit(self, id, out, &mut seen, &mut active, edge)?;
        }
        Ok(())
    }
    /// Whether a rendered value can be SQL NULL. Only bound non-null
    /// columns, fact keys and non-null literals are known to be present.
    fn may_be_null(&mut self, id: Id) -> Result<bool> {
        Ok(match self.expr(id)?.kind {
            ExpressionKind::Field { name, .. } if name == KEY || name == FACT => false,
            ExpressionKind::Field { plan, name } => self
                .plan(plan)?
                .schema
                .iter()
                .find(|column| column.name == name)
                .is_none_or(|column| column.nullable),
            ExpressionKind::Literal { value } => value.is_null(),
            ExpressionKind::Unit {} => false,
            // A fact key is null exactly when its carrier is null.
            ExpressionKind::Call { name, arguments } if name == KEY => match arguments.get(1) {
                Some(&carrier) => self.may_be_null(carrier)?,
                None => false,
            },
            ExpressionKind::Call { name, .. } => name != "tuple",
            _ => true,
        })
    }
    fn contains(&self, id: Id, matches: impl Fn(&ExpressionKind) -> bool) -> Result<bool> {
        let mut nodes = Vec::new();
        self.walk(id, &mut nodes)?;
        Ok(nodes.into_iter().any(|id| {
            self.graph
                .expressions
                .get(id)
                .is_some_and(|e| matches(&e.kind))
        }))
    }
    fn unique(&mut self, ids: Vec<Id>) -> Result<Vec<Id>> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for id in ids {
            if seen.insert(self.key(id)?) {
                out.push(id);
            }
        }
        Ok(out)
    }
    fn alias(&mut self, plan: Id, prefix: &str) -> String {
        let key = (plan, prefix.into());
        if let Some(v) = self.aliases.get(&key) {
            return v.clone();
        }
        self.alias_index += 1;
        let name = format!("{prefix}{}", self.alias_index);
        self.aliases.insert(key, name.clone());
        name
    }
    fn cte(&mut self, sql: &Query, hint: Option<&str>) -> RelationRef {
        if let Some(v) = self.cte_by_query.get(sql) {
            return RelationRef::Cte(v.clone());
        }
        let hint = hint
            .or_else(|| self.sql_names.get(sql).map(String::as_str))
            .unwrap_or("rows");
        let name = format!(
            "__typeql_{}_{}",
            self.ctes.len() + 1,
            label(hint).chars().take(64).collect::<String>()
        );
        self.ctes.push((name.clone(), sql.clone()));
        self.cte_by_query.insert(sql.clone(), name.clone());
        RelationRef::Cte(name)
    }
    fn origin(&mut self, id: Id, seen: &mut HashSet<usize>) -> Result<Id> {
        let ExpressionKind::Field { plan, name } = self.expr(id)?.kind else {
            return Ok(id);
        };
        if !seen.insert(self.key(id)?) {
            return Ok(id);
        }
        let plan = self.shared_plan(plan)?;
        let column = plan.schema.iter().find(|column| column.name == name);
        if let Some(formula) = column.and_then(|column| column.expression) {
            return self.origin(formula, seen);
        }
        Ok(id)
    }
    fn local_property(&mut self, id: Id, plan: Id) -> Result<Option<String>> {
        let Expression {
            meta,
            kind: ExpressionKind::Property { parent, name },
        } = self.expr(id)?
        else {
            return Err("expected a property projection".into());
        };
        if !matches!(self.expr(parent)?.kind, ExpressionKind::Field { plan: parent_plan, .. } if parent_plan == plan)
        {
            return Ok(None);
        }
        let parent = self.origin(parent, &mut HashSet::new())?;
        let ExpressionKind::Field {
            plan: original,
            name: identity,
        } = self.expr(parent)?.kind
        else {
            return Ok(None);
        };
        if self.shared_plan(original)?.identity.as_deref() != Some(&identity)
            || meta.target_plan != Some(original)
        {
            return Ok(None);
        }
        let relation = self.shared_plan(plan)?;
        for column in &relation.schema {
            if let Some(expr) = column.expression {
                let origin = self.origin(expr, &mut HashSet::new())?;
                if matches!(self.expr(origin)?.kind, ExpressionKind::Field { plan, name: field } if plan == original && field == name)
                {
                    return Ok(Some(column.name.clone()));
                }
            } else if plan == original && column.name == name {
                return Ok(Some(column.name.clone()));
            }
        }
        Ok(None)
    }
    fn required(&mut self, expressions: &[Id], plan: Id) -> Result<BTreeSet<String>> {
        let request = (plan, expressions.to_vec());
        if let Some(names) = self.required_fields.get(&request) {
            return Ok(names.clone());
        }
        let roots: HashSet<_> = expressions.iter().copied().collect();
        let mut nodes = Vec::new();
        let mut users: HashMap<Id, Vec<Id>> = HashMap::new();
        self.walk_roots(expressions, &mut nodes, &mut |parent, child| {
            users.entry(child).or_default().push(parent);
        })?;

        let mut names = BTreeSet::new();
        let mut flat_uses = HashMap::new();
        for &id in &nodes {
            let ExpressionKind::Call { name, arguments } = &self.expression(id)?.kind else {
                continue;
            };
            if !(name.starts_with("tuple_left_")
                || name.starts_with("tuple_right_")
                || name.starts_with("tuple_element_"))
            {
                continue;
            }
            let (name, arguments) = (name.clone(), arguments.clone());
            let Some(slot) = self.tuple_slot(&name, &arguments)? else {
                continue;
            };
            if let ExpressionKind::Field { plan: owner, name } = &self.expression(slot)?.kind {
                if *owner == plan {
                    flat_uses.insert(id, arguments[0]);
                    names.insert(name.clone());
                }
            }
        }
        let mut uses = HashMap::new();
        for (child, parents) in users {
            let mut all_flat = true;
            let mut all_projected = true;
            for parent in parents {
                all_flat &= flat_uses.get(&parent) == Some(&child);
                all_projected &= matches!(
                    &self.expression(parent)?.kind,
                    ExpressionKind::Call { name, arguments }
                        if arguments.first() == Some(&child)
                            && !name.contains("_keyed_")
                            && (name.starts_with("tuple_left_")
                                || name.starts_with("tuple_right_")
                                || name.starts_with("tuple_element_"))
                );
            }
            uses.insert(child, (all_flat, all_projected));
        }
        for id in nodes {
            match &self.expression(id)?.kind {
                ExpressionKind::Field {
                    plan: field_plan,
                    name,
                } if *field_plan == plan => {
                    if !roots.contains(&id) && uses.get(&id).is_some_and(|(all_flat, _)| *all_flat)
                    {
                        continue;
                    }
                    let name = name.clone();
                    let column = match name.as_str() {
                        KEY => FACT.into(),
                        FACT => {
                            let population = self.plan(plan)?;
                            if matches!(&population.plan, Plan::Cross { .. } | Plan::Union { .. })
                                || matches!(&population.plan, Plan::Image { .. })
                                    && self.fact_key(id)?.is_some()
                            {
                                names.insert(FACT.into());
                            }
                            let identity = population
                                .identity
                                .ok_or("logical fact has no bound identity")?;
                            // A rebuilt key identifies its fact by the
                            // typed key column next to it.
                            if let Some(key) = population
                                .schema
                                .iter()
                                .find(|column| column.name == identity)
                                .and_then(|column| column.fact_key_column.clone())
                            {
                                names.insert(key);
                            }
                            identity
                        }
                        _ => {
                            let key = self.plans.get(&plan).and_then(|plan| {
                                plan.schema
                                    .iter()
                                    .find(|c| c.name == name)
                                    .and_then(|column| column.fact_key_column.clone())
                            });
                            if let Some(key) = key {
                                if roots.contains(&id)
                                    || !uses
                                        .get(&id)
                                        .is_some_and(|(_, all_projected)| *all_projected)
                                {
                                    names.insert(key);
                                }
                            }
                            name
                        }
                    };
                    names.insert(column);
                }
                ExpressionKind::Property { .. } => names.extend(self.local_property(id, plan)?),
                _ => {}
            }
        }
        self.required_fields.insert(request, names.clone());
        Ok(names)
    }
    fn joins(&mut self, renderer: &Renderer) -> Result<Vec<JoinClause>> {
        let mut out = Vec::new();
        for join in &renderer.joins {
            out.push(match join {
                Join::Sql(v) => v.clone(),
                Join::Metric(metric) => self.lower_metric_join(metric)?,
                Join::Semantic {
                    plan,
                    alias,
                    parent,
                    identity,
                    fields,
                    inner,
                } => {
                    let sql = if identity == FACT {
                        self.compile_facts(*plan, fields.clone())?
                    } else {
                        self.compile_plan(*plan, Some(fields.clone()))?
                    };
                    let mut join = JoinClause::equal(
                        self.cte(&sql, None),
                        alias,
                        parent.operand.fragment(),
                        identity,
                    );
                    if let JoinClause::Equal {
                        inner: required, ..
                    } = &mut join
                    {
                        *required = *inner;
                    }
                    join
                }
            });
        }
        Ok(out)
    }
    fn select(
        &mut self,
        items: Vec<Sql>,
        input: Query,
        alias: &str,
        renderer: &Renderer,
        tail: Vec<Clause>,
    ) -> Result<Query> {
        let mut select = Select::new(items);
        select.from = Some(From::aliased(self.cte(&input, None), alias));
        select.joins = self.joins(renderer)?;
        select.clauses = tail;
        self.finish_select(select)
    }

    /// Project lookup operands before joining. If an operand reads a prior
    /// lookup, only the columns still used above that lookup cross the new
    /// relation boundary.
    fn finish_select(&mut self, mut select: Select) -> Result<Query> {
        select.prune_lookups();
        if select.joins.is_empty() {
            return Ok(self.share_row_expressions(select));
        }

        let Some(alias) = select.from.as_ref().and_then(|from| from.alias.clone()) else {
            return Err("lookup query has no named input relation".into());
        };

        let mut input_columns = vec![Sql::all_columns(&alias)];
        let mut input_keys = HashMap::<Sql, Sql>::new();
        for join in &mut select.joins {
            for key in join.equality_keys() {
                if key.probe.as_column().is_some() {
                    continue;
                }
                let mut local = true;
                key.probe
                    .visit_columns(&mut |column| local &= column.relation == alias);
                if local {
                    let projected = input_keys.entry(key.probe.clone()).or_insert_with(|| {
                        let name = format!("__typeql_lookup_key_{}", input_columns.len());
                        input_columns.push(key.probe.clone().aliased(&name));
                        Sql::column(&alias, &name)
                    });
                    key.probe = projected.clone();
                }
            }
        }
        if !input_keys.is_empty() {
            let mut keys = Select::new(input_columns);
            keys.from = select.from.take();
            select.from = Some(From::aliased(
                self.cte(&keys.query(), Some("lookup_keys")),
                &alias,
            ));
        }

        let mut stage_index = 0;
        while let Some(position) = select.joins.iter_mut().position(|join| {
            matches!(join, JoinClause::Temporal { .. })
                || join
                    .equality_keys()
                    .iter()
                    .any(|key| key.probe.as_column().is_none())
        }) {
            stage_index += 1;
            let stage_alias = format!("__typeql_lookup_input_{stage_index}");
            let mut following = select.joins.split_off(position);
            let scope = select
                .from
                .iter()
                .filter_map(|from| from.alias.as_deref())
                .chain(select.joins.iter().filter_map(JoinClause::alias))
                .collect::<HashSet<_>>();

            let mut temporal = None;
            let mut operands = BTreeMap::new();
            for key in following[0].equality_keys() {
                if key.probe.as_column().is_none() {
                    let next = operands.len() + 1;
                    let name = operands
                        .entry(key.probe.clone())
                        .or_insert_with(|| format!("__typeql_lookup_key_{next}"));
                    key.probe = Sql::column(&stage_alias, name);
                }
            }

            if let JoinClause::Temporal {
                target,
                probe,
                fallback,
            } = &following[0]
            {
                let alias = target
                    .alias
                    .clone()
                    .ok_or("temporal lookup needs a target alias")?;
                let column = "__typeql_temporal_probe";
                operands.insert(probe.clone(), column.to_owned());
                temporal = Some((target.relation.clone(), alias, *fallback, column));
            }
            let scope = scope.into_iter().map(str::to_owned).collect::<HashSet<_>>();
            let preceding = std::mem::replace(&mut select.joins, following);
            let mut carried = BTreeMap::<ColumnRef, String>::new();
            select.expressions_mut(|expression| {
                expression.visit_columns(&mut |column| {
                    if scope.contains(column.relation.as_str()) {
                        let next = carried.len() + 1;
                        carried
                            .entry(column.clone())
                            .or_insert_with(|| format!("__typeql_input_column_{next}"));
                    }
                });
            });
            select.expressions_mut(|expression| {
                expression.map_columns(&|column| {
                    carried
                        .get(column)
                        .map(|name| Sql::column(&stage_alias, name))
                });
            });

            let mut projection = carried
                .into_iter()
                .map(|(column, name)| Sql::column(&column.relation, &column.name).aliased(&name))
                .collect::<Vec<_>>();
            projection.extend(
                operands
                    .into_iter()
                    .map(|(value, name)| value.aliased(&name)),
            );
            let mut stage = Select::new(projection);
            stage.from = select.from.take();
            stage.joins = preceding;
            let input = self.cte(&stage.query(), Some("lookup_keys"));
            if let Some((target, target_alias, fallback, key)) = temporal {
                let values = self.temporal_lookup(input.clone(), target, key, fallback);
                select.joins[0] = JoinClause::equal(
                    values,
                    &target_alias,
                    Sql::column(&stage_alias, key),
                    "__key",
                );
            }
            select.from = Some(From::aliased(input, &stage_alias));
        }

        Ok(self.share_row_expressions(select))
    }

    fn share_row_expressions(&mut self, mut select: Select) -> Query {
        let mut seen = HashSet::new();
        let mut counts = HashMap::<usize, usize>::new();
        let mut order = Vec::new();
        for value in &select.projection {
            value.visit_shared(&mut seen, &mut |key, value| {
                let uses = counts.entry(key).or_default();
                if *uses == 0 {
                    order.push((key, value.clone()));
                }
                *uses += 1;
            });
        }
        let mut required = HashSet::new();
        let row_stage = !select.clauses.iter().any(|clause| {
            matches!(
                clause,
                Clause::Group(_) | Clause::Having(_) | Clause::Qualify(_)
            )
        });
        let mut guarded = HashMap::<usize, Option<Sql>>::new();
        if row_stage
            && order
                .iter()
                .any(|(key, _)| counts[key] > 1 && self.overflowable_shared.contains(key))
        {
            let mut memo = HashMap::new();
            for value in &select.projection {
                required.extend(value.required_shared(&mut memo));
                let arm = value.guarded_arm().map(|(guard, arm)| {
                    let mut keys = arm.required_shared(&mut memo);
                    guard.visit_shared(&mut HashSet::new(), &mut |key, _| {
                        keys.remove(&key);
                    });
                    (guard, keys)
                });
                value.visit_shared(&mut HashSet::new(), &mut |key, _| {
                    if counts[&key] == 1 || !self.overflowable_shared.contains(&key) {
                        return;
                    }
                    let condition = arm
                        .as_ref()
                        .filter(|(_, keys)| keys.contains(&key))
                        .map(|(guard, _)| (*guard).clone());
                    guarded
                        .entry(key)
                        .and_modify(|known| {
                            if *known != condition {
                                *known = None;
                            }
                        })
                        .or_insert(condition);
                });
            }
            for clause in &select.clauses {
                for expression in clause.expressions() {
                    expression.visit_shared(&mut HashSet::new(), &mut |key, _| {
                        guarded.remove(&key);
                    });
                }
            }
        }
        // Arithmetic can overflow. A materialized value must be required on
        // every row, or remain under the same guard at all of its uses.
        order.retain(|(key, _)| {
            counts[key] > 1
                && (!self.overflowable_shared.contains(key)
                    || required.contains(key)
                    || guarded.get(key).is_some_and(Option::is_some))
        });
        if order.is_empty() {
            return select.query();
        }
        let row_alias = "__typeql_row_input";
        let mut names = BTreeMap::<ColumnRef, String>::new();
        let mut fields = Vec::new();
        let mut carry = |column: &ColumnRef| {
            let next = names.len() + 1;
            names.entry(column.clone()).or_insert_with(|| {
                let name = format!("__typeql_src_{next}");
                fields.push(Sql::column(&column.relation, &column.name).aliased(&name));
                name
            });
        };
        select
            .projection
            .iter()
            .for_each(|value| value.visit_columns(&mut carry));
        for clause in &select.clauses {
            clause
                .expressions()
                .iter()
                .for_each(|value| value.visit_columns(&mut carry));
        }
        if fields.is_empty() {
            fields.push(Sql::from("1").aliased("__row"));
        }
        let mut input = Select::new(fields);
        input.from = select.from.take();
        input.joins = std::mem::take(&mut select.joins);
        if row_stage
            && order
                .iter()
                .any(|(key, _)| self.overflowable_shared.contains(key))
        {
            select.clauses.retain(|clause| {
                if matches!(clause, Clause::Where(_)) {
                    input.clauses.push(clause.clone());
                    false
                } else {
                    true
                }
            });
        }
        let mut input = self.cte(&input.query(), Some("expression_input"));
        let rename =
            |column: &ColumnRef| names.get(column).map(|name| Sql::column(row_alias, name));
        let mut defined = HashMap::new();
        for (key, value) in order {
            let value = match guarded.remove(&key).flatten() {
                Some(guard) if !required.contains(&key) => Sql::case([(guard, value)], Sql::null()),
                _ => value,
            };
            let mut value = value.replace_shared(&|child| {
                defined
                    .get(&child)
                    .map(|name: &String| Sql::column(row_alias, name))
            });
            value.map_columns(&rename);
            let name = format!("__typeql_expression_{key}");
            defined.insert(key, name.clone());
            let mut stage = Select::new(vec![Sql::all_columns(row_alias), value.aliased(&name)]);
            stage.from = Some(From::aliased(input, row_alias));
            input = self.cte(&stage.query(), Some("shared_expression"));
        }
        select.expressions_mut(|value| {
            *value = value
                .replace_shared(&|key| defined.get(&key).map(|name| Sql::column(row_alias, name)));
            value.map_columns(&rename);
        });
        select.from = Some(From::aliased(input, row_alias));
        select.query()
    }
}
impl Compiler {
    fn physical(&self, id: Id) -> Result<Option<PhysicalType>> {
        if let Some(carrier) = self.physical_types.borrow().get(&id).copied() {
            return Ok(carrier);
        }
        let carrier = self.physical_uncached(id)?;
        self.physical_types.borrow_mut().insert(id, carrier);
        Ok(carrier)
    }

    fn physical_uncached(&self, id: Id) -> Result<Option<PhysicalType>> {
        use crate::datum::Datum;
        use ExpressionKind::*;
        use PhysicalType as P;
        let expression = self.expr(id)?;
        if expression.meta.value_kind == Some(StorageKind::Any) {
            return Ok(Some(P::Variant));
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
        Ok(match expression.kind {
            Field { plan, name } => typed_column(plan, &name)?,
            Property { name, .. } => match expression.meta.target_plan {
                Some(plan) => typed_column(plan, &name)?,
                None => None,
            },
            MetricRelation { value, .. } => self.physical(value)?,
            KeyedValue { carrier, .. } => self.physical(carrier)?,
            Parameter { .. } => {
                use crate::formula::ParameterCarrier;
                match expression
                    .meta
                    .value_type
                    .as_ref()
                    .map(|value| &value.carrier)
                {
                    Some(ParameterCarrier::Sdk(name)) if name == "Integer" => Some(P::Int),
                    Some(ParameterCarrier::Sdk(name))
                        if matches!(
                            name.as_str(),
                            "Date" | "Day" | "Week" | "Month" | "Quarter" | "Year"
                        ) =>
                    {
                        Some(P::Date)
                    }
                    _ => expression.meta.value_kind.map(P::storage).transpose()?,
                }
            }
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
            Call { name, .. } if name.starts_with("tuple_") => {
                let kind = name.rsplit('_').next().unwrap_or("");
                P::from_projection(kind)
            }
            Call { name, .. } if name.starts_with("selected_key_") => name
                .strip_prefix("selected_key_")
                .and_then(P::from_projection),
            Call { name, arguments } => match name.as_str() {
                "normalize_time_carrier" => self.physical(arguments[0])?.map(|source| {
                    if source == P::Date {
                        P::Timestamp
                    } else {
                        source
                    }
                }),
                "to_number" | "cast_number" | "lookup_number" => Some(P::Decimal),
                name if name.starts_with("cast_refined_") => name
                    .strip_prefix("cast_refined_")
                    .and_then(P::from_projection),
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
            Aggregate { metric, .. } => self.physical(metric)?,
            _ => None,
        })
    }

    fn common_physical(
        &self,
        values: impl IntoIterator<Item = Id>,
    ) -> Result<Option<PhysicalType>> {
        let mut common: Option<PhysicalType> = None;
        for id in values {
            if let Some(value) = self.physical(id)? {
                common = Some(common.map_or(value, |previous| previous.common(value)));
            }
        }
        Ok(common)
    }

    fn known_variant_tag(&self, mut value: Id) -> Result<Option<(&'static str, Id)>> {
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
        use PhysicalType::*;
        let tag = match self.physical(value)? {
            Some(Bool) => "BOOLEAN",
            Some(Int) => "INTEGER",
            Some(Decimal) => "DECFLOAT",
            Some(Double) => "DOUBLE",
            Some(Text) => "VARCHAR",
            Some(Date) => "DATE",
            Some(Timestamp) => "TIMESTAMP_TZ",
            Some(Time) => "TIME",
            Some(Variant) | None => return Ok(None),
        };
        Ok(Some((tag, value)))
    }

    fn scalar_pair(&mut self, left: Id, right: Id, r: &mut Renderer) -> Result<(Sql, Sql)> {
        let left_type = self.physical(left)?;
        let right_type = self.physical(right)?;
        let left = self.render(left, r)?;
        let right = self.render(right, r)?;
        let widen_integer = |value: &Sql| {
            // Fixed-point syntax is preferable for a comparison literal
            // representable even when the stored Number uses FLOAT.
            if let Some(integer) = value
                .literal_syntax()
                .and_then(|text| text.parse::<i64>().ok())
            {
                if integer.unsigned_abs() <= (1 << 53) {
                    return Ok(Sql::from(format!("{integer}.0")).typed(PhysicalType::Decimal));
                }
            }
            decimal_operand(value, Some(PhysicalType::Int))
        };
        Ok(match (left_type, right_type) {
            (Some(PhysicalType::Int), Some(PhysicalType::Decimal)) => {
                (widen_integer(&left)?, right)
            }
            (Some(PhysicalType::Decimal), Some(PhysicalType::Int)) => {
                (left, widen_integer(&right)?)
            }
            (Some(PhysicalType::Date), Some(PhysicalType::Timestamp)) => (
                convert(
                    &left,
                    PhysicalType::Date,
                    PhysicalType::Timestamp,
                    CastPolicy::Exact,
                )?,
                right,
            ),
            (Some(PhysicalType::Timestamp), Some(PhysicalType::Date)) => (
                left,
                convert(
                    &right,
                    PhysicalType::Date,
                    PhysicalType::Timestamp,
                    CastPolicy::Exact,
                )?,
            ),
            _ => (left, right),
        })
    }

    /// A constructed tuple has a fact even when individual components are
    /// absent. Its components therefore need null-safe equivalence.
    fn tuple_leaves(&self, root: Id) -> Result<Option<Vec<(Vec<usize>, Id)>>> {
        if !matches!(self.expr(root)?.kind, ExpressionKind::Call { name, .. } if name == "tuple") {
            return Ok(None);
        }
        let mut leaves = Vec::new();
        let mut work = vec![(Vec::new(), root)];
        while let Some((path, id)) = work.pop() {
            if let ExpressionKind::Call { name, arguments } = self.expr(id)?.kind {
                if name == "tuple" {
                    for (index, child) in arguments.into_iter().enumerate().rev() {
                        let mut path = path.clone();
                        path.push(index);
                        work.push((path, child));
                    }
                    continue;
                }
            }
            leaves.push((path, id));
        }
        Ok(Some(leaves))
    }

    fn tuple_equality(&mut self, left: Id, right: Id, r: &mut Renderer) -> Result<Option<Sql>> {
        let (Some(left), Some(right)) = (self.tuple_leaves(left)?, self.tuple_leaves(right)?)
        else {
            return Ok(None);
        };
        if !left
            .iter()
            .map(|(path, _)| path)
            .eq(right.iter().map(|(path, _)| path))
        {
            return Ok(None);
        }
        let mut clauses = Vec::new();
        for ((_, left), (_, right)) in left.into_iter().zip(right) {
            let (left, right) = self.scalar_pair(left, right, r)?;
            clauses.push(Sql::value(ValueOp::ComponentEqual, [left, right]));
        }
        Ok(Some(sql!("(", clauses.join(" AND "), ")")))
    }

    fn utc_day_range(&mut self, day: Id, target: Id, r: &mut Renderer) -> Result<Option<Sql>> {
        let ExpressionKind::Call { name, arguments } = self.expr(day)?.kind else {
            return Ok(None);
        };
        let [instant] = arguments.as_slice() else {
            return Ok(None);
        };
        if name != "utc_period_day" {
            return Ok(None);
        }
        let ExpressionKind::Call { name, arguments } = self.expr(target)?.kind else {
            return Ok(None);
        };
        let [date] = arguments.as_slice() else {
            return Ok(None);
        };
        if name != "cast_date" {
            return Ok(None);
        }
        let ExpressionKind::Literal {
            value: crate::datum::Datum::String(date),
        } = self.expr(*date)?.kind
        else {
            return Ok(None);
        };
        let start = literal(&format!("{date}T00:00:00+00:00").into())?;
        let start = sql!("TO_TIMESTAMP_TZ(", start, ")");
        let field = self.render(*instant, r)?;
        Ok(Some(sql!(
            "(",
            field,
            " >= ",
            start,
            " AND ",
            field,
            " < DATEADD('day', 1, ",
            start,
            "))"
        )))
    }

    fn can_share_row(&mut self, id: Id) -> Result<bool> {
        if let Some(share) = self.reuse_check.get(&id) {
            return Ok(*share);
        }
        let share = matches!(
            self.expr(id)?.kind,
            ExpressionKind::Case { .. }
                | ExpressionKind::Coalesce { .. }
                | ExpressionKind::Binary { .. }
        ) && !self.may_raise(id)?
            && self.expression_properties(id)? & Self::STAGE == 0;
        self.reuse_check.insert(id, share);
        Ok(share)
    }

    fn render(&mut self, id: Id, r: &mut Renderer) -> Result<Sql> {
        let share = self.can_share_row(id)?;
        let key = self.key(id)?;
        if share {
            if let Some(value) = r.reusable.get(&key) {
                return Ok(value.clone());
            }
        }
        let value = self.render_value(id, r)?;
        let value = match self.physical(id)? {
            Some(carrier) => value.typed(carrier),
            None => value,
        };
        if share {
            if self.expression_properties(id)? & Self::ARITHMETIC != 0 {
                self.overflowable_shared.insert(key);
            }
            let value = value.shared(key);
            r.reusable.insert(key, value.clone());
            Ok(value)
        } else {
            Ok(value)
        }
    }

    fn render_value(&mut self, id: Id, r: &mut Renderer) -> Result<Sql> {
        let key = self.key(id)?;
        if let Some(v) = r.overrides.get(&key) {
            return Ok(v.clone());
        }
        let e = self.expr(id)?;
        Ok(match &e {
            Expression {
                kind: ExpressionKind::Field { plan, name, .. },
                ..
            } => {
                let alias = r.context.get(plan).ok_or_else(|| {
                    format!(
                        "SQL renderer has no scope for field {} from plan {}",
                        name.as_str(),
                        *plan
                    )
                })?;
                let name = if name == KEY {
                    FACT.into()
                } else if name == FACT {
                    self.plan(*plan)?
                        .identity
                        .ok_or("logical fact has no bound identity")?
                } else {
                    name.clone()
                };
                Sql::column(alias, &name)
            }
            Expression {
                kind: ExpressionKind::Null { .. },
                ..
            } => Sql::null(),
            Expression {
                kind: ExpressionKind::Unit {},
                ..
            } => Sql::product([]),
            Expression {
                meta,
                kind: ExpressionKind::Literal { value, .. },
            } => {
                if meta.nonfinite {
                    return Err("SQL literals must be finite numbers".into());
                }
                literal(value)?
            }
            Expression {
                kind: ExpressionKind::Parameter { name, .. },
                ..
            } => sql!(":", name.as_str()),
            Expression {
                kind:
                    ExpressionKind::Compare {
                        left,
                        right,
                        operator: operator @ (Operator::Equal | Operator::NotEqual),
                    },
                ..
            } => {
                if *operator == Operator::Equal {
                    if let Some(range) = self.utc_day_range(*left, *right, r)? {
                        return Ok(range);
                    }
                    if let Some(range) = self.utc_day_range(*right, *left, r)? {
                        return Ok(range);
                    }
                }
                let (left, right) = self.fact_keys(*left, *right)?;
                if let Some(equality) = self.tuple_equality(left, right, r)? {
                    return Ok(if *operator == Operator::Equal {
                        equality
                    } else {
                        sql!("(NOT ", equality, ")")
                    });
                }
                let (left, right) = self.scalar_pair(left, right, r)?;
                Sql::value(
                    ValueOp::Equal(*operator == Operator::NotEqual),
                    [left, right],
                )
            }
            Expression {
                kind:
                    ExpressionKind::Binary {
                        left,
                        right,
                        operator: Operator::Divide,
                    },
                ..
            } => {
                // `x / 0 = null`; a raw division by zero fails the whole query.
                let divisor = self.render(*right, r)?;
                let nonzero = matches!(
                    self.expr(*right)?.kind,
                    ExpressionKind::Literal { value } if value.as_f64().is_some_and(|v| v != 0.0)
                );
                let dividend = self.render(*left, r)?;
                let dividend = match self.physical(*left)? {
                    // Fixed-point division in Snowflake otherwise rounds an
                    // integral or fixed-point column to as few as six places.
                    Some(PhysicalType::Decimal) => sql!("CAST(", dividend, " AS DECFLOAT)"),
                    source => decimal_operand(&dividend, source)?,
                };
                sql!(
                    "(",
                    dividend,
                    " / ",
                    if nonzero {
                        divisor
                    } else {
                        sql!("NULLIF(", divisor, ", 0)")
                    },
                    ")"
                )
            }
            Expression {
                kind:
                    ExpressionKind::Binary {
                        left,
                        right,
                        operator,
                        ..
                    },
                ..
            } => {
                let left = self.render(*left, r)?;
                let right = self.render(*right, r)?;
                Sql::value(ValueOp::Arithmetic(operator.as_str()), [left, right])
            }
            Expression {
                kind:
                    ExpressionKind::Compare {
                        left,
                        right,
                        operator,
                        ..
                    },
                ..
            } => {
                let (left, right) = self.scalar_pair(*left, *right, r)?;
                sql!("(", left, " ", operator.as_str(), " ", right, ")")
            }
            Expression {
                kind:
                    ExpressionKind::Boolean {
                        left,
                        right,
                        operator,
                        ..
                    },
                ..
            } => {
                let left_sql = self.render(*left, r)?;
                let op = ValueOp::Boolean {
                    and: *operator == Operator::And,
                };
                if self.may_raise(*right)? {
                    let outer = r.guard.clone();
                    let (stop, value) = if *operator == Operator::And {
                        (sql!("NOT COALESCE(", left_sql, ", TRUE)"), "FALSE")
                    } else {
                        (sql!("COALESCE(", left_sql, ", FALSE)"), "TRUE")
                    };
                    r.guard = Some(r.when(GuardTest::Condition(sql!("NOT (", stop, ")"))));
                    let right = self.render(*right, r)?;
                    r.guard = outer;
                    Sql::case([(stop, value.into())], Sql::value(op, [left_sql, right]))
                } else {
                    Sql::value(op, [left_sql, self.render(*right, r)?])
                }
            }
            Expression {
                kind:
                    ExpressionKind::Unary {
                        operator, operand, ..
                    },
                ..
            } => sql!("(", operator.as_str(), " ", self.render(*operand, r)?, ")"),
            Expression {
                kind: ExpressionKind::Call { .. },
                ..
            } => self.call(&e, r)?,
            Expression {
                meta,
                kind: ExpressionKind::Coalesce { arguments, .. },
                ..
            } => {
                let outer = r.guard.clone();
                let mut values: Vec<Sql> = Vec::new();
                for &value in arguments {
                    let guarded = !values.is_empty() && self.may_raise(value)?;
                    if guarded {
                        let missing = values
                            .iter()
                            .map(|sql| sql.clone().is_null(false))
                            .collect::<Vec<_>>();
                        r.guard = Some(r.when(GuardTest::Conjunction(missing)));
                    }
                    let mut rendered = self.render(value, r)?;
                    if guarded {
                        let guard = r.guard.as_deref().expect("coalesce argument guard");
                        rendered = Sql::case([(guard.fragment(), rendered)], Sql::null());
                    }
                    values.push(variant_carrier(meta.value_kind, rendered));
                    r.guard = outer.clone();
                }
                Sql::value(ValueOp::Coalesce, values)
            }
            Expression {
                meta,
                kind:
                    ExpressionKind::Case {
                        branches, default, ..
                    },
                ..
            } => {
                if let Some(property) = self.strict_nullable_property(branches, *default)? {
                    return self.render(property, r);
                }
                let mut parts = Vec::new();
                let mut otherwise = *default;
                let outer = r.guard.clone();
                for b in branches {
                    match self.constant(b.when, 0)? {
                        Some(crate::datum::Datum::Boolean(false) | crate::datum::Datum::Null) => {
                            continue;
                        }
                        Some(crate::datum::Datum::Boolean(true)) => {
                            otherwise = b.then_value;
                            break;
                        }
                        _ => {}
                    }
                    let when = self.render(b.when, r)?;
                    let pending = r.guard.clone();
                    r.guard = Some(r.when(GuardTest::Branch {
                        when: when.clone(),
                        selected: true,
                    }));
                    let then_value =
                        variant_carrier(meta.value_kind, self.render(b.then_value, r)?);
                    parts.push((when.clone(), then_value));
                    r.guard = pending;
                    r.guard = Some(r.when(GuardTest::Branch {
                        when,
                        selected: false,
                    }));
                }
                let otherwise = variant_carrier(meta.value_kind, self.render(otherwise, r)?);
                r.guard = outer;
                if parts.is_empty() {
                    otherwise
                } else {
                    Sql::case(parts, otherwise)
                }
            }
            Expression {
                meta,
                kind:
                    ExpressionKind::In {
                        value, candidates, ..
                    },
            } => {
                let ids = candidates.clone();
                if ids.is_empty() {
                    return Ok("FALSE".into());
                }
                let values = self.render_list(ids.clone(), r)?;
                let probe = *value;
                if ids.len() == 1
                    && matches!(self.expr(ids[0])?.kind, ExpressionKind::Parameter { .. })
                {
                    let kind = meta
                        .value_kind
                        .ok_or("set parameter has no SQL value kind")?;
                    let parameter_type = self.expr(ids[0])?.meta.value_type;
                    let target = if parameter_type.as_ref().is_some_and(|value| {
                        matches!(&value.carrier, crate::formula::ParameterCarrier::Sdk(name) if name == "Integer")
                    }) {
                        PhysicalType::Int
                    } else {
                        PhysicalType::storage(kind)?
                    };
                    let value_sql = convert(
                        &"value".into(),
                        PhysicalType::Variant,
                        target,
                        CastPolicy::Proven,
                    )?;
                    let mut set = Select::new(vec![value_sql.aliased("__value")]);
                    set.distinct = true;
                    set.inline = true;
                    set.from = Some(From::plain(RelationRef::Flatten(values[0].clone())));
                    let set = set.query();
                    let value = self.join_probe(probe, r)?;
                    self.member_join(value, &set, r)
                } else {
                    let value = self.render(probe, r)?;
                    Sql::value(ValueOp::In, std::iter::once(value).chain(values))
                }
            }
            Expression {
                kind:
                    ExpressionKind::InQuery {
                        value,
                        candidate,
                        candidate_source,
                        ..
                    },
                ..
            } => {
                let source = candidate_source.as_ref();
                let tags = self.branch_membership(*value, *candidate, source)?;
                let (value, candidate) = self.membership_keys(*value, *candidate)?;
                if let Some(tags) = tags {
                    let tags = tags
                        .into_iter()
                        .map(|tag| literal(&tag.into()))
                        .collect::<Result<Vec<_>>>()?;
                    let tag = self.render_fact_tag(value, r)?;
                    return Ok(sql!("(", tag, " IN (", tags.join(", "), "))"));
                }
                // Facts of one base compare their identities untagged.
                let (value, candidate) = self.untagged(value, candidate)?;
                let entries = vec![Entry {
                    name: "__value".into(),
                    expression: candidate,
                }];
                let sql = self.compile_entries(entries, source.clone())?;
                let candidates = self.cte(&sql, Some("candidates"));
                let member = Sql::column("candidates", "__value");
                let mut set = Select::new(vec![member.clone()]);
                set.distinct = true;
                set.inline = true;
                set.from = Some(From::aliased(candidates, "candidates"));
                set.clauses.push(Clause::Where(vec![member.is_null(true)]));
                let set = set.query();
                let value = self.join_probe(value, r)?;
                self.member_join(value, &set, r)
            }
            Expression {
                meta,
                kind: ExpressionKind::NullCheck { value, .. },
            } => {
                let value = self.render(*value, r)?;
                value.is_null(meta.negated)
            }
            Expression {
                kind:
                    ExpressionKind::RangeContains {
                        value, parameter, ..
                    },
                ..
            } => {
                let parameter = self.expr(*parameter)?;
                let Expression {
                    kind: ExpressionKind::Parameter { name, .. },
                    ..
                } = parameter
                else {
                    return Err("range parameter must be a parameter expression".into());
                };
                let value = self.render(*value, r)?;
                sql!(
                    "COALESCE(((",
                    value,
                    " >= :",
                    name,
                    "_from) AND (",
                    value,
                    " < :",
                    name,
                    "_to)), FALSE)"
                )
            }
            Expression {
                kind: ExpressionKind::Property { .. },
                ..
            } => self.property(id, &e, r)?,
            Expression {
                kind: ExpressionKind::MetricRelation { .. },
                ..
            } => self.metric_relation(id, &e, r)?,
            Expression {
                meta,
                kind: ExpressionKind::Aggregate { metric, name, .. },
            } => {
                let value = if *name == Aggregate::Uniq {
                    self.fact_key(*metric)?.unwrap_or(*metric)
                } else {
                    *metric
                };
                let physical = self.physical(value)?;
                let value = self.render(value, r)?;
                let aggregate = match name {
                    Aggregate::Avg if physical == Some(PhysicalType::Int) => {
                        sql!("AVG(", decimal_operand(&value, physical)?, ")")
                    }
                    Aggregate::Uniq => Sql::value(ValueOp::DistinctCount, [value]),
                    Aggregate::Count => Sql::value(ValueOp::Count, [value]),
                    Aggregate::Sum if meta.metric_type == Some(StorageKind::Boolean) => {
                        sql!(
                            "SUM(CASE ",
                            value,
                            " WHEN TRUE THEN 1 WHEN FALSE THEN 0 END)"
                        )
                    }
                    Aggregate::Min | Aggregate::Max
                        if meta.metric_type == Some(StorageKind::Boolean) =>
                    {
                        let op = name.sql();
                        sql!(
                            "CASE ",
                            op,
                            "(CASE ",
                            value,
                            " WHEN TRUE THEN 1 WHEN FALSE THEN 0 END) WHEN 1 THEN TRUE WHEN 0 THEN FALSE END"
                        )
                    }
                    name => sql!(name.sql(), "(", value, ")"),
                };
                aggregate.group_aggregate()
            }
            Expression {
                kind:
                    ExpressionKind::Window {
                        metric,
                        name,
                        arguments,
                        partition_by,
                        order_by,
                        ..
                    },
                ..
            } => {
                let mut args = if *name == Window::RowNumber {
                    Vec::new()
                } else {
                    vec![self.render(*metric, r)?]
                };
                args.extend(self.render_list(arguments.clone(), r)?);
                let mut clauses = Vec::new();
                // A fact whose partition key is null belongs to no partition
                // and gets null, like a dropped grouping key (semantics §3.4).
                let mut null_keys = Vec::new();
                if !partition_by.clone().is_empty() {
                    let mut values = Vec::new();
                    for value in partition_by.clone() {
                        let key = self.fact_key(value)?.unwrap_or(value);
                        if !r.overrides.contains_key(&self.key(key)?) {
                            if let Some(leaves) = self.tuple_leaves(key)? {
                                for (_, leaf) in leaves {
                                    values.push(self.render(leaf, r)?);
                                }
                                continue;
                            }
                        }
                        let rendered = self.render(key, r)?;
                        if self.may_be_null(key)? {
                            null_keys.push(rendered.clone().is_null(false));
                        }
                        values.push(rendered);
                    }
                    clauses.push(sql!("PARTITION BY ", Sql::value(ValueOp::KeyList, values)));
                }
                if !order_by.clone().is_empty() {
                    // Nulls sort last explicitly; the engine default differs.
                    let values = self
                        .render_list(order_by.clone(), r)?
                        .into_iter()
                        .map(|value| Sql::value(ValueOp::Order { nulls_last: true }, [value]))
                        .collect::<Vec<_>>();
                    clauses.push(sql!("ORDER BY ", values.join(", ")));
                }
                let window = if *name == Window::Lag {
                    args.push(clauses.join(" "));
                    Sql::value(ValueOp::Lag, args)
                } else {
                    sql!(
                        name.sql(),
                        "(",
                        args.join(", "),
                        ") OVER (",
                        clauses.join(" "),
                        ")"
                    )
                };
                let window = Sql::value(ValueOp::WindowResult, [window]);
                if null_keys.is_empty() {
                    window
                } else {
                    Sql::case([(null_keys.join(" OR "), Sql::null())], window)
                }
            }
            Expression {
                kind: ExpressionKind::Top { .. },
                ..
            } => self.top(&e, r, false)?,
            Expression {
                kind: ExpressionKind::TopKey { ranked },
                ..
            } => {
                let top = self.expr(*ranked)?;
                self.top(&top, r, true)?
            }
            Expression {
                kind: ExpressionKind::ExactKey { value },
                ..
            } => {
                let exact = self.fact_key(*value)?.unwrap_or(*value);
                self.render(exact, r)?
            }
            Expression {
                kind: ExpressionKind::KeyedValue { carrier, .. },
                ..
            } => self.render(*carrier, r)?,
            Expression {
                kind: ExpressionKind::Group { .. },
                ..
            } => return Err(format!("unsupported SQL expression tag {}", e.tag()).into()),
        })
    }
    fn render_list(&mut self, ids: Vec<Id>, r: &mut Renderer) -> Result<Vec<Sql>> {
        ids.into_iter().map(|id| self.render(id, r)).collect()
    }
    fn call(&mut self, e: &Expression, r: &mut Renderer) -> Result<Sql> {
        let ExpressionKind::Call {
            name,
            arguments: operands,
        } = &e.kind
        else {
            return Err("expected a scalar SQL call".into());
        };
        let name = name.as_str();
        if name == "tuple_roles" {
            let [value] = operands[..] else {
                return Err("tuple_roles expects one value".into());
            };
            return self.render_tuple_roles(value, r);
        }
        if name == crate::semantic_plan::membership::FACT_TAG {
            let [value] = operands[..] else {
                return Err("fact_tag expects one value".into());
            };
            let key = self
                .fact_key(value)?
                .ok_or("fact_tag expects a fact-valued value")?;
            return self.render_fact_tag(key, r);
        }
        if let Some(slot) = self.tuple_slot(name, operands)? {
            // An aggregate stage may already have materialized the tuple
            // under an alias. Its original inputs then belong to the past stage.
            let reads_flat_column = matches!(
                self.expr(slot)?.kind,
                ExpressionKind::Field { plan, ref name }
                    if name.starts_with("__typeql_tuple_") && r.context.contains_key(&plan)
            );
            if reads_flat_column || !r.overrides.contains_key(&self.key(operands[0])?) {
                return self.render(slot, r);
            }
        }
        if matches!(name, "typeof" | "is_array") {
            if let [argument] = operands.as_slice() {
                if let Some((tag, value)) = self.known_variant_tag(*argument)? {
                    let result = if name == "typeof" {
                        literal(&tag.into())?
                    } else if tag == "ARRAY" {
                        "TRUE".into()
                    } else {
                        "FALSE".into()
                    };
                    if self.may_be_null(value)? {
                        let value = self.render(value, r)?;
                        return Ok(sql!(
                            "CASE WHEN ",
                            value,
                            " IS NOT NULL THEN ",
                            result,
                            " END"
                        ));
                    }
                    return Ok(result);
                }
            }
        }
        let args = self.render_list(operands.clone(), r)?;
        let arg = |i: usize| {
            args.get(i).ok_or_else(|| {
                crate::CoreError::Invalid(format!("SQL call {name} has no argument {}", i + 1))
            })
        };
        if let Some(kind) = name.strip_prefix("display_text_") {
            let kind = StorageKind::from_name(kind).ok_or("unsupported display scalar kind")?;
            return scalar_display_text(arg(0)?, &[kind]);
        }
        let syntax = ScalarCall::from_name(name).map_or(SqlSyntax::Function, ScalarCall::syntax);
        if name == "normalize_time_carrier" {
            let value = arg(0)?;
            return if self.physical(operands[0])? == Some(PhysicalType::Date) {
                convert(
                    value,
                    PhysicalType::Date,
                    PhysicalType::Timestamp,
                    CastPolicy::Exact,
                )
            } else {
                Ok(value.clone())
            };
        }
        if name == "number_text" {
            return scalar_display_text(arg(0)?, &[StorageKind::Number]);
        }
        if matches!(name, "lookup_number" | "lookup_text") {
            let value = arg(0)?;
            let kind = value.clone().type_name();
            return Ok(if name == "lookup_number" {
                let exact = convert(
                    value,
                    PhysicalType::Variant,
                    PhysicalType::Decimal,
                    CastPolicy::Proven,
                )?;
                let finite = convert(
                    value,
                    PhysicalType::Variant,
                    PhysicalType::Decimal,
                    CastPolicy::Nullable,
                )?;
                sql!(
                    "CASE WHEN ",
                    kind,
                    " IN ('INTEGER', 'DECIMAL', 'DECFLOAT') THEN ",
                    exact,
                    " WHEN ",
                    kind,
                    " = 'DOUBLE' THEN ",
                    finite,
                    " END"
                )
            } else {
                let text = convert(
                    value,
                    PhysicalType::Variant,
                    PhysicalType::Text,
                    CastPolicy::Proven,
                )?;
                sql!("CASE WHEN ", kind, " = 'VARCHAR' THEN ", text, " END")
            });
        }
        if let Some(kind) = name.strip_prefix("cast_refined_") {
            let target =
                PhysicalType::from_projection(kind).ok_or("invalid refined SQL carrier")?;
            let source = self.physical(operands[0])?.unwrap_or(PhysicalType::Variant);
            return convert(arg(0)?, source, target, CastPolicy::Proven);
        }
        if let Some(kind) = name.strip_prefix("selected_key_") {
            let target = PhysicalType::from_projection(kind).ok_or("invalid branch key carrier")?;
            let payload = convert(
                arg(1)?,
                PhysicalType::Variant,
                target,
                CastPolicy::Discriminated,
            )?;
            return Ok(Sql::case([(arg(0)?.clone(), payload)], Sql::null()));
        }
        Ok(match syntax {
            SqlSyntax::Cast(target) => {
                if target == "NUMBER" && self.physical(operands[0])? == Some(PhysicalType::Bool) {
                    return convert(
                        arg(0)?,
                        PhysicalType::Bool,
                        PhysicalType::Int,
                        CastPolicy::Exact,
                    );
                }
                let target = match target {
                    "VARCHAR" => PhysicalType::Text,
                    "NUMBER" => PhysicalType::Decimal,
                    "BOOLEAN" => PhysicalType::Bool,
                    "DATE" => PhysicalType::Date,
                    "TIME" => PhysicalType::Time,
                    "TIMESTAMP_TZ" => PhysicalType::Timestamp,
                    _ => return Err(format!("unsupported cast target {target}").into()),
                };
                convert(arg(0)?, PhysicalType::Variant, target, CastPolicy::Proven)?
            }
            SqlSyntax::Number if args.len() == 1 => convert(
                arg(0)?,
                PhysicalType::Text,
                PhysicalType::Decimal,
                CastPolicy::Nullable,
            )?,
            SqlSyntax::Number => sql!("TRY_TO_DECFLOAT(", args.join(", "), ")"),
            SqlSyntax::Timestamp => {
                if let [argument] = operands.as_slice() {
                    if let ExpressionKind::Literal { value } = self.expr(*argument)?.kind {
                        if let Some(utc) = value
                            .as_str()
                            .and_then(crate::temporal::normalize_timestamp)
                        {
                            return Ok(sql!("TO_TIMESTAMP_TZ(", literal(&utc.into())?, ")"));
                        }
                    }
                }
                timestamp_text(arg(0)?, args.get(1))
            }
            SqlSyntax::ConvertTimezone => sql!("CONVERT_TIMEZONE(", arg(1)?, ", ", arg(0)?, ")"),
            SqlSyntax::Tuple => Sql::product(args),
            SqlSyntax::FactKey => Sql::case(
                [(
                    arg(1)?.clone().is_null(true),
                    Sql::product([arg(0)?.clone(), arg(1)?.clone()]),
                )],
                Sql::null(),
            ),
            SqlSyntax::UtcDate => sql!(
                "TO_TIMESTAMP_TZ(TO_CHAR(",
                arg(0)?,
                ", 'YYYY-MM-DD') || ' 00:00:00 +00:00')"
            ),
            SqlSyntax::UtcWeek => {
                let utc = sql!("CONVERT_TIMEZONE('UTC', ", arg(0)?, ")");
                sql!(
                    "CAST(DATEADD('day', 1 - DAYOFWEEKISO(",
                    utc,
                    "), DATE_TRUNC('day', ",
                    utc,
                    ")) AS DATE)"
                )
            }
            SqlSyntax::AddSeconds => {
                let input = arg(0)?;
                let utc = if self.physical(operands[0])? == Some(PhysicalType::Date) {
                    convert(
                        input,
                        PhysicalType::Date,
                        PhysicalType::Timestamp,
                        CastPolicy::Exact,
                    )?
                } else {
                    sql!("CONVERT_TIMEZONE('UTC', ", input, ")")
                };
                sql!(
                    "DATEADD('nanosecond', CAST((",
                    arg(1)?,
                    " * 1000000000) AS NUMBER(38,0)), ",
                    utc,
                    ")"
                )
            }
            SqlSyntax::AddMonths => sql!(
                "DATEADD('month', ",
                arg(1)?,
                ", CONVERT_TIMEZONE('UTC', ",
                arg(0)?,
                "))"
            ),
            SqlSyntax::ElapsedSeconds => sql!(
                "(DATEDIFF('nanosecond', ",
                arg(1)?,
                ", ",
                arg(0)?,
                ") / 1000000000.0)"
            ),
            _ if name == "is_unit_key" => Sql::value(ValueOp::IsUnit, [arg(0)?.clone()]),
            _ if name == "fact_base" => Sql::value(
                ValueOp::Field {
                    position: 0,
                    carrier: Some(PhysicalType::Text),
                },
                [arg(0)?.clone()],
            ),
            _ if name == "to_varchar" => convert(
                arg(0)?,
                PhysicalType::Variant,
                PhysicalType::Text,
                CastPolicy::Proven,
            )?,
            _ if name == "to_variant" => Sql::value(ValueOp::Variant, [arg(0)?.clone()]),
            _ if name == "typeof" => arg(0)?.clone().type_name(),
            _ if name == "is_array" => Sql::value(ValueOp::IsProduct, [arg(0)?.clone()]),
            _ if name.starts_with("display_scalar_text_") => {
                let kinds = name["display_scalar_text_".len()..]
                    .split('_')
                    .map(StorageKind::from_name)
                    .collect::<Option<Vec<_>>>()
                    .ok_or("unsupported compound display scalar kinds")?;
                scalar_display_text(arg(0)?, &kinds)?
            }
            _ if name == "display_date" => convert(
                arg(0)?,
                PhysicalType::Variant,
                PhysicalType::Date,
                CastPolicy::Proven,
            )?,
            _ if name.starts_with("tuple_left_")
                || name.starts_with("tuple_right_")
                || name.starts_with("tuple_element_") =>
            {
                let (position, kind) = if let Some(kind) = name.strip_prefix("tuple_left_") {
                    (0, kind)
                } else if let Some(kind) = name.strip_prefix("tuple_element_") {
                    let ExpressionKind::Literal { value } = self.expr(operands[1])?.kind else {
                        return Err("product projection index must be literal".into());
                    };
                    (
                        match value {
                            crate::datum::Datum::Integer(value) => usize::try_from(value),
                            crate::datum::Datum::Unsigned(value) => usize::try_from(value),
                            _ => return Err("invalid product projection index".into()),
                        }
                        .map_err(|_| "invalid product projection index")?,
                        kind,
                    )
                } else {
                    (1, name.strip_prefix("tuple_right_").unwrap())
                };
                let kind = kind.strip_prefix("keyed_").unwrap_or(kind);
                Sql::value(
                    ValueOp::Field {
                        position,
                        carrier: PhysicalType::from_projection(kind),
                    },
                    [arg(0)?.clone()],
                )
            }
            _ if name.starts_with("utc_period_") || name.starts_with("period_") => {
                let (unit, value) = if let Some(unit) = name.strip_prefix("utc_period_") {
                    (unit, sql!("CONVERT_TIMEZONE('UTC', ", arg(0)?, ")"))
                } else {
                    (&name[7..], arg(0)?.clone())
                };
                let truncated = sql!("DATE_TRUNC(", literal(&unit.into())?, ", ", value, ")");
                if matches!(unit, "year" | "quarter" | "month" | "week" | "day") {
                    sql!("CAST(", truncated, " AS DATE)")
                } else {
                    truncated
                }
            }
            _ if name.starts_with("datediff_") => sql!(
                "DATEDIFF(",
                literal(&name[9..].into())?,
                ", ",
                arg(1)?,
                ", ",
                arg(0)?,
                ")"
            ),
            _ => sql!(name.to_ascii_uppercase(), "(", args.join(", "), ")"),
        })
    }

    fn render_tuple_roles(&mut self, value: Id, renderer: &mut Renderer) -> Result<Sql> {
        let key = self
            .fact_key(value)?
            .ok_or("tuple roles require a named product key")?;
        let key = self.render(key, renderer)?;
        Ok(Sql::value(
            ValueOp::Field {
                position: 2,
                carrier: Some(PhysicalType::Text),
            },
            [key],
        ))
    }

    fn render_fact_tag(&mut self, key: Id, renderer: &mut Renderer) -> Result<Sql> {
        if let ExpressionKind::Call { name, arguments } = self.expr(key)?.kind {
            if name == KEY {
                if let [tag, value] = arguments[..] {
                    let tag = self.render(tag, renderer)?;
                    if !self.may_be_null(value)? {
                        return Ok(tag);
                    }
                    let value = self.render(value, renderer)?;
                    return Ok(Sql::case([(value.is_null(true), tag)], Sql::null()));
                }
            }
        }
        if let ExpressionKind::Field { plan, name } = self.expr(key)?.kind {
            if name == KEY
                && self.fact_tags(plan)?.is_some()
                && !renderer.overrides.contains_key(&self.key(key)?)
            {
                if let Some(alias) = renderer.context.get(&plan) {
                    return Ok(Sql::column(alias, facts::FACT_TAG));
                }
            }
        }
        let key = self.render(key, renderer)?;
        Ok(Sql::value(
            ValueOp::Field {
                position: 0,
                carrier: Some(PhysicalType::Text),
            },
            [key],
        ))
    }
    fn property(&mut self, id: Id, e: &Expression, r: &mut Renderer) -> Result<Sql> {
        let Expression {
            meta,
            kind:
                ExpressionKind::Property {
                    parent,
                    name: field_name,
                },
        } = e
        else {
            return Err("expected a property projection".into());
        };
        if let ExpressionKind::Field { plan, .. } = self.expr(*parent)?.kind {
            if let Some(name) = self.local_property(id, plan)? {
                let alias = r
                    .context
                    .get(&plan)
                    .ok_or("semantic property is outside the SQL scope")?;
                return Ok(Sql::column(alias, &name));
            }
        }
        let target = meta
            .target_plan
            .ok_or_else(|| format!("semantic property {field_name} has no declared base model"))?;
        let plan = self.plan(target)?;
        let identity = plan.identity.clone().ok_or_else(|| {
            format!(
                "semantic property {}.{} requires a unique non-null identity",
                plan.name, field_name
            )
        })?;
        if !plan
            .schema
            .iter()
            .any(|c| c.name == identity && c.unique && !c.nullable)
        {
            return Err(format!(
                "semantic property {}.{} requires a unique non-null identity",
                plan.name, field_name
            )
            .into());
        }
        if !plan.schema.iter().any(|c| c.name == *field_name) {
            return Err(format!(
                "semantic property {}.{} has no row realization",
                plan.name, field_name
            )
            .into());
        }
        if let Some((probe, key_column)) = self.direct_inverse(*parent, &plan)? {
            let probe = self.join_probe(probe, r)?;
            return self.join_property(&plan, probe, key_column, field_name, meta.inner_join, r);
        }
        let mut typed = if has_fact_domain(&plan) {
            self.fact_key(*parent)?
        } else {
            None
        };
        // A statically known base has the same tag on both sides. Its
        // exact identifier can be used even when an optional metric has
        // guarded the identity with a CASE.
        if let (Some(exact), Some(FactDomain::Nominal(base))) = (typed, &plan.fact_domain) {
            if self.nominal_carrier(exact, *parent, &base.key()?)? {
                if *field_name == identity
                    && matches!(self.expr(exact)?.kind, ExpressionKind::Call { ref name, .. } if name == KEY)
                {
                    return self.render(*parent, r);
                }
                typed = None;
            }
        }
        let rendered = self.join_probe(typed.unwrap_or(*parent), r)?;
        let identity = if typed.is_some() {
            FACT.to_string()
        } else {
            identity
        };
        self.join_property(&plan, rendered, identity, field_name, meta.inner_join, r)
    }

    fn nominal_carrier(&self, key: Id, value: Id, tag: &str) -> Result<bool> {
        let mut pending = vec![(key, value)];
        let mut seen = HashSet::new();
        while let Some((key, value)) = pending.pop() {
            if !seen.insert((key, value)) {
                continue;
            }
            match (&self.expression(key)?.kind, &self.expression(value)?.kind) {
                (ExpressionKind::Null {}, ExpressionKind::Null {}) => {}
                (ExpressionKind::Call { name, arguments }, _) if name == KEY => {
                    let [key_tag, carrier] = arguments.as_slice() else {
                        return Ok(false);
                    };
                    if *carrier != value
                        || !matches!(&self.expression(*key_tag)?.kind,
                            ExpressionKind::Literal { value: crate::datum::Datum::String(text) } if text == tag)
                    {
                        return Ok(false);
                    }
                }
                (
                    ExpressionKind::Case {
                        branches: keys,
                        default: key,
                    },
                    ExpressionKind::Case {
                        branches: values,
                        default: value,
                    },
                ) if keys.len() == values.len() => {
                    pending.push((*key, *value));
                    for (key, value) in keys.iter().zip(values) {
                        if key.when != value.when {
                            return Ok(false);
                        }
                        pending.push((key.then_value, value.then_value));
                    }
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    /// A lookup and the subsequent property read can use the same target
    /// row if the inverse scans this exact population by its stored key.
    fn direct_inverse(
        &mut self,
        expression: Id,
        target: &Relation,
    ) -> Result<Option<(Id, String)>> {
        let expression = self.expr(expression)?;
        let ExpressionKind::MetricRelation {
            parent,
            key,
            value,
            value_source,
        } = expression.kind
        else {
            return Ok(None);
        };
        if expression.meta.name.as_deref() != Some("inverse") {
            return Ok(None);
        }
        let Source::Plan { id: inverse_id } = *value_source else {
            return Ok(None);
        };
        let ExpressionKind::Field { plan, name } = self.expr(value)?.kind else {
            return Ok(None);
        };
        if plan != inverse_id || name != FACT {
            return Ok(None);
        }
        let ExpressionKind::Field { plan, name } = self.expr(key)?.kind else {
            return Ok(None);
        };
        let inverse = self.plan(inverse_id)?;
        let Some(inverse_key) = inverse
            .schema
            .iter()
            .find(|column| column.name == name && column.unique && !column.nullable)
        else {
            return Ok(None);
        };
        if plan != inverse_id {
            return Ok(None);
        }
        let target_key = if inverse_id == target.id {
            inverse_key
        } else {
            let (
                Plan::Result {
                    result_source: decoded,
                },
                Plan::Result {
                    result_source: rows,
                },
            ) = (&inverse.plan, &target.plan)
            else {
                return Ok(None);
            };
            let identity = |plan: &Relation| {
                plan.schema
                    .iter()
                    .find(|column| Some(&column.name) == plan.identity.as_ref())
                    .and_then(|column| column.expression)
            };
            let (Some(inverse_identity), Some(target_identity)) =
                (identity(&inverse), identity(target))
            else {
                return Ok(None);
            };
            if decoded != rows || self.key(inverse_identity)? != self.key(target_identity)? {
                return Ok(None);
            }
            let Some(encoded_key) = inverse_key.expression else {
                return Ok(None);
            };
            let encoded_key = self.key(encoded_key)?;
            let mut equivalent = None;
            for column in &target.schema {
                if let Some(expression) = column
                    .expression
                    .filter(|_| column.unique && !column.nullable)
                {
                    if self.key(expression)? == encoded_key {
                        equivalent = Some(column);
                        break;
                    }
                }
            }
            let Some(equivalent) = equivalent else {
                return Ok(None);
            };
            equivalent
        };
        if let Some(column) = &target_key.fact_key_column {
            if inverse_key.fact_key_column.is_none() {
                return Ok(None);
            }
            let (probe, lookup) = self.fact_keys(parent, key)?;
            let (probe, lookup) = self.untagged(probe, lookup)?;
            let stored = self.fact_key(key)?.unwrap_or(key);
            if self.key(lookup)? != self.key(stored)? {
                return Ok(None);
            }
            return Ok(Some((probe, column.clone())));
        }
        // A nominal tag does not stand in for the declared storage column.
        if self.fact_key(key)?.is_some() || self.fact_key(parent)?.is_some() {
            return Ok(None);
        }
        let (probe, _) = self.comparison_keys(parent, key)?;
        Ok(Some((probe, target_key.name.clone())))
    }

    fn strict_nullable_property(
        &mut self,
        branches: &[crate::formula::Branch],
        default: Id,
    ) -> Result<Option<Id>> {
        let [branch] = branches else {
            return Ok(None);
        };
        if !matches!(self.expr(default)?.kind, ExpressionKind::Null {}) {
            return Ok(None);
        }
        let condition = self.expr(branch.when)?;
        let ExpressionKind::NullCheck { value } = condition.kind else {
            return Ok(None);
        };
        if !condition.meta.negated {
            return Ok(None);
        }
        let property = self.expr(branch.then_value)?;
        let (Some(target), ExpressionKind::Property { parent, .. }) =
            (property.meta.target_plan, property.kind)
        else {
            return Ok(None);
        };
        if self.key(value)? != self.key(parent)? {
            return Ok(None);
        }
        let plan = self.plan(target)?;
        if self.direct_inverse(parent, &plan)?.is_some() {
            return Ok(Some(branch.then_value));
        }
        // A strict scalar equality in a left lookup already propagates
        // NULL from its probe. Use that proof for optional references.
        if !property.meta.inner_join && !self.may_raise(parent)? {
            if let (Some(FactDomain::Nominal(base)), Some(key)) =
                (plan.fact_domain, self.fact_key(parent)?)
            {
                if self.nominal_carrier(key, parent, &base.key()?)? {
                    return Ok(Some(branch.then_value));
                }
            }
        }
        Ok(None)
    }

    fn lookup_from_projection(&mut self, expression: Id) -> Result<bool> {
        let expression = self.expr(expression)?;
        let ExpressionKind::Property { parent, .. } = expression.kind else {
            return Ok(false);
        };
        let Some(target) = expression.meta.target_plan else {
            return Ok(false);
        };
        let inverse = self.origin(parent, &mut HashSet::new())?;
        Ok(inverse != parent && self.direct_inverse(inverse, &self.plan(target)?)?.is_some())
    }

    fn join_property(
        &mut self,
        plan: &Relation,
        parent: JoinProbe,
        identity: String,
        field: &str,
        inner: bool,
        r: &mut Renderer,
    ) -> Result<Sql> {
        let key = SemanticJoinKey {
            plan: plan.id,
            probe: parent.key.clone(),
            key_column: identity.clone(),
            inner,
        };
        let available = parent.key.available(|probe| {
            r.semantic
                .get(&SemanticJoinKey {
                    plan: key.plan,
                    probe: probe.clone(),
                    key_column: key.key_column.clone(),
                    inner,
                })
                .copied()
        });
        let index = if let Some(index) = available {
            index
        } else {
            let index = r.joins.len();
            let alias = format!("{}_{}", label(&plan.name), index + 1);
            let fields = if identity == FACT {
                BTreeSet::new()
            } else {
                BTreeSet::from([identity.clone()])
            };
            r.joins.push(Join::Semantic {
                plan: plan.id,
                alias,
                parent,
                identity,
                fields,
                inner,
            });
            r.semantic.insert(key, index);
            index
        };
        if let Join::Semantic { alias, fields, .. } = &mut r.joins[index] {
            fields.insert(field.into());
            Ok(Sql::column(alias, field))
        } else {
            Err("invalid semantic join".into())
        }
    }
    /// Membership of `value` in the distinct values of `set`: a LEFT JOIN to
    /// the set's CTE instead of an `IN (SELECT ...)` subquery. A null value
    /// gives null, as `IN` does.
    fn member_join(&mut self, value: JoinProbe, set: &Query, r: &mut Renderer) -> Sql {
        let set = self.cte(set, Some("members"));
        let key = LookupKey::Membership {
            relation: set.clone(),
            value: value.key.clone(),
        };
        let matched = if let Some(column) = r.lookups.get(&key) {
            column.qualified()
        } else {
            let alias = format!("member_{}", r.joins.len() + 1);
            let column = LookupColumn {
                alias,
                column: "__value".into(),
            };
            let target = column.qualified();
            r.joins.push(Join::Sql(JoinClause::equal(
                set,
                &column.alias,
                value.operand.fragment(),
                &column.column,
            )));
            r.lookups.insert(key, column);
            target
        };
        Sql::case(
            [(value.operand.fragment().is_null(false), Sql::null())],
            matched.is_null(true),
        )
    }
    /// Two fact keys with one literal tag are equal exactly when their
    /// values are: a join compares the values, not tagged arrays.
    fn untagged(&mut self, left: Id, right: Id) -> Result<(Id, Id)> {
        let tagged = |c: &mut Self, id: Id| -> Result<Option<(crate::datum::Datum, Id)>> {
            let ExpressionKind::Call { name, arguments } = c.expr(id)?.kind else {
                return Ok(None);
            };
            let [tag, value] = arguments[..] else {
                return Ok(None);
            };
            if name != KEY {
                return Ok(None);
            }
            Ok(match c.expr(tag)?.kind {
                ExpressionKind::Literal { value: tag } => Some((tag, value)),
                _ => None,
            })
        };
        Ok(match (tagged(self, left)?, tagged(self, right)?) {
            (Some((a, left)), Some((b, right))) if a == b => (left, right),
            _ => (left, right),
        })
    }
    /// A group key that is a reference recovered by the lookup of its key in
    /// the key's own table (`id⁻¹(BUYER_ID)` where the key is the identity):
    /// grouped by the stored key itself, a lookup joined by that identity
    /// drops a dangling or null key exactly as the lookup would. Returns the
    /// stored key as a new column of the population.
    fn raw_group_key(&mut self, key: Id) -> Result<Option<Id>> {
        let ExpressionKind::Field { plan, name } = self.expr(key)?.kind else {
            return Ok(None);
        };
        let Some(column) = self.plan(plan)?.schema.into_iter().find(|c| c.name == name) else {
            return Ok(None);
        };
        let Some(expression) = column.expression else {
            return Ok(None);
        };
        let ExpressionKind::MetricRelation {
            parent,
            key: lookup_key,
            value,
            value_source,
        } = self.expr(expression)?.kind
        else {
            return Ok(None);
        };
        let Source::Plan { id: inverse } = *value_source else {
            return Ok(None);
        };
        let inverse = self.plan(inverse)?;
        let (Some(identity), Some(lookup_key), Some(value)) = (
            inverse.identity.clone(),
            self.field_of(lookup_key, inverse.id)?,
            self.field_of(value, inverse.id)?,
        ) else {
            return Ok(None);
        };
        if value != FACT && value != identity {
            return Ok(None);
        }
        let expression_of = |name: &str| {
            inverse
                .schema
                .iter()
                .find(|c| c.name == name)
                .and_then(|c| c.expression)
        };
        match (expression_of(&lookup_key), expression_of(&identity)) {
            (Some(a), Some(b)) if self.key(a)? == self.key(b)? => {}
            _ => return Ok(None),
        }
        let raw = format!("{name}__stored_key");
        let target = self
            .plans
            .get_mut(&plan)
            .ok_or("missing grouped population")?;
        let target = std::sync::Arc::make_mut(target);
        if !target.schema.iter().any(|c| c.name == raw) {
            target.schema.push(Column {
                name: raw.clone(),
                kind: column.kind,
                nullable: true,
                expression: Some(parent),
                type_key: column.type_key.clone(),
                ..Default::default()
            });
        }
        Ok(Some(self.graph.expressions.add(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Field { plan, name: raw },
        })?))
    }
    fn field_of(&self, id: Id, plan: Id) -> Result<Option<String>> {
        Ok(match self.expr(id)?.kind {
            ExpressionKind::Field { plan: owner, name } if owner == plan => Some(name),
            _ => None,
        })
    }
    /// `id` with every use of `from` replaced by `to`, sources included.
    fn substitute(&mut self, id: Id, from: Id, to: Id, memo: &mut HashMap<Id, Id>) -> Result<Id> {
        if id == from {
            return Ok(to);
        }
        if let Some(done) = memo.get(&id) {
            return Ok(*done);
        }
        let expression = self.expr(id)?;
        let mut children = Vec::new();
        let mut sources = Vec::new();
        expression.visit_refs(
            &mut |child: &Id| {
                children.push(*child);
                Ok(())
            },
            &mut |_| Ok(()),
            &mut |source: &Box<Source>| {
                sources.push(source.as_ref().clone());
                Ok(())
            },
        )?;
        let mut mapped = HashMap::new();
        for child in children {
            if child != 0 {
                let new = self.substitute(child, from, to, memo)?;
                mapped.insert(child, new);
            }
        }
        let mut new_sources = Vec::new();
        for source in sources {
            new_sources.push(self.substitute_source(&source, from, to, memo)?);
        }
        let changed = mapped.iter().any(|(a, b)| a != b) || new_sources.iter().any(|(_, c)| *c);
        let result = if changed {
            let mut sources = new_sources.into_iter();
            let node = expression.try_map_refs(
                &mut |child: Id| Ok(mapped.get(&child).copied().unwrap_or(child)),
                &mut Ok,
                &mut |old: Box<Source>| {
                    Ok(sources
                        .next()
                        .map(|(source, _)| Box::new(source))
                        .unwrap_or(old))
                },
            )?;
            self.graph.expressions.add(node)?
        } else {
            id
        };
        memo.insert(id, result);
        Ok(result)
    }
    fn substitute_source(
        &mut self,
        source: &Source,
        from: Id,
        to: Id,
        memo: &mut HashMap<Id, Id>,
    ) -> Result<(Source, bool)> {
        Ok(match source {
            Source::Plan { .. } | Source::Unit => (source.clone(), false),
            Source::Group {
                input,
                group_key,
                dimension_filter,
                key,
            } => {
                let (input, changed_input) = self.substitute_source(input, from, to, memo)?;
                let group = group_key
                    .map(|id| self.substitute(id, from, to, memo))
                    .transpose()?;
                let filter = dimension_filter
                    .map(|id| self.substitute(id, from, to, memo))
                    .transpose()?;
                let changed = changed_input || group != *group_key || filter != *dimension_filter;
                (
                    Source::Group {
                        input: Box::new(input),
                        group_key: group,
                        dimension_filter: filter,
                        key: key.clone(),
                    },
                    changed,
                )
            }
            Source::Filter {
                input,
                dimension_filter,
                key,
            } => {
                let (input, changed_input) = self.substitute_source(input, from, to, memo)?;
                let filter = self.substitute(*dimension_filter, from, to, memo)?;
                (
                    Source::Filter {
                        input: Box::new(input),
                        dimension_filter: filter,
                        key: key.clone(),
                    },
                    changed_input || filter != *dimension_filter,
                )
            }
        })
    }
    /// A source compared by the structure of its keys and filters.
    fn population_key(&mut self, source: &Source) -> Result<PopulationKey> {
        Ok(match source {
            Source::Plan { id } => PopulationKey::Plan(*id),
            Source::Unit => PopulationKey::Unit,
            Source::Group {
                input,
                group_key,
                dimension_filter,
                ..
            } => PopulationKey::Group {
                input: Box::new(self.population_key(input)?),
                key: group_key.map(|id| self.key(id)).transpose()?,
                filter: dimension_filter.map(|id| self.key(id)).transpose()?,
            },
            Source::Filter {
                input,
                dimension_filter,
                ..
            } => PopulationKey::Filter {
                input: Box::new(self.population_key(input)?),
                predicate: self.key(*dimension_filter)?,
            },
        })
    }
    /// Equality over a declared scalar key uses a single exact carrier.
    /// A stored mixed carrier is decoded only for the matching physical kind.
    fn comparison_keys(&mut self, left: Id, right: Id) -> Result<(Id, Id)> {
        use PhysicalType::{Decimal, Int, Text, Variant};
        let conversions = match (self.physical(left)?, self.physical(right)?) {
            (Some(Int), Some(Decimal)) => [Some("cast_refined_number"), None],
            (Some(Decimal), Some(Int)) => [None, Some("cast_refined_number")],
            (Some(Variant), Some(Int)) => [Some("lookup_number"), Some("cast_refined_number")],
            (Some(Int), Some(Variant)) => [Some("cast_refined_number"), Some("lookup_number")],
            (Some(Variant), Some(Decimal)) => [Some("lookup_number"), None],
            (Some(Decimal), Some(Variant)) => [None, Some("lookup_number")],
            (Some(Variant), Some(Text)) => [Some("lookup_text"), None],
            (Some(Text), Some(Variant)) => [None, Some("lookup_text")],
            _ => [None, None],
        };
        let mut cast = |id, name: Option<&str>| {
            name.map_or(Ok(id), |name| {
                self.graph.expressions.add(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Call {
                        name: name.into(),
                        arguments: vec![id],
                    },
                })
            })
        };
        Ok((cast(left, conversions[0])?, cast(right, conversions[1])?))
    }

    /// The join parent and the CTE key of a metric relation.
    fn relation_keys(&mut self, e: &Expression) -> Result<(Id, Id)> {
        let ExpressionKind::MetricRelation {
            parent,
            key,
            value_source,
            ..
        } = &e.kind
        else {
            return Err("expected a computed metric relation".into());
        };
        let (parent, key_expression) = if e.meta.asof.is_some() {
            (*parent, *key)
        } else if value_source.grouping().and_then(Source::group_key) == Some(*key) {
            self.grouping_keys(*parent, *key)?
        } else {
            self.fact_keys(*parent, *key)?
        };
        let (parent, key_expression) = self.untagged(parent, key_expression)?;
        self.comparison_keys(parent, key_expression)
    }
    fn metric_relation(&mut self, id: Id, e: &Expression, r: &mut Renderer) -> Result<Sql> {
        let Expression {
            meta,
            kind:
                ExpressionKind::MetricRelation {
                    value,
                    value_source,
                    key: group_key,
                    ..
                },
        } = e
        else {
            return Err("expected a computed metric relation".into());
        };
        let asof = meta.asof;
        let source = value_source.as_ref();
        let (parent, key_expression) = self.relation_keys(e)?;
        let window = matches!(self.expr(*value)?.kind, ExpressionKind::Window { .. });
        let aggregated = !self.aggregates([*value])?.is_empty();
        if asof.is_none() && !window && !aggregated {
            if let Some(result) =
                self.tuple_lookup(id, parent, key_expression, *value, source, r)?
            {
                return Ok(result);
            }
        }
        let parent = self.join_probe(parent, r)?;
        let lookup_expression = self.key(id)?;
        let key = LookupKey::Metric {
            probe: parent.key.clone(),
            expression: lookup_expression,
        };
        if let Some(column) = parent.key.available(|probe| {
            r.lookups.get(&LookupKey::Metric {
                probe: probe.clone(),
                expression: lookup_expression,
            })
        }) {
            return Ok(column.qualified());
        }
        let group = SharedLookup {
            probe: parent.key.clone(),
            population: self.population_key(source)?,
            key: self.key(key_expression)?,
            window,
        };
        let share = asof.is_none() && (window || aggregated);
        let index = if let Some(index) = share.then(|| r.computed.get(&group).copied()).flatten() {
            index
        } else {
            let name = meta
                .name
                .as_deref()
                .filter(|name| !name.is_empty())
                .unwrap_or("metric");
            let index = r.joins.len();
            let alias = format!("{}_{}", label(name), index + 1);
            r.joins.push(Join::Metric(MetricJoin {
                source: source.clone(),
                alias,
                name: name.into(),
                parent,
                group_key: *group_key,
                window,
                asof,
                entries: vec![Entry {
                    name: "__key".into(),
                    expression: key_expression,
                }],
            }));
            if share {
                r.computed.insert(group, index);
            }
            index
        };
        let Join::Metric(join) = &mut r.joins[index] else {
            return Err(crate::CoreError::Internal(
                "invalid pending metric lookup".into(),
            ));
        };
        let column = if join.entries.len() == 1 {
            "__value".to_owned()
        } else {
            format!("__value_{}", join.entries.len())
        };
        join.entries.push(Entry {
            name: column.clone(),
            expression: *value,
        });
        let output = LookupColumn {
            alias: join.alias.clone(),
            column,
        };
        let value = output.qualified();
        r.lookups.insert(key, output);
        Ok(value)
    }

    fn lower_metric_join(&mut self, join: &MetricJoin) -> Result<JoinClause> {
        let MetricJoin {
            source,
            alias,
            name,
            parent,
            group_key,
            window,
            asof,
            entries,
        } = join;
        let (window, asof) = (*window, *asof);
        let mut entries = entries.clone();
        let aggregated = !self
            .aggregates(entries.iter().skip(1).map(|entry| entry.expression))?
            .is_empty();
        // Aggregates by a reference whose lookup only checks the stored key
        // group by that key; the join by the identity drops dangling keys.
        let mut source = source.clone();
        if asof.is_none()
            && !window
            && aggregated
            && self.key(entries[0].expression)? == self.key(*group_key)?
        {
            if let Some(raw) = self.raw_group_key(entries[0].expression)? {
                let from = entries[0].expression;
                let mut memo = HashMap::new();
                for entry in entries.iter_mut().skip(1) {
                    entry.expression = self.substitute(entry.expression, from, raw, &mut memo)?;
                }
                entries[0].expression = raw;
                source = self.substitute_source(&source, from, raw, &mut memo)?.0;
            }
        }
        let source = &source;
        let plan = self
            .source_plan(source)
            .ok_or("computed metric relation has no source plan")?;
        let aggregates = self.aggregates(entries.iter().map(|entry| entry.expression))?;
        let sql = if window || aggregates.is_empty() {
            self.compile_entries(entries, source.clone())?
        } else {
            self.aggregate_stages(entries, plan, aggregates, Some(source))?
        };
        let target_relation = self.cte(&sql, Some(name));
        Ok(match asof {
            None => JoinClause::equal(target_relation, alias, parent.operand.fragment(), "__key"),
            Some(fallback) => JoinClause::Temporal {
                target: From::aliased(target_relation, alias),
                probe: parent.operand.fragment(),
                fallback,
            },
        })
    }

    /// Resolve the most recent defined observation on the combined key
    /// timeline. RANGE includes observations tied with the probe key.
    fn temporal_lookup(
        &mut self,
        input: RelationRef,
        target: RelationRef,
        key: &str,
        fallback: crate::formula::AsofFallback,
    ) -> RelationRef {
        let probe = Sql::column("p", key);
        let mut probes = Select::new(vec![
            probe.clone().aliased("__key"),
            Sql::null().aliased("__observation"),
            Sql::from("TRUE").aliased("__probe"),
        ]);
        probes.from = Some(From::aliased(input, "p"));
        probes.distinct = true;
        probes
            .clauses
            .push(Clause::Where(vec![probe.is_null(true)]));

        let key = Sql::column("o", "__key");
        let value = Sql::column("o", "__value");
        let mut observations = Select::new(vec![key.clone(), value.clone()]);
        observations.from = Some(From::aliased(target, "o"));
        observations
            .clauses
            .push(Clause::Where(vec![key.is_null(true), value.is_null(true)]));
        let observations = self.cte(&observations.query(), Some("observations"));

        let key = Sql::column("o", "__key");
        let mut observed = Select::new(vec![
            key.clone(),
            key.aliased("__observation"),
            Sql::from("FALSE").aliased("__probe"),
        ]);
        observed.from = Some(From::aliased(observations.clone(), "o"));
        let union = Query::union(vec![probes.query(), observed.query()], true);

        let key = Sql::column("t", "__key");
        let probe = Sql::column("t", "__probe");
        let observation = Sql::column("t", "__observation");
        let previous = sql!(
            "MAX(",
            observation,
            ") OVER (ORDER BY ",
            key,
            " RANGE BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW)"
        );
        let selected = match fallback {
            crate::formula::AsofFallback::None => previous,
            crate::formula::AsofFallback::Next => {
                sql!("COALESCE(", previous, ", MIN(", observation, ") OVER ())")
            }
        };
        let selected = Sql::value(ValueOp::WindowResult, [selected]);
        let mut align = Select::new(vec![key, probe, selected.aliased("__selected")]);
        align.from = Some(From::aliased(self.cte(&union, Some("timeline")), "t"));

        let mut result = Select::new(vec![Sql::column("p", "__key"), Sql::column("o", "__value")]);
        result.from = Some(From::aliased(
            self.cte(&align.query(), Some("asof_keys")),
            "p",
        ));
        result.joins.push(JoinClause::equal(
            observations,
            "o",
            Sql::column("p", "__selected"),
            "__key",
        ));
        result
            .clauses
            .push(Clause::Where(vec![Sql::column("p", "__probe")]));
        self.cte(&result.query(), Some("asof"))
    }

    /// An inverse over a constructed tuple has one equality per leaf.
    /// The tuple is present even if any of those leaves is null.
    fn tuple_lookup(
        &mut self,
        lookup: Id,
        parent: Id,
        target: Id,
        value: Id,
        source: &Source,
        renderer: &mut Renderer,
    ) -> Result<Option<Sql>> {
        let (Some(probes), Some(targets)) =
            (self.tuple_leaves(parent)?, self.tuple_leaves(target)?)
        else {
            return Ok(None);
        };
        if probes.is_empty()
            || !probes
                .iter()
                .map(|(path, _)| path)
                .eq(targets.iter().map(|(path, _)| path))
            || (renderer.guard.is_some() && self.may_raise(parent)?)
        {
            return Ok(None);
        }
        let pairs = probes
            .into_iter()
            .zip(targets)
            .map(|((_, probe), (_, target))| (probe, target));
        let mut leaves = Vec::new();
        for (probe, target) in pairs {
            let (Some(probe_type), Some(target_type)) =
                (self.physical(probe)?, self.physical(target)?)
            else {
                return Ok(None);
            };
            if target_type == PhysicalType::Variant || probe_type != target_type {
                return Ok(None);
            }
            leaves.push((probe, target));
        }
        let key = LookupKey::Metric {
            probe: ProbeKey {
                expression: self.key(parent)?,
                guard: None,
            },
            expression: self.key(lookup)?,
        };
        if let Some(found) = renderer.lookups.get(&key) {
            return Ok(Some(found.qualified()));
        }
        let mut entries = Vec::new();
        let mut keys = Vec::new();
        for (index, (probe, target)) in leaves.into_iter().enumerate() {
            let column = format!("__key_{index}");
            let null_safe = self.may_be_null(probe)? && self.may_be_null(target)?;
            let probe = self.join_probe(probe, renderer)?.operand;
            keys.push(JoinKey {
                probe: probe.fragment(),
                column: column.clone(),
                null_safe,
            });
            entries.push(Entry {
                name: column,
                expression: target,
            });
        }
        let name = self
            .expr(lookup)?
            .meta
            .name
            .unwrap_or_else(|| "metric".into());
        let alias = format!("{}_{}", label(&name), renderer.joins.len() + 1);
        let column = LookupColumn {
            alias: alias.clone(),
            column: "__value".into(),
        };
        entries.push(Entry {
            name: column.column.clone(),
            expression: value,
        });
        let input = self.compile_entries(entries, source.clone())?;
        let relation = self.cte(&input, Some(&name));
        renderer
            .joins
            .push(Join::Sql(JoinClause::keys(relation, &alias, keys)));
        let result = column.qualified();
        renderer.lookups.insert(key, column);
        Ok(Some(result))
    }
    fn top(&mut self, e: &Expression, r: &mut Renderer, project_key: bool) -> Result<Sql> {
        let ExpressionKind::Top {
            value,
            by,
            limit,
            other,
            input_source,
        } = &e.kind
        else {
            return Err("expected a ranked expression".into());
        };
        let plan = input_source
            .as_ref()
            .and_then(|source| source.plan())
            .ok_or("top dimension has no row plan")?;
        let value = *value;
        let key = self.fact_key(value)?.unwrap_or(value);
        let wanted = self.required(&[value, key, *by], plan)?;
        let input = self.compile_plan(plan, Some(wanted))?;
        let alias = self.alias(plan, "top");
        let mut inner = Renderer::at(plan, alias.clone());
        let carrier = self.render(value, &mut inner)?;
        let exact = self.render(key, &mut inner)?;
        let by = self.render(*by, &mut inner)?;
        let mut select = Select::new(vec![exact.clone().aliased("__value")]);
        select.inline = true;
        select.from = Some(From::aliased(self.cte(&input, None), &alias));
        select.joins = self.joins(&inner)?;
        let mut groups = vec![carrier.clone()];
        let mut order = vec![Sql::value(
            ValueOp::Order { nulls_last: false },
            [carrier.clone()],
        )];
        if exact != carrier {
            order.push(Sql::value(
                ValueOp::Order { nulls_last: false },
                [exact.clone()],
            ));
            groups.push(exact.clone());
        }
        order.insert(0, sql!("SUM(", by, ") DESC NULLS LAST"));
        select.clauses.extend([
            Clause::Where(vec![exact.clone().is_null(true)]),
            Clause::Group(groups),
            Clause::Order(order),
            Clause::Limit(*limit),
        ]);
        let select = self.finish_select(select)?;
        let candidates = self.cte(&select, Some("top"));
        let probe = self.join_probe(key, r)?;
        let exact = probe.operand.value.clone();
        let joined = LookupKey::Rank {
            relation: candidates.clone(),
            value: probe.key.clone(),
        };
        let matched = if let Some(column) = r.lookups.get(&joined) {
            column.qualified()
        } else {
            let alias = format!("__top_match_{}", r.joins.len() + 1);
            let column = LookupColumn {
                alias,
                column: "__value".into(),
            };
            let target = column.qualified();
            r.joins.push(Join::Sql(JoinClause::equal(
                candidates,
                &column.alias,
                probe.operand.fragment(),
                &column.column,
            )));
            r.lookups.insert(joined, column);
            target
        };
        let other = *other;
        let (selected, other) = if project_key {
            (exact.clone(), self.fact_key(other)?.unwrap_or(other))
        } else {
            (self.render(value, r)?, other)
        };
        // A null category stays null (strict top, §3).
        Ok(Sql::case(
            [
                (matched.is_null(true), selected),
                (exact.is_null(false), Sql::null()),
            ],
            self.render(other, r)?,
        ))
    }
}

#[cfg(test)]
mod tests;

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

impl Relation {
    fn plan_reads_identity(&self, selected: &[Column]) -> bool {
        selected
            .iter()
            .any(|c| c.name == crate::model::READ_IDENTITY && c.physical.is_none())
    }
}

fn physical_read_label(plan: &Relation) -> Result<Sql> {
    let Some(FactDomain::PhysicalRead(binding)) = plan.fact_domain.as_ref() else {
        return Err(crate::CoreError::Internal(
            "physical read has no fact identity".into(),
        ));
    };
    literal(&format!("read:{binding}").into())
}

pub(crate) fn compile_graph(graph: Graph) -> Result<CompiledQuery> {
    let mut compiler = Compiler::new(graph);
    let sql = compiler.compile_entries(
        compiler.graph.entries.clone(),
        compiler.graph.source.clone(),
    )?;
    let parameters = compiler.parameters()?;
    let (ctes, sql) = compiler.finish_reads(sql);
    Ok(CompiledQuery {
        dialect: "snowflake".into(),
        sql: relation::print(&ctes, &sql)?,
        parameters,
    })
}

impl Compiler {
    fn read_source_column(&mut self, table: &str, alias: &str, column: &Column) -> Result<Sql> {
        let tag =
            if let (Some(physical), Some(crate::model::StoredKey::ScalarUnion { .. })) =
                (&column.physical, &column.stored_key)
            {
                let read = self.reads.entry(table.into()).or_default();
                let tag =
                    read.type_columns
                        .entry(physical.clone())
                        .or_insert_with(|| {
                            let mut name = format!("__typeql_kind_{physical}");
                            while self.graph.plans.iter().any(|plan| {
                    matches!(&plan.plan, Plan::Table { table: source } if source == table)
                        && plan.schema.iter().any(|column| column.physical.as_ref() == Some(&name))
                }) {
                    name.insert(0, '_');
                }
                            name
                        });
                Some(tag.as_str())
            } else {
                None
            };
        read_column(alias, column, tag)
    }

    fn physical_read(&mut self, table: &str, columns: impl Iterator<Item = String>) -> RelationRef {
        let read = self.reads.entry(table.into()).or_default();
        read.consumers += 1;
        read.columns.extend(columns);
        RelationRef::Cte(format!("__typeql_raw_{}", table_alias(table)))
    }

    fn finish_reads(self, output: Query) -> (Vec<(String, Query)>, Query) {
        let mut direct = HashMap::new();
        let mut ctes = Vec::new();
        for (table, read) in self.reads {
            let alias = table_alias(&table);
            let name = format!("__typeql_raw_{alias}");
            let relation = RelationRef::Table(table);
            if read.consumers == 1 && read.type_columns.is_empty() {
                direct.insert(name, relation);
            } else {
                let mut columns = read
                    .columns
                    .iter()
                    .map(|name| Sql::column(&alias, name))
                    .collect::<Vec<_>>();
                columns.extend(read.type_columns.iter().map(|(name, kind)| {
                    let raw = Sql::column(&alias, name);
                    sql!("TYPEOF(", raw, ")")
                        .typed(PhysicalType::Text)
                        .aliased(kind)
                }));
                if columns.is_empty() {
                    columns.push(Sql::from("1").aliased("__row"));
                }
                let mut select = Select::new(columns);
                select.from = Some(From::aliased(relation, &alias));
                ctes.push((name, select.query()));
            }
        }
        let replace = |source: &str| direct.get(source).cloned();
        ctes.extend(
            self.ctes
                .into_iter()
                .map(|(name, query)| (name, query.map_ctes(&replace))),
        );
        (ctes, output.map_ctes(&replace))
    }

    fn compile_plan(&mut self, id: Id, mut required: Option<BTreeSet<String>>) -> Result<Query> {
        if let Some(required) = &mut required {
            if required.remove(FACT) {
                return self.compile_facts(id, std::mem::take(required));
            }
        }
        let p = self.shared_plan(id)?;
        // A catalog read keeps its literal rows whole and identifies a row by
        // its record number; a table read selects only the requested columns
        // and identifies a row by its row key columns, which `required` need
        // not list (semantics §5.4).
        let read = p.identity.as_deref() == Some(crate::model::READ_IDENTITY);
        let required = match &p.plan {
            Plan::Values { .. } if read => None,
            _ => required,
        };
        let selected: Vec<_> = p
            .schema
            .iter()
            .filter(|c| required.as_ref().is_none_or(|v| v.contains(&c.name)))
            .cloned()
            .collect();
        let names: Vec<_> = selected.iter().map(|c| c.name.clone()).collect();
        let cache = (id, names.join("\0"));
        if let Some(sql) = self.plan_sql.get(&cache) {
            return Ok(sql.clone());
        }
        if !self.compiling.insert(cache.clone()) {
            return Err(format!(
                "cyclic SQL realization of {}",
                if p.name.is_empty() {
                    p.plan.name()
                } else {
                    &p.name
                }
            )
            .into());
        }
        let local = if matches!(p.plan, Plan::Result { .. }) {
            self.branch_local(&p, &selected, &[], false)?
        } else {
            None
        };
        let sql = {
            match &p.plan {
                Plan::Result { .. } if local.is_some() => local.unwrap(),
                Plan::Result { result_source } | Plan::Image { result_source } => {
                    let entries = selected
                        .iter()
                        .map(|c| {
                            Ok(Entry {
                                name: c.name.clone(),
                                expression: c.expression.ok_or("result field has no expression")?,
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let source = result_source.clone();
                    self.compile_entries(entries, source)?
                }
                Plan::Cross { left, right, .. } => {
                    let (left, right) = (*left, *right);
                    let expressions = selected
                        .iter()
                        .filter_map(|c| c.expression)
                        .collect::<Vec<_>>();
                    let lw = self.required(&expressions, left)?;
                    let rw = self.required(&expressions, right)?;
                    let ls = self.compile_plan(left, Some(lw))?;
                    let rs = self.compile_plan(right, Some(rw))?;
                    let l = self.alias(left, "l");
                    let r = self.alias(right, "r");
                    let mut renderer = Renderer {
                        context: HashMap::from([(left, l.clone()), (right, r.clone())]),
                        ..Renderer::default()
                    };
                    let mut columns = Vec::new();
                    for c in &selected {
                        columns.push(
                            sql!(self.render(
                                c.expression.ok_or("cross field has no expression")?,
                                &mut renderer
                            )?)
                            .aliased(&c.name),
                        );
                    }
                    if columns.is_empty() {
                        columns.push(Sql::from("1").aliased("__row"));
                    }
                    let mut select = Select::new(columns);
                    select.from = Some(From::aliased(self.cte(&ls, None), &l));
                    select
                        .joins
                        .push(JoinClause::Cross(From::aliased(self.cte(&rs, None), &r)));
                    select.joins.extend(self.joins(&renderer)?);
                    self.finish_select(select)?
                }
                Plan::Values { rows: values } => {
                    let mut rows = Vec::new();
                    for (index, row) in values.iter().enumerate() {
                        let mut columns = Vec::new();
                        for c in &selected {
                            if c.name == crate::model::READ_IDENTITY && c.physical.is_none() {
                                columns.push(
                                    Sql::product([
                                        physical_read_label(&p)?,
                                        literal(&crate::datum::Datum::Unsigned(
                                            (index + 1) as u64,
                                        ))?,
                                    ])
                                    .aliased(&c.name),
                                );
                                continue;
                            }
                            let value = row
                                .get(c.physical.as_deref().unwrap_or(&c.name))
                                .unwrap_or(&crate::datum::Datum::Null);
                            let value = catalog_value(c, value)?;
                            columns.push(value.aliased(&c.name));
                        }
                        if columns.is_empty() {
                            columns.push(Sql::from("1").aliased("__row"));
                        }
                        let mut row = Select::new(columns);
                        row.inline = true;
                        rows.push(row.query());
                    }
                    if rows.is_empty() {
                        let mut columns = Vec::new();
                        for c in &selected {
                            let physical = c
                                .physical_type
                                .map_or_else(|| PhysicalType::storage(c.kind), Ok)?;
                            columns.push(
                                sql!("CAST(NULL AS ", physical.name(), ")")
                                    .typed(physical)
                                    .aliased(&c.name),
                            );
                        }
                        if columns.is_empty() {
                            columns.push(Sql::from("1").aliased("__row"));
                        }
                        let mut row = Select::new(columns);
                        row.inline = true;
                        row.clauses.push(Clause::Where(vec!["FALSE".into()]));
                        rows.push(row.query());
                    }
                    Query::union(rows, true)
                }
                Plan::Table { table } => {
                    // Named by the physical table: parts of one table read
                    // it under one name.
                    let alias = if p.plan_reads_identity(&selected) {
                        label(&p.name)
                    } else {
                        table_alias(table)
                    };
                    // The row key alone identifies a row (semantics §5.4): no
                    // row number over the stored columns is synthesized.
                    let key = p
                        .row_key
                        .as_ref()
                        .ok_or("table read has no row key")?
                        .iter()
                        .map(|key| {
                            p.schema
                                .iter()
                                .find(|c| c.name == *key)
                                .ok_or("row key has no physical column")
                                .and_then(|column| {
                                    column
                                        .physical
                                        .as_ref()
                                        .ok_or("row key has no physical column")
                                })
                                .map(|physical| Sql::column(&alias, physical))
                        })
                        .collect::<std::result::Result<Vec<_>, _>>()?;
                    let mut columns = Vec::new();
                    for c in &selected {
                        if c.name == crate::model::READ_IDENTITY && c.physical.is_none() {
                            let mut identity = vec![physical_read_label(&p)?];
                            for name in p.row_key.iter().flatten() {
                                let column = p
                                    .schema
                                    .iter()
                                    .find(|column| &column.name == name)
                                    .ok_or("row key has no physical column")?;
                                identity.push(self.read_source_column(table, &alias, column)?);
                            }
                            columns.push(Sql::product(identity).aliased(&c.name));
                            continue;
                        }
                        columns.push(self.read_source_column(table, &alias, c)?.aliased(&c.name));
                    }
                    if columns.is_empty() {
                        columns.push(Sql::from("1").aliased("__row"));
                    }
                    // A row whose whole scalar key is null is not a fact; a
                    // tuple key with a null component still is one.
                    let mut select = Select::new(columns);
                    let read_columns = selected
                        .iter()
                        .filter_map(|column| column.physical.clone())
                        .chain(key.iter().filter_map(|column| {
                            column.as_column().map(|column| column.name.clone())
                        }));
                    select.from = Some(From::aliased(
                        self.physical_read(table, read_columns),
                        &alias,
                    ));

                    if let [key] = key.as_slice() {
                        select
                            .clauses
                            .push(Clause::Where(vec![sql!(key, " IS NOT NULL")]));
                    }
                    select.query()
                }
                Plan::Project {
                    input,
                    conditions: predicates,
                } => {
                    let input = *input;
                    let expressions = selected
                        .iter()
                        .filter_map(|c| c.expression)
                        .collect::<Vec<_>>();
                    let mut wanted = self.required(&expressions, input)?;
                    wanted.extend(self.required(predicates, input)?);
                    let sql = self.compile_plan(input, Some(wanted))?;
                    let alias = self.alias(input, "p");
                    let mut renderer = Renderer::at(input, alias.clone());
                    let mut columns = Vec::new();
                    for c in &selected {
                        columns.push(
                            sql!(self.render(
                                c.expression.ok_or("project field has no expression")?,
                                &mut renderer
                            )?)
                            .aliased(&c.name),
                        );
                    }
                    if columns.is_empty() {
                        columns.push(Sql::from("1").aliased("__row"));
                    }
                    let mut conditions = Vec::new();
                    let mut windows = Vec::new();
                    for condition in predicates {
                        if self.expression_properties(*condition)? & Self::WINDOW != 0 {
                            windows.push(*condition)
                        } else {
                            conditions.push(*condition)
                        }
                    }
                    let mut tail = Vec::new();
                    if !conditions.is_empty() {
                        tail.push(Clause::Where(
                            self.render_predicates(&conditions, &mut renderer)?,
                        ));
                    }
                    if !windows.is_empty() {
                        tail.push(Clause::Qualify(
                            self.render_predicates(&windows, &mut renderer)?,
                        ));
                    }
                    self.select(columns, sql, &alias, &renderer, tail)?
                }
                Plan::Union { branches } => {
                    self.compile_fact_union(p.id, branches, &selected, false)?
                }
            }
        };
        self.compiling.remove(&cache);
        self.plan_sql.insert(cache, sql.clone());
        let name = match &p.plan {
            Plan::Table { table } if !p.plan_reads_identity(&selected) => table_alias(table),
            _ if p.name.is_empty() => p.plan.name().into(),
            _ => p.name.clone(),
        };
        self.sql_names.insert(sql.clone(), name);
        Ok(sql)
    }
    fn group_key(&self, id: Id) -> Result<Option<Id>> {
        match self.expr(id)?.kind {
            ExpressionKind::Aggregate { group_key, .. } | ExpressionKind::Group { group_key } => {
                Ok(group_key)
            }
            _ => Err("expected a grouped expression".into()),
        }
    }
    /// Visit the scalar expressions of one stage. Aggregate operands belong
    /// to the input stage and are visited separately.
    fn stage_nodes(&mut self, roots: impl IntoIterator<Item = Id>) -> Result<Vec<Id>> {
        let mut pending = roots.into_iter().collect::<Vec<_>>();
        pending.reverse();
        let mut visited = HashSet::new();
        let mut nodes = Vec::new();
        while let Some(id) = pending.pop() {
            if !visited.insert(self.key(id)?) {
                continue;
            }
            nodes.push(id);
            if !matches!(self.expr(id)?.kind, ExpressionKind::Aggregate { .. }) {
                pending.extend(self.children(id)?.into_iter().rev());
            }
        }
        Ok(nodes)
    }

    fn aggregates(&mut self, roots: impl IntoIterator<Item = Id>) -> Result<Vec<Id>> {
        let mut aggregates = Vec::new();
        for node in self.stage_nodes(roots)? {
            if matches!(self.expr(node)?.kind, ExpressionKind::Aggregate { .. }) {
                aggregates.push(node);
            }
        }
        Ok(aggregates)
    }

    fn aggregate_inputs(
        &mut self,
        aggregates: &[Id],
        result_population: Option<&Source>,
    ) -> Result<(Vec<Id>, Option<Source>)> {
        let mut inputs = Vec::new();
        let mut population = result_population
            .and_then(Source::grouping)
            .and_then(|group| match group {
                Source::Group { input, .. } if input.grouping().is_some() => {
                    inputs.extend(input.dimension_filter());
                    Some(input.as_ref().clone())
                }
                _ => None,
            });
        for id in aggregates {
            if let ExpressionKind::Aggregate {
                metric,
                group_key,
                metric_source,
                ..
            } = self.expr(*id)?.kind
            {
                inputs.push(metric);
                inputs.extend(group_key);
                if let Some(source) = metric_source.as_deref() {
                    if source.grouping().is_some() {
                        inputs.extend(source.dimension_filter());
                        population = Some(source.clone());
                    }
                }
            }
        }
        let candidates = self.aggregates(inputs)?;
        let mut ancestors = HashSet::new();
        for id in &candidates {
            let mut children = self.children(*id)?;
            if let ExpressionKind::Aggregate {
                metric_source: Some(source),
                ..
            } = self.expr(*id)?.kind
            {
                if source.grouping().is_some() {
                    children.extend(source.dimension_filter());
                }
            }
            for child in children {
                let mut nodes = Vec::new();
                self.walk(child, &mut nodes)?;
                for node in nodes {
                    if matches!(self.expr(node)?.kind, ExpressionKind::Aggregate { .. }) {
                        ancestors.insert(self.key(node)?);
                    }
                }
            }
        }
        // A filtered input can mention measures from an earlier grain. Those
        // belong to that grain even when the enclosing predicate refers to them.
        let mut aggregates = Vec::new();
        for candidate in candidates {
            if !ancestors.contains(&self.key(candidate)?) {
                aggregates.push(candidate);
            }
        }
        if let Some(group) = population.as_ref().and_then(Source::grouping) {
            // The population is grouped even when the measure is a literal
            // (for example, counting facts of a previously grouped relation).
            let id = self.graph.expressions.add(Expression {
                meta: crate::formula::Metadata {
                    dimension_filter: group.dimension_filter(),
                    ..Default::default()
                },
                kind: ExpressionKind::Group {
                    group_key: group.group_key(),
                },
            })?;
            aggregates.push(id);
        }
        Ok((aggregates, population))
    }
    fn dimensions(&mut self, aggregates: &[Id]) -> Result<Vec<Id>> {
        let mut values = Vec::new();
        for id in aggregates {
            values.extend(self.group_key(*id)?);
        }
        self.unique(values)
    }
    fn grouping_terms(&mut self, id: Id, renderer: &mut Renderer) -> Result<Vec<Sql>> {
        // The carrier remains available for projections, including compound
        // keys. Only the exact key determines whether equal carriers coalesce.
        let key = self.fact_key(id)?.unwrap_or(id);
        let mut values = Vec::new();
        for value in [id, key] {
            if !renderer.overrides.contains_key(&self.key(value)?) {
                if let Some(leaves) = self.tuple_leaves(value)? {
                    let mut found = false;
                    for (_, leaf) in leaves {
                        if matches!(
                            self.expr(leaf)?.kind,
                            ExpressionKind::Literal { .. }
                                | ExpressionKind::Null {}
                                | ExpressionKind::Unit {}
                        ) {
                            continue;
                        }
                        found = true;
                        let rendered = self.render(leaf, renderer)?;
                        if !values.contains(&rendered) {
                            values.push(rendered);
                        }
                    }
                    if found {
                        continue;
                    }
                }
            }
            let rendered = self.render(value, renderer)?;
            if !values.contains(&rendered) {
                values.push(rendered);
            }
        }
        Ok(values)
    }
    fn tail(
        &mut self,
        dimensions: &[Id],
        r: &mut Renderer,
        aggregates: &[Id],
    ) -> Result<Vec<Clause>> {
        let mut tail = Vec::new();
        let mut predicates = Vec::new();
        let mut having = Vec::new();
        let mut seen = HashSet::new();
        for id in aggregates {
            let expr = self.expr(*id)?;
            let Some(predicate) = expr.meta().dimension_filter else {
                continue;
            };
            for (key, predicate) in self.filter_terms(predicate)? {
                if !r.input_filters.contains(&key) && seen.insert(key) {
                    let mut aggregate = false;
                    for id in self.aggregates([predicate])? {
                        if !r.overrides.contains_key(&self.key(id)?) {
                            aggregate = true;
                        }
                    }
                    if aggregate {
                        having.push(predicate);
                    } else {
                        predicates.push(predicate);
                    }
                }
            }
        }
        if !predicates.is_empty() {
            tail.push(Clause::Where(self.render_predicates(&predicates, r)?));
        }
        if !dimensions.is_empty() {
            let mut groups = Vec::new();
            for id in dimensions {
                groups.extend(self.grouping_terms(*id, r)?);
            }
            tail.push(Clause::Group(groups));
        }
        if !having.is_empty() {
            tail.push(Clause::Having(self.render_predicates(&having, r)?));
        }
        Ok(tail)
    }

    fn filter_terms(&mut self, filter: Id) -> Result<Vec<(usize, Id)>> {
        let mut pending = vec![filter];
        let mut terms = Vec::new();
        while let Some(predicate) = pending.pop() {
            match self.expr(predicate)?.kind {
                ExpressionKind::Boolean {
                    operator: crate::formula::Operator::And,
                    left,
                    right,
                } => pending.extend([right, left]),
                _ => terms.push((self.key(predicate)?, predicate)),
            }
        }
        Ok(terms)
    }
    fn grouped_projections(
        &mut self,
        entries: &[Entry],
        mut dimensions: Vec<Id>,
    ) -> Result<Vec<Id>> {
        if dimensions.is_empty() {
            return Ok(dimensions);
        }
        let mut keys = HashSet::new();
        for dimension in &dimensions {
            keys.insert(self.key(*dimension)?);
        }
        let mut visited = HashSet::new();
        let mut added = HashSet::new();
        let mut pending = entries
            .iter()
            .rev()
            .map(|entry| entry.expression)
            .collect::<Vec<_>>();
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            match self.expr(id)? {
                Expression {
                    kind: ExpressionKind::Aggregate { .. },
                    ..
                } => (),
                Expression {
                    kind: ExpressionKind::MetricRelation { parent, .. },
                    ..
                }
                | Expression {
                    kind: ExpressionKind::Property { parent, .. },
                    ..
                } if keys.contains(&self.grouped_parent_key(parent)?) => {
                    // A single-valued lookup from an existing group key is
                    // constant within the group. Snowflake still requires
                    // its projected column in the grouping clause.
                    let key = self.key(id)?;
                    if !keys.contains(&key) && added.insert(key) {
                        dimensions.push(id);
                    }
                }
                _ => pending.extend(self.children(id)?.into_iter().rev()),
            }
        }
        Ok(dimensions)
    }

    fn grouped_parent_key(&mut self, parent: Id) -> Result<usize> {
        // A lookup by the exact identity of a group key is still constant
        // within that group, which already groups by its typed identity.
        let carrier = match self.expr(parent)?.kind {
            ExpressionKind::ExactKey { value } => value,
            _ => parent,
        };
        self.key(carrier)
    }
    fn aggregate_branches(&mut self, aggregates: &[Id]) -> Result<Vec<Vec<Id>>> {
        let mut indexes = HashMap::new();
        let mut branches: Vec<Vec<Id>> = Vec::new();
        for id in aggregates {
            let expr = self.expr(*id)?;
            let ExpressionKind::Aggregate {
                metric_source,
                group_key,
                ..
            } = expr.kind
            else {
                continue;
            };
            let group_key = group_key.map(|id| self.key(id)).transpose()?;
            let mut filters = BTreeSet::new();
            if let Some(predicate) = expr.meta.dimension_filter {
                filters.extend(
                    self.filter_terms(predicate)?
                        .into_iter()
                        .map(|(key, _)| key),
                );
            }
            let key = AggregateStageKey {
                input: metric_source,
                group_key,
                filters,
            };
            let index = *indexes.entry(key).or_insert_with(|| {
                branches.push(Vec::new());
                branches.len() - 1
            });
            branches[index].push(*id);
        }
        Ok(branches)
    }

    fn group_identity(&mut self, dimensions: &[Id]) -> Result<Vec<(usize, Option<usize>)>> {
        dimensions
            .iter()
            .map(|&id| {
                let fact = self.fact_key(id)?.map(|key| self.key(key)).transpose()?;
                Ok((self.key(id)?, fact))
            })
            .collect()
    }

    fn join_aggregate_branches(
        &mut self,
        entries: Vec<Entry>,
        plan: Id,
        branches: Vec<Vec<Id>>,
        population: Option<&Source>,
    ) -> Result<Query> {
        let dimensions = self.dimensions(&branches[0])?;
        let shared_keys = self.group_identity(&dimensions)?;
        for branch in &branches[1..] {
            let keys = self.dimensions(branch)?;
            if self.group_identity(&keys)? != shared_keys {
                return Err("aggregate branches have no common result keys".into());
            }
        }
        let mut renderer = Renderer::default();
        let mut from = None;
        let mut joins = Vec::new();
        let mut keys = Vec::new();
        if !dimensions.is_empty() {
            let population = population.ok_or_else(|| {
                crate::CoreError::Internal("aggregate branches lack a result population".into())
            })?;
            let group = population.grouping().ok_or_else(|| {
                crate::CoreError::Internal(
                    "aggregate branches lack a grouped result population".into(),
                )
            })?;
            if self.group_identity(group.dimensions())? != shared_keys {
                return Err("aggregate branches have no proven common group identity".into());
            }
            let rows_alias = "__aggregate_rows";
            let mut projections = Vec::new();
            for (index, id) in dimensions.iter().enumerate() {
                let name = format!("__branch_dimension_{}", index + 1);
                renderer
                    .overrides
                    .insert(self.key(*id)?, Sql::column(rows_alias, &name));
                projections.push(Entry {
                    name: name.clone(),
                    expression: *id,
                });
                if let Some(exact) = self.fact_key(*id)? {
                    let name = format!("__branch_identity_{}", index + 1);
                    renderer
                        .overrides
                        .insert(self.key(exact)?, Sql::column(rows_alias, &name));
                    projections.push(Entry {
                        name: name.clone(),
                        expression: exact,
                    });
                    keys.push(Entry {
                        name,
                        expression: exact,
                    });
                } else {
                    keys.push(Entry {
                        name,
                        expression: *id,
                    });
                }
            }
            let rows = self.compile_entries(projections, population.clone())?;
            from = Some(From::aliased(
                self.cte(&rows, Some("aggregate_rows")),
                rows_alias,
            ));
        }
        for (index, branch) in branches.into_iter().enumerate() {
            let branch_alias = format!("__aggregate_branch_{}", index + 1);
            let mut values = keys.clone();
            for (position, id) in branch.iter().enumerate() {
                let name = format!("__branch_value_{}", position + 1);
                renderer
                    .overrides
                    .insert(self.key(*id)?, Sql::column(&branch_alias, &name));
                values.push(Entry {
                    name,
                    expression: *id,
                });
            }
            let branch_plan = match self.expr(branch[0])?.kind {
                ExpressionKind::Aggregate {
                    metric_source: Some(source),
                    ..
                } => self.source_plan(&source).unwrap_or(plan),
                _ => plan,
            };
            let sql = self.aggregate_stages(values, branch_plan, branch, None)?;
            let cte = self.cte(&sql, Some("aggregate_branch"));
            if from.is_none() {
                from = Some(From::aliased(cte, &branch_alias));
            } else if keys.is_empty() {
                // An ungrouped aggregate emits exactly one row, even on empty input.
                joins.push(JoinClause::Cross(From::aliased(cte, &branch_alias)));
            } else {
                let columns = keys
                    .iter()
                    .map(|key| JoinKey {
                        probe: Sql::column("__aggregate_rows", &key.name),
                        column: key.name.clone(),
                        null_safe: false,
                    })
                    .collect();
                joins.push(JoinClause::keys(cte, &branch_alias, columns));
            }
        }
        let columns = self.aggregate_columns(&entries, &mut renderer)?;
        let mut select = Select::new(columns);
        select.from = from;
        joins.extend(self.joins(&renderer)?);
        select.joins = joins;
        self.finish_select(select)
    }

    fn aggregate_stages(
        &mut self,
        entries: Vec<Entry>,
        plan: Id,
        aggregates: Vec<Id>,
        population: Option<&Source>,
    ) -> Result<Query> {
        let branches = self.aggregate_branches(&aggregates)?;
        if branches.len() > 1 {
            return self.join_aggregate_branches(entries, plan, branches, population);
        }
        let dimensions = self.dimensions(&aggregates)?;
        for node in self.stage_nodes(entries.iter().map(|entry| entry.expression))? {
            if matches!(self.expr(node)?.kind, ExpressionKind::Window { .. })
                && !self.aggregates(self.children(node)?)?.is_empty()
            {
                let (input, mut renderer) =
                    self.aggregate_input_stage(plan, aggregates, population)?;
                let columns = self.aggregate_columns(&entries, &mut renderer)?;
                return self.select(columns, input, "__aggregate_input", &renderer, Vec::new());
            }
        }
        let (dependencies, input_population) = self.aggregate_inputs(&aggregates, population)?;
        let (input, alias, mut renderer) = if dependencies.is_empty() {
            let mut expressions = entries
                .iter()
                .map(|entry| entry.expression)
                .collect::<Vec<_>>();
            expressions.extend(&dimensions);
            let mut filters = Vec::new();
            let mut seen_filters = HashSet::new();
            for aggregate in &aggregates {
                if let Some(predicate) = self.expr(*aggregate)?.meta.dimension_filter {
                    expressions.push(predicate);
                    for (key, term) in self.filter_terms(predicate)? {
                        if seen_filters.insert(key)
                            && !self.contains(term, |kind| {
                                matches!(
                                    kind,
                                    ExpressionKind::Aggregate { .. }
                                        | ExpressionKind::Window { .. }
                                        | ExpressionKind::Top { .. }
                                        | ExpressionKind::TopKey { .. }
                                )
                            })?
                        {
                            filters.push(term);
                        }
                    }
                }
            }
            let wanted = self.required(&expressions, plan)?;
            let alias = self.alias(plan, "q");
            if let Some((input, renderer)) =
                self.branch_row_stage(plan, &expressions, &wanted, &alias, &filters)?
            {
                (input, alias, renderer)
            } else {
                let input = self.compile_plan(plan, Some(wanted))?;
                let renderer = Renderer::at(plan, alias.clone());
                (input, alias, renderer)
            }
        } else {
            let (input, renderer) =
                self.aggregate_input_stage(plan, dependencies, input_population.as_ref())?;
            (input, "__aggregate_input".into(), renderer)
        };
        let columns = self.aggregate_columns(&entries, &mut renderer)?;
        let dimensions = self.grouped_projections(&entries, dimensions)?;
        let tail = self.tail(&dimensions, &mut renderer, &aggregates)?;
        self.select(columns, input, &alias, &renderer, tail)
    }

    fn aggregate_columns(
        &mut self,
        entries: &[Entry],
        renderer: &mut Renderer,
    ) -> Result<Vec<Sql>> {
        let mut columns = Vec::new();
        for entry in entries {
            columns.push(
                self.render(entry.expression, renderer)?
                    .aliased(&entry.name),
            );
        }
        if columns.is_empty() {
            columns.push(Sql::from("1").aliased("__row"));
        }
        Ok(columns)
    }

    fn aggregate_input_stage(
        &mut self,
        plan: Id,
        aggregates: Vec<Id>,
        population: Option<&Source>,
    ) -> Result<(Query, Renderer)> {
        let mut entries = Vec::new();
        let mut renderer = Renderer::default();
        let dimensions = self.dimensions(&aggregates)?;
        for (index, id) in dimensions.into_iter().enumerate() {
            let name = format!("__dim_{}", index + 1);
            entries.push(Entry {
                name: name.clone(),
                expression: id,
            });
            let key = self.key(id)?;
            renderer
                .overrides
                .insert(key, Sql::column("__aggregate_input", &name));
            if let Some(exact) = self.fact_key(id)? {
                let name = format!("__dim_key_{}", index + 1);
                entries.push(Entry {
                    name: name.clone(),
                    expression: exact,
                });
                renderer
                    .overrides
                    .insert(self.key(exact)?, Sql::column("__aggregate_input", &name));
            }
        }
        for (index, id) in aggregates.iter().enumerate() {
            if matches!(self.expr(*id)?.kind, ExpressionKind::Aggregate { .. }) {
                let name = format!("__agg_{}", index + 1);
                entries.push(Entry {
                    name: name.clone(),
                    expression: *id,
                });
                renderer
                    .overrides
                    .insert(self.key(*id)?, Sql::column("__aggregate_input", &name));
            }
            if let Some(filter) = self.expr(*id)?.meta.dimension_filter {
                renderer
                    .input_filters
                    .extend(self.filter_terms(filter)?.into_iter().map(|(key, _)| key));
            }
        }
        let input = self.aggregate_stages(entries, plan, aggregates, population)?;
        Ok((input, renderer))
    }
    fn compile_entries(&mut self, entries: Vec<Entry>, source: Source) -> Result<Query> {
        if let Some(sql) = self.pushed_filter(&entries, &source)? {
            return Ok(sql);
        }
        let plan = self
            .source_plan(&source)
            .ok_or("SQL query requires at least one physical or constructed source")?;
        let mut outer = self.aggregates(entries.iter().map(|entry| entry.expression))?;
        let group = source.grouping();
        if source.dimension_filter().is_some() || (outer.is_empty() && group.is_some()) {
            let group_key = group.map_or_else(|| source.group_key(), Source::group_key);
            let id = self.graph.expressions.add(Expression {
                meta: crate::formula::Metadata {
                    dimension_filter: source.dimension_filter(),
                    ..Default::default()
                },
                kind: ExpressionKind::Group { group_key },
            })?;
            outer.push(id);
        }
        self.aggregate_stages(entries, plan, outer, Some(&source))
    }
    fn parameters(&mut self) -> Result<Vec<Parameter>> {
        let mut collector = Parameters {
            ordered: Vec::new(),
            by_name: HashMap::new(),
            visited: HashSet::new(),
        };
        let entries = self.graph.entries.clone();
        let mut expressions = Vec::new();
        for entry in entries {
            expressions.push(entry.expression);
            self.parameter_expression(entry.expression, &mut collector)?;
        }
        let source = self.graph.source.clone();
        self.parameter_source(&source, expressions, &mut collector)?;
        Ok(collector.ordered)
    }

    fn parameter_source(
        &mut self,
        source: &Source,
        mut expressions: Vec<Id>,
        c: &mut Parameters,
    ) -> Result<()> {
        let dimensions = source.grouping().map_or(&[][..], Source::dimensions);
        for expression in dimensions.iter().copied().chain(source.dimension_filter()) {
            self.parameter_expression(expression, c)?;
            expressions.push(expression);
        }
        if let Some(plan) = self.source_plan(source) {
            let required = self.required(&expressions, plan)?;
            self.parameter_plan(plan, Some(required), c)?;
        }
        Ok(())
    }

    fn parameter_expression(&mut self, id: Id, c: &mut Parameters) -> Result<()> {
        let mut nodes = Vec::new();
        self.walk(id, &mut nodes)?;
        for id in nodes {
            let e = self.expr(id)?;
            match &e.kind {
                ExpressionKind::Parameter { name } => {
                    c.add(name, name, &e.meta, ParameterRole::Value)?
                }
                ExpressionKind::Aggregate { .. } => {
                    if let Some(predicate) = e.meta.dimension_filter {
                        self.parameter_expression(predicate, c)?;
                    }
                }
                ExpressionKind::RangeContains { parameter, .. } => {
                    let Expression {
                        meta,
                        kind: ExpressionKind::Parameter { name },
                    } = self.expr(*parameter)?
                    else {
                        return Err("range parameter must be a parameter expression".into());
                    };
                    c.add(
                        &format!("{name}_from"),
                        &name,
                        &meta,
                        ParameterRole::RangeStart,
                    )?;
                    c.add(&format!("{name}_to"), &name, &meta, ParameterRole::RangeEnd)?;
                }
                ExpressionKind::In { candidates, .. } => {
                    if let [candidate] = candidates.as_slice() {
                        if let Expression {
                            meta,
                            kind: ExpressionKind::Parameter { name },
                        } = self.expr(*candidate)?
                        {
                            c.add(&name, &name, &meta, ParameterRole::Set)?;
                        }
                    }
                }
                ExpressionKind::InQuery {
                    candidate,
                    candidate_source,
                    ..
                } => {
                    self.parameter_expression(*candidate, c)?;
                    self.parameter_source(candidate_source, vec![*candidate], c)?;
                }
                ExpressionKind::MetricRelation {
                    key,
                    value,
                    value_source,
                    ..
                } => {
                    self.parameter_expression(*key, c)?;
                    self.parameter_expression(*value, c)?;
                    self.parameter_source(value_source, vec![*key, *value], c)?;
                }
                ExpressionKind::Top {
                    value,
                    by,
                    input_source,
                    ..
                } => {
                    if let Some(plan) = input_source.as_ref().and_then(|source| source.plan()) {
                        let wanted = self.required(&[*value, *by], plan)?;
                        self.parameter_plan(plan, Some(wanted), c)?;
                    }
                }
                ExpressionKind::Property { parent, name } => {
                    let local = match self.expr(*parent)?.kind {
                        ExpressionKind::Field { plan, .. } => {
                            self.local_property(id, plan)?.is_some()
                        }
                        _ => false,
                    };
                    if let Some(target) = e.meta.target_plan.filter(|_| !local) {
                        let plan = self.plan(target)?;
                        let mut names = BTreeSet::from([name.clone()]);
                        names.extend(plan.identity);
                        self.parameter_plan(plan.id, Some(names), c)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn parameter_plan(
        &mut self,
        id: Id,
        mut required: Option<BTreeSet<String>>,
        c: &mut Parameters,
    ) -> Result<()> {
        let p = self.plan(id)?;
        if let (Some(wanted), Some(fact)) = (&mut required, self.fact_dependencies.get(&id)) {
            wanted.extend(fact.iter().cloned());
        }
        let selected = p
            .schema
            .iter()
            .filter(|v| required.as_ref().is_none_or(|r| r.contains(&v.name)))
            .cloned()
            .collect::<Vec<_>>();
        let names = selected.iter().map(|v| v.name.clone()).collect::<Vec<_>>();
        if !c.visited.insert((id, names.join("\0"))) {
            return Ok(());
        }
        let mut expressions = Vec::new();
        for column in selected {
            if let Some(expr) = column.expression {
                expressions.push(expr);
                self.parameter_expression(expr, c)?;
            }
        }
        match p.plan {
            Plan::Result { result_source } | Plan::Image { result_source } => {
                self.parameter_source(&result_source, expressions, c)?;
            }
            Plan::Project { input, conditions } => {
                for condition in conditions {
                    expressions.push(condition);
                    self.parameter_expression(condition, c)?;
                }
                let wanted = self.required(&expressions, input)?;
                self.parameter_plan(input, Some(wanted), c)?;
            }
            Plan::Cross { left, right, .. } => {
                for input in [left, right] {
                    let wanted = self.required(&expressions, input)?;
                    self.parameter_plan(input, Some(wanted), c)?;
                }
            }
            Plan::Union { branches } => {
                for branch in branches {
                    self.parameter_plan(branch, Some(names.iter().cloned().collect()), c)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
struct Parameters {
    ordered: Vec<Parameter>,
    by_name: HashMap<String, usize>,
    visited: HashSet<(Id, String)>,
}
impl Parameters {
    fn add(
        &mut self,
        name: &str,
        parameter: &str,
        meta: &crate::formula::Metadata,
        role: ParameterRole,
    ) -> Result<()> {
        let item = Parameter {
            name: name.into(),
            binding: format!(":{name}"),
            value_type: meta.value_type.as_ref().map(ToString::to_string),
            role,
            parameter: parameter.into(),
            description: meta.description.clone(),
            encoding: (role == ParameterRole::Set).then_some(ParameterEncoding::JsonArray),
        };
        if let Some(index) = self.by_name.get(name) {
            let previous = &self.ordered[*index];
            if previous.value_type != item.value_type
                || previous.description != item.description
                || previous.role != item.role
            {
                return Err(format!("parameter {name} has conflicting declarations").into());
            }
            return Ok(());
        }
        self.by_name.insert(name.into(), self.ordered.len());
        self.ordered.push(item);
        Ok(())
    }
}
