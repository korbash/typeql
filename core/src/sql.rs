//! SQL lowering over a closed graph, with plan IDs for sources and semantic targets.
use crate::formula::{Aggregate, ExpressionKind, Operator, Window};
use crate::model::{FactDomain, StorageKind};
use crate::operations::{ScalarCall, SqlSyntax};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod branches;
mod facts;
use facts::{has_fact_domain, KeyShape, FACT, KEY};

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
fn literal(value: &crate::datum::Datum) -> Result<String> {
    use crate::datum::Datum;
    Ok(match value {
        Datum::Null => "NULL".into(),
        Datum::Boolean(v) => if *v { "TRUE" } else { "FALSE" }.into(),
        Datum::Integer(v) => v.to_string(),
        Datum::Unsigned(v) => v.to_string(),
        Datum::Number(v) if v.is_finite() => format!("{v:?}"),
        Datum::String(v) => format!("'{}'", v.replace('\\', "\\\\").replace('\'', "''")),
        _ => return Err("unsupported SQL literal type".into()),
    })
}
fn sql_type(kind: StorageKind) -> Result<&'static str> {
    use StorageKind::*;
    match kind {
        String | Null => Ok("VARCHAR"),
        Number => Ok("NUMBER"),
        Boolean => Ok("BOOLEAN"),
        Date => Ok("DATE"),
        DateTime => Ok("TIMESTAMP_TZ"),
        Time => Ok("TIME"),
        Any => Ok("VARIANT"),
        _ => Err(format!("no SQL type for {kind}").into()),
    }
}

fn decimal_double(value: &str) -> String {
    // Snowflake's positional format can round small DOUBLEs to zero and can
    // switch to scientific notation for large ones. TME is its text-minimal
    // scientific format. Move the decimal point without rounding its digits.
    let value = format!("TO_DOUBLE({value})");
    let scientific = format!("TO_CHAR({value}, 'TME')");
    let mantissa = format!("SPLIT_PART({scientific}, 'E', 1)");
    let digits = format!("REPLACE(LTRIM({mantissa}, '-'), '.', '')");
    let point = format!("(1 + CAST(SPLIT_PART({scientific}, 'E', 2) AS INTEGER))");
    let sign = format!("CASE WHEN {value} < 0 THEN '-' ELSE '' END");
    format!(
        "CASE {value} WHEN TO_DOUBLE('NaN') THEN 'NaN' WHEN TO_DOUBLE('inf') THEN 'inf' WHEN TO_DOUBLE('-inf') THEN '-inf' ELSE ({sign} || {}) END",
        place_decimal_point(&digits, &point)
    )
}

fn decimal_fixed(value: &str) -> String {
    // Snowflake keeps the scale of NUMBER when converting to VARCHAR, e.g.
    // 42.00::NUMBER(10,2) displays as 42.00 and AVG may display 1.500000.
    // Strip the fractional padding while preserving integers such as 420.
    let text = format!("TO_VARCHAR({value})");
    format!("CASE WHEN {text} LIKE '%.%' THEN RTRIM(RTRIM({text}, '0'), '.') ELSE {text} END")
}

fn decimal_variant(value: &str) -> String {
    // VARIANT can serialize a fixed-point value with an exponent. Casting the
    // whole value to NUMBER would apply one fixed scale and could round it.
    // Only the integer coefficient is converted to NUMBER(38,0), while the
    // original scale is retained separately in the decimal-point position.
    let scientific = format!("UPPER(TO_VARCHAR({value}))");
    let mantissa = format!("SPLIT_PART({scientific}, 'E', 1)");
    let unsigned = format!("LTRIM({mantissa}, '-')");
    let original = format!("REPLACE({unsigned}, '.', '')");
    let coefficient = format!("TO_VARCHAR(TO_NUMBER({original}, 38, 0))");
    let digits = format!("RTRIM({coefficient}, '0')");
    let point = format!(
        "(LENGTH(SPLIT_PART({unsigned}, '.', 1)) + CAST(SPLIT_PART({scientific}, 'E', 2) AS INTEGER) - LENGTH({original}) + LENGTH({coefficient}))"
    );
    let sign = format!("CASE WHEN {mantissa} LIKE '-%' THEN '-' ELSE '' END");
    let scientific = format!(
        "CASE WHEN {digits} = '' THEN '0' ELSE ({sign} || {}) END",
        place_decimal_point(&digits, &point)
    );
    format!(
        "CASE WHEN UPPER(TO_VARCHAR({value})) LIKE '%E%' THEN {scientific} ELSE {} END",
        decimal_fixed(value)
    )
}

fn place_decimal_point(digits: &str, point: &str) -> String {
    format!(
        "CASE WHEN {point} <= 0 THEN '0.' || REPEAT('0', -{point}) || {digits} WHEN {point} >= LENGTH({digits}) THEN {digits} || REPEAT('0', {point} - LENGTH({digits})) ELSE SUBSTR({digits}, 1, {point}) || '.' || SUBSTR({digits}, {point} + 1) END"
    )
}

fn display_date(value: &str) -> String {
    // Snowflake can convert a TIMESTAMP to DATE after it is extracted from
    // VARIANT. Converting a VARIANT that contains a TIMESTAMP directly fails.
    let variant = format!("TO_VARIANT({value})");
    format!(
        "CASE WHEN TYPEOF({variant}) IN ('TIMESTAMP_NTZ', 'TIMESTAMP_LTZ', 'TIMESTAMP_TZ') THEN CAST(TO_TIMESTAMP_TZ({variant}) AS DATE) ELSE CAST({value} AS DATE) END"
    )
}

fn display_text(value: &str, kind: StorageKind) -> Result<String> {
    Ok(match kind {
        StorageKind::String => format!("TO_VARCHAR({value})"),
        StorageKind::Number => format!(
            "CASE TYPEOF(TO_VARIANT({value})) WHEN 'DOUBLE' THEN {} WHEN 'DECIMAL' THEN {} ELSE {} END",
            decimal_double(value),
            decimal_variant(value),
            decimal_fixed(value)
        ),
        StorageKind::Boolean => format!("CASE WHEN {value} IS NULL THEN NULL WHEN CAST({value} AS BOOLEAN) THEN 'true' ELSE 'false' END"),
        StorageKind::Date => format!("TO_CHAR({}, 'YYYY-MM-DD')", display_date(value)),
        StorageKind::DateTime => {
            format!(r#"TO_CHAR(CONVERT_TIMEZONE('UTC', CAST({value} AS TIMESTAMP_TZ)), 'YYYY-MM-DD"T"HH24:MI:SS.FF9TZH:TZM')"#)
        }
        StorageKind::Time => format!("TO_CHAR(CAST({value} AS TIME), 'HH24:MI:SS.FF9')"),
        _ => return Err(format!("no canonical display text for {kind}").into()),
    })
}

fn scalar_display_text(value: &str, kinds: &[StorageKind]) -> Result<String> {
    let mut sql = format!("CASE TYPEOF(TO_VARIANT({value}))");
    for (kind, sql_type) in [
        (StorageKind::Boolean, "BOOLEAN"),
        (StorageKind::Date, "DATE"),
        (StorageKind::Time, "TIME"),
    ] {
        if kinds.contains(&kind) {
            sql.push_str(&format!(
                " WHEN '{sql_type}' THEN {}",
                display_text(value, kind)?
            ));
        }
    }
    // A Day can be represented physically as a timestamp. The possible
    // static result types tell us whether that carrier represents a date.
    let timestamp = if kinds.contains(&StorageKind::DateTime) {
        Some(StorageKind::DateTime)
    } else if kinds.contains(&StorageKind::Date) {
        Some(StorageKind::Date)
    } else {
        None
    };
    if let Some(kind) = timestamp {
        let text = display_text(value, kind)?;
        for storage in ["TIMESTAMP_NTZ", "TIMESTAMP_LTZ", "TIMESTAMP_TZ"] {
            sql.push_str(&format!(" WHEN '{storage}' THEN {text}"));
        }
    }
    if kinds.contains(&StorageKind::Number) {
        sql.push_str(&format!(
            " WHEN 'DOUBLE' THEN {} WHEN 'DECIMAL' THEN {} WHEN 'INTEGER' THEN {}",
            decimal_double(value),
            decimal_variant(value),
            decimal_fixed(value),
        ));
    }
    sql.push_str(&format!(" ELSE TO_VARCHAR({value}) END"));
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

fn variant_carrier(kind: Option<StorageKind>, value: String) -> String {
    if kind == Some(StorageKind::Any) {
        format!("TO_VARIANT({value})")
    } else {
        value
    }
}

#[derive(Default)]
struct Renderer {
    context: HashMap<Id, String>,
    joins: Vec<Join>,
    join_by_key: HashMap<String, String>,
    semantic: HashMap<String, usize>,
    overrides: HashMap<usize, String>,
    input_filters: HashSet<usize>,
    guard: Option<String>,
}

#[derive(PartialEq, Eq, Hash)]
struct AggregateStageKey {
    input: Option<Box<Source>>,
    group_key: Option<usize>,
    filters: BTreeSet<usize>,
}
enum Join {
    Sql(String),
    Semantic {
        plan: Id,
        alias: String,
        parent: String,
        identity: String,
        fields: BTreeSet<String>,
    },
}
impl Renderer {
    fn guard_key(&self, key: String) -> String {
        match &self.guard {
            Some(guard) => format!("CASE WHEN {guard} THEN {key} END"),
            None => key,
        }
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
    plans: HashMap<Id, Relation>,
    keys: HashMap<Id, usize>,
    expressions_by_key: HashMap<Expression, usize>,
    key_visiting: HashSet<Id>,
    alias_index: usize,
    aliases: HashMap<(Id, String), String>,
    ctes: Vec<(String, String)>,
    cte_by_sql: HashMap<String, String>,
    sql_names: HashMap<String, String>,
    plan_sql: HashMap<(Id, String), String>,
    compiling: HashSet<(Id, String)>,
    fact_domains: HashMap<FactDomain, String>,
    fact_dependencies: HashMap<Id, BTreeSet<String>>,
    fact_shapes: HashMap<Id, Option<KeyShape>>,
    unit_plan: Option<Id>,
    /// Columns requested from each read and result population: one
    /// compilation collects them; the next selects their union, so a table
    /// is read once per query however many lookups and aggregates use it.
    requested: HashMap<String, BTreeSet<String>>,
    widened: HashMap<String, BTreeSet<String>>,
    /// Aggregate lookups of the input graph with one source, one key and one
    /// parent: the first compilation finds them, the next computes them in
    /// one GROUP BY joined once.
    original: Id,
    relation_groups: BTreeMap<String, Vec<Id>>,
    shared_relations: HashMap<Id, Vec<Id>>,
}
impl Compiler {
    fn new(graph: Graph) -> Self {
        let plans = graph.plans.iter().map(|p| (p.id, p.clone())).collect();
        Self {
            graph,
            plans,
            keys: HashMap::new(),
            expressions_by_key: HashMap::new(),
            key_visiting: HashSet::new(),
            alias_index: 0,
            aliases: HashMap::new(),
            ctes: Vec::new(),
            cte_by_sql: HashMap::new(),
            sql_names: HashMap::new(),
            plan_sql: HashMap::new(),
            compiling: HashSet::new(),
            fact_domains: HashMap::new(),
            fact_dependencies: HashMap::new(),
            fact_shapes: HashMap::new(),
            unit_plan: None,
            requested: HashMap::new(),
            widened: HashMap::new(),
            original: 0,
            relation_groups: BTreeMap::new(),
            shared_relations: HashMap::new(),
        }
    }
    fn source_plan(&mut self, source: &Source) -> Option<Id> {
        match source {
            Source::Plan { id, .. } => return Some(*id),
            Source::Group { input, .. } | Source::Filter { input, .. } => {
                return self.source_plan(input)
            }
            Source::Unit => {}
        }
        let plan = *self.unit_plan.get_or_insert_with(|| {
            let id = self.plans.keys().max().copied().unwrap_or(0) + 1;
            self.plans.insert(
                id,
                Relation {
                    id,
                    plan: Plan::Values {
                        rows: vec![BTreeMap::new()],
                    },
                    name: "Unit".into(),
                    schema: vec![],
                    identity: None,
                    fact_domain: None,
                    row_key: None,
                },
            );
            id
        });
        Some(plan)
    }
    fn expr(&self, id: Id) -> Result<Expression> {
        self.graph
            .expressions
            .get(id)
            .cloned()
            .ok_or_else(|| crate::CoreError::Invalid(format!("unknown expression {id}")))
    }
    fn plan(&self, id: Id) -> Result<Relation> {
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
        let e = self.expr(id)?;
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
                    if *id > 0 && !matches!(self.expr(*id)?.kind, ExpressionKind::Parameter { .. })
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
        fn visit(
            c: &Compiler,
            id: Id,
            out: &mut Vec<Id>,
            seen: &mut HashSet<Id>,
            active: &mut HashSet<Id>,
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
                visit(c, child, out, seen, active)?;
            }
            active.remove(&id);
            Ok(())
        }
        visit(self, id, out, &mut HashSet::new(), &mut HashSet::new())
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
            // A fact key is null exactly when its carrier is (`CASE WHEN
            // carrier IS NOT NULL THEN ARRAY_CONSTRUCT(...) END`).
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
    fn cte(&mut self, sql: &str, hint: Option<&str>) -> String {
        if let Some(v) = self.cte_by_sql.get(sql) {
            return quote(v);
        }
        let hint = hint
            .or_else(|| self.sql_names.get(sql).map(String::as_str))
            .unwrap_or("rows");
        let name = format!(
            "__typeql_{}_{}",
            self.ctes.len() + 1,
            label(hint).chars().take(64).collect::<String>()
        );
        self.ctes.push((name.clone(), sql.into()));
        self.cte_by_sql.insert(sql.into(), name.clone());
        quote(&name)
    }
    fn finish(&self, sql: String) -> String {
        if self.ctes.is_empty() {
            return sql;
        }
        format!(
            "WITH\n{}\n\n{sql}",
            self.ctes
                .iter()
                .map(|(name, sql)| format!("{} AS (\n{}\n)", quote(name), indent(sql)))
                .collect::<Vec<_>>()
                .join(",\n\n")
        )
    }
    fn origin(&mut self, id: Id, seen: &mut HashSet<usize>) -> Result<Id> {
        let ExpressionKind::Field { plan, name } = self.expr(id)?.kind else {
            return Ok(id);
        };
        if !seen.insert(self.key(id)?) {
            return Ok(id);
        }
        let plan = self.plan(plan)?;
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
        if self.plan(original)?.identity.as_deref() != Some(&identity)
            || meta.target_plan != Some(original)
        {
            return Ok(None);
        }
        for column in self.plan(plan)?.schema {
            if let Some(expr) = column.expression {
                let origin = self.origin(expr, &mut HashSet::new())?;
                if matches!(self.expr(origin)?.kind, ExpressionKind::Field { plan, name: field } if plan == original && field == name)
                {
                    return Ok(Some(column.name));
                }
            } else if plan == original && column.name == name {
                return Ok(Some(column.name));
            }
        }
        Ok(None)
    }
    /// Whether every use of `id` among `nodes` projects a component of its
    /// value: the typed fact key next to a fact-valued column is then unused.
    fn projected_only(&self, id: Id, nodes: &[Id], roots: &[Id]) -> Result<bool> {
        if roots.contains(&id) {
            return Ok(false);
        }
        let mut used = false;
        for &node in nodes {
            if !self.children(node)?.contains(&id) {
                continue;
            }
            used = true;
            let projection = matches!(
                &self.expr(node)?.kind,
                ExpressionKind::Call { name, arguments }
                    if arguments.first() == Some(&id)
                        && !name.contains("_keyed_")
                        && (name.starts_with("tuple_left_")
                            || name.starts_with("tuple_right_")
                            || name.starts_with("tuple_element_"))
            );
            if !projection {
                return Ok(false);
            }
        }
        Ok(used)
    }
    fn required(&mut self, expressions: &[Id], plan: Id) -> Result<BTreeSet<String>> {
        let mut names = BTreeSet::new();
        for expression in expressions {
            let mut nodes = Vec::new();
            self.walk(*expression, &mut nodes)?;
            for id in nodes.clone() {
                match self.expr(id)?.kind {
                    ExpressionKind::Field {
                        plan: field_plan,
                        name,
                    } if field_plan == plan => {
                        let column = match name.as_str() {
                            KEY => FACT.into(),
                            FACT => {
                                let population = self.plan(plan)?;
                                if matches!(
                                    &population.plan,
                                    Plan::Cross { .. } | Plan::Union { .. }
                                ) || matches!(&population.plan, Plan::Image { .. })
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
                                    if !self.projected_only(id, &nodes, expressions)? {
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
        }
        Ok(names)
    }
    fn joins(&mut self, renderer: &Renderer) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for join in &renderer.joins {
            out.push(match join {
                Join::Sql(v) => v.clone(),
                Join::Semantic {
                    plan,
                    alias,
                    parent,
                    identity,
                    fields,
                } => {
                    let sql = if identity == FACT {
                        self.compile_facts(*plan, fields.clone())?
                    } else {
                        self.compile_plan(*plan, Some(fields.clone()))?
                    };
                    format!(
                        "LEFT JOIN {} AS {} ON {parent} = {}.{}",
                        self.cte(&sql, None),
                        quote(alias),
                        quote(alias),
                        quote(identity)
                    )
                }
            });
        }
        Ok(out)
    }
    fn select(
        &mut self,
        items: Vec<String>,
        input: String,
        alias: &str,
        renderer: &Renderer,
        tail: Vec<String>,
    ) -> Result<String> {
        let mut lines = vec![
            "SELECT".into(),
            format!("  {}", items.join(",\n  ")),
            format!("FROM {} AS {}", self.cte(&input, None), quote(alias)),
        ];
        lines.extend(self.joins(renderer)?);
        lines.extend(tail);
        Ok(lines.join("\n"))
    }
}
impl Compiler {
    fn render(&mut self, id: Id, r: &mut Renderer) -> Result<String> {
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
                format!("{}.{}", quote(alias), quote(&name))
            }
            Expression {
                kind: ExpressionKind::Null { .. },
                ..
            } => "NULL".into(),
            Expression {
                kind: ExpressionKind::Unit {},
                ..
            } => "ARRAY_CONSTRUCT()".into(),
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
            } => format!(":{}", name.as_str()),
            Expression {
                kind:
                    ExpressionKind::Compare {
                        left,
                        right,
                        operator: operator @ (Operator::Equal | Operator::NotEqual),
                    },
                ..
            } => {
                let (left, right) = self.fact_keys(*left, *right)?;
                format!(
                    "({} {} {})",
                    self.render(left, r)?,
                    operator.as_str(),
                    self.render(right, r)?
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
                format!(
                    "({} / {})",
                    self.render(*left, r)?,
                    if nonzero {
                        divisor
                    } else {
                        format!("NULLIF({divisor}, 0)")
                    }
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
            }
            | Expression {
                kind:
                    ExpressionKind::Compare {
                        left,
                        right,
                        operator,
                        ..
                    },
                ..
            }
            | Expression {
                kind:
                    ExpressionKind::Boolean {
                        left,
                        right,
                        operator,
                        ..
                    },
                ..
            } => format!(
                "({} {} {})",
                self.render(*left, r)?,
                operator.as_str(),
                self.render(*right, r)?
            ),
            Expression {
                kind:
                    ExpressionKind::Unary {
                        operator, operand, ..
                    },
                ..
            } => format!("({} {})", operator.as_str(), self.render(*operand, r)?),
            Expression {
                kind: ExpressionKind::Call { .. },
                ..
            } => self.call(&e, r)?,
            Expression {
                meta,
                kind: ExpressionKind::Coalesce { arguments, .. },
                ..
            } => {
                let values = self
                    .render_list(arguments.clone(), r)?
                    .into_iter()
                    .map(|value| variant_carrier(meta.value_kind, value))
                    .collect::<Vec<_>>();
                format!("COALESCE({})", values.join(", "))
            }
            Expression {
                meta,
                kind:
                    ExpressionKind::Case {
                        branches, default, ..
                    },
                ..
            } => {
                let mut parts = vec!["CASE".into()];
                let outer = r.guard.clone();
                for b in branches {
                    let when = self.render(b.when, r)?;
                    if meta.ordered_case {
                        let pending = r.guard.take();
                        let test = |suffix| match &pending {
                            Some(previous) => format!(
                                "CASE WHEN {previous} THEN ({when}) {suffix} ELSE FALSE END"
                            ),
                            None => format!("({when}) {suffix}"),
                        };
                        r.guard = Some(test("IS TRUE"));
                        let then_value =
                            variant_carrier(meta.value_kind, self.render(b.then_value, r)?);
                        parts.push(format!("WHEN {when} THEN {then_value}"));
                        r.guard = Some(test("IS NOT TRUE"));
                    } else {
                        let then_value =
                            variant_carrier(meta.value_kind, self.render(b.then_value, r)?);
                        parts.push(format!("WHEN {when} THEN {then_value}"));
                    }
                }
                parts.push(format!(
                    "ELSE {}",
                    variant_carrier(meta.value_kind, self.render(*default, r)?)
                ));
                r.guard = outer;
                parts.push("END".into());
                parts.join(" ")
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
                let value = self.render(*value, r)?;
                if ids.len() == 1
                    && matches!(self.expr(ids[0])?.kind, ExpressionKind::Parameter { .. })
                {
                    let kind = meta
                        .value_kind
                        .ok_or("set parameter has no SQL value kind")?;
                    let target = if kind == StorageKind::Number {
                        "DOUBLE"
                    } else {
                        sql_type(kind)?
                    };
                    let set = format!(
                        "SELECT DISTINCT CAST(value AS {target}) AS \"__value\"\nFROM TABLE(FLATTEN(INPUT => PARSE_JSON({})))",
                        values[0]
                    );
                    self.member_join(value, &set, r)
                } else {
                    format!("({value} IN ({}))", values.join(", "))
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
                    return Ok(format!(
                        "(CAST(GET({}, 0) AS VARCHAR) IN ({}))",
                        self.render(value, r)?,
                        tags.join(", ")
                    ));
                }
                // Facts of one base compare their identities untagged.
                let (value, candidate) = self.untagged(value, candidate)?;
                let entries = vec![Entry {
                    name: "__value".into(),
                    expression: candidate,
                }];
                let sql = self.compile_entries(entries, source.clone())?;
                let candidates = self.cte(&sql, Some("candidates"));
                let set = format!(
                    "SELECT DISTINCT \"__value\"\nFROM {candidates}\nWHERE \"__value\" IS NOT NULL"
                );
                let value = self.render(value, r)?;
                self.member_join(value, &set, r)
            }
            Expression {
                meta,
                kind: ExpressionKind::NullCheck { value, .. },
            } => {
                let value = self.render(*value, r)?;
                let check = format!(
                    "({value} IS {}NULL)",
                    if meta.negated { "NOT " } else { "" }
                );
                check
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
                format!("COALESCE((({value} >= :{name}_from) AND ({value} < :{name}_to)), FALSE)")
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
                let value = self.render(value, r)?;
                match name {
                    Aggregate::Uniq => format!("NULLIF(COUNT(DISTINCT {value}), 0)"),
                    Aggregate::Count => format!("NULLIF(COUNT({value}), 0)"),
                    Aggregate::Sum if meta.metric_type == Some(StorageKind::Boolean) => {
                        format!("SUM(CASE {value} WHEN TRUE THEN 1 WHEN FALSE THEN 0 END)")
                    }
                    Aggregate::Min | Aggregate::Max
                        if meta.metric_type == Some(StorageKind::Boolean) =>
                    {
                        let op = name.sql();
                        format!("CASE {op}(CASE {value} WHEN TRUE THEN 1 WHEN FALSE THEN 0 END) WHEN 1 THEN TRUE WHEN 0 THEN FALSE END")
                    }
                    name => format!("{}({value})", name.sql()),
                }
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
                        let rendered = self.render(key, r)?;
                        if self.may_be_null(key)? {
                            null_keys.push(format!("{rendered} IS NULL"));
                        }
                        values.push(rendered);
                    }
                    clauses.push(format!("PARTITION BY {}", values.join(", ")));
                }
                if !order_by.clone().is_empty() {
                    // Nulls sort last explicitly; the engine default differs.
                    let values = self
                        .render_list(order_by.clone(), r)?
                        .into_iter()
                        .map(|value| format!("{value} ASC NULLS LAST"))
                        .collect::<Vec<_>>();
                    clauses.push(format!("ORDER BY {}", values.join(", ")));
                }
                let window = format!(
                    "{}({}) OVER ({})",
                    name.sql(),
                    args.join(", "),
                    clauses.join(" ")
                );
                if null_keys.is_empty() {
                    window
                } else {
                    format!(
                        "CASE WHEN {} THEN NULL ELSE {window} END",
                        null_keys.join(" OR ")
                    )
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
    fn render_list(&mut self, ids: Vec<Id>, r: &mut Renderer) -> Result<Vec<String>> {
        ids.into_iter().map(|id| self.render(id, r)).collect()
    }
    fn call(&mut self, e: &Expression, r: &mut Renderer) -> Result<String> {
        let ExpressionKind::Call {
            name,
            arguments: operands,
        } = &e.kind
        else {
            return Err("expected a scalar SQL call".into());
        };
        let name = name.as_str();
        if name == crate::semantic_plan::membership::FACT_TAG {
            let [value] = operands[..] else {
                return Err("fact_tag expects one value".into());
            };
            let key = self
                .fact_key(value)?
                .ok_or("fact_tag expects a fact-valued value")?;
            return Ok(format!("CAST(GET({}, 0) AS VARCHAR)", self.render(key, r)?));
        }
        if let Some(slot) = self.tuple_slot(name, operands)? {
            // An aggregate stage may already have materialized the tuple
            // under an alias. Its original inputs then belong to the past stage.
            if !r.overrides.contains_key(&self.key(operands[0])?) {
                return self.render(slot, r);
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
            return display_text(arg(0)?, kind);
        }
        let syntax = ScalarCall::from_name(name).map_or(SqlSyntax::Function, ScalarCall::syntax);
        Ok(match syntax {
            SqlSyntax::Cast(target) => format!("CAST({} AS {target})", arg(0)?),
            SqlSyntax::Number if args.len() == 1 => format!("TO_DOUBLE({})", arg(0)?),
            SqlSyntax::Timestamp => format!("TO_TIMESTAMP_TZ({})", args.join(", ")),
            SqlSyntax::ConvertTimezone => format!("CONVERT_TIMEZONE({}, {})", arg(1)?, arg(0)?),
            SqlSyntax::Tuple => format!("ARRAY_CONSTRUCT({})", args.join(", ")),
            SqlSyntax::FactKey => format!(
                "CASE WHEN {} IS NOT NULL THEN ARRAY_CONSTRUCT({}, {}) END",
                arg(1)?,
                arg(0)?,
                arg(1)?
            ),
            SqlSyntax::UtcDate => format!(
                "TO_TIMESTAMP_TZ(TO_CHAR({}, 'YYYY-MM-DD') || ' 00:00:00 +00:00')",
                arg(0)?
            ),
            SqlSyntax::UtcWeek => {
                let utc = format!("CONVERT_TIMEZONE('UTC', {})", arg(0)?);
                format!("CAST(DATEADD('day', 1 - DAYOFWEEKISO({utc}), DATE_TRUNC('day', {utc})) AS DATE)")
            }
            SqlSyntax::AddSeconds => format!(
                "DATEADD('nanosecond', {} * 1000000000, CONVERT_TIMEZONE('UTC', {}))",
                arg(1)?,
                arg(0)?
            ),
            SqlSyntax::AddMonths => format!(
                "DATEADD('month', {}, CONVERT_TIMEZONE('UTC', {}))",
                arg(1)?,
                arg(0)?
            ),
            SqlSyntax::ElapsedSeconds => format!(
                "(DATEDIFF('nanosecond', {}, {}) / 1000000000.0)",
                arg(1)?,
                arg(0)?
            ),
            _ if name == "is_unit_key" => {
                format!("TO_VARIANT({}) = TO_VARIANT(ARRAY_CONSTRUCT())", arg(0)?)
            }
            _ if name == "fact_base" => {
                let value = arg(0)?;
                format!("CASE WHEN IS_ARRAY(TO_VARIANT({value})) THEN CAST(GET(TO_VARIANT({value}), 0) AS VARCHAR) END")
            }
            _ if name.starts_with("display_scalar_text_") => {
                let kinds = name["display_scalar_text_".len()..]
                    .split('_')
                    .map(StorageKind::from_name)
                    .collect::<Option<Vec<_>>>()
                    .ok_or("unsupported compound display scalar kinds")?;
                scalar_display_text(arg(0)?, &kinds)?
            }
            _ if name == "display_date" => display_date(arg(0)?),
            _ if name.starts_with("tuple_left_")
                || name.starts_with("tuple_right_")
                || name.starts_with("tuple_element_") =>
            {
                let (index, kind) = if let Some(kind) = name.strip_prefix("tuple_left_") {
                    ("0", kind)
                } else if let Some(kind) = name.strip_prefix("tuple_element_") {
                    (arg(1)?.as_str(), kind)
                } else {
                    ("1", name.strip_prefix("tuple_right_").unwrap())
                };
                let value = format!("GET({}, {index})", arg(0)?);
                let kind = kind.strip_prefix("keyed_").unwrap_or(kind);
                let target = if kind == "integer" {
                    Some("NUMBER(38,0)")
                } else {
                    crate::storage_kind::StorageKind::from_name(kind).and_then(|kind| match kind {
                        StorageKind::String => Some("VARCHAR"),
                        StorageKind::Number => Some("DOUBLE"),
                        StorageKind::Boolean => Some("BOOLEAN"),
                        StorageKind::DateTime => Some("TIMESTAMP_TZ"),
                        StorageKind::Date => Some("DATE"),
                        StorageKind::Time => Some("TIME"),
                        _ => None,
                    })
                };
                target
                    .map(|t| format!("CAST({value} AS {t})"))
                    .unwrap_or(value)
            }
            _ if name.starts_with("utc_period_") || name.starts_with("period_") => {
                let (unit, value) = if let Some(unit) = name.strip_prefix("utc_period_") {
                    (unit, format!("CONVERT_TIMEZONE('UTC', {})", arg(0)?))
                } else {
                    (&name[7..], arg(0)?.clone())
                };
                let truncated = format!("DATE_TRUNC({}, {value})", literal(&unit.into())?);
                if matches!(unit, "year" | "quarter" | "month" | "week" | "day") {
                    format!("CAST({truncated} AS DATE)")
                } else {
                    truncated
                }
            }
            _ if name.starts_with("datediff_") => format!(
                "DATEDIFF({}, {}, {})",
                literal(&name[9..].into())?,
                arg(1)?,
                arg(0)?
            ),
            _ => format!("{}({})", name.to_ascii_uppercase(), args.join(", ")),
        })
    }
    fn property(&mut self, id: Id, e: &Expression, r: &mut Renderer) -> Result<String> {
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
                return Ok(format!("{}.{}", quote(alias), quote(&name)));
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
        let typed = if has_fact_domain(&plan) {
            self.fact_key(*parent)?
        } else {
            None
        };
        // The identity of a fact tagged with the plan's base is the fact's
        // own value: no join reads it back.
        if *field_name == identity {
            if let (Some(typed), Some(FactDomain::Nominal(base))) = (typed, &plan.fact_domain) {
                if let ExpressionKind::Call { name, arguments } = self.expr(typed)?.kind {
                    if name == KEY && arguments.get(1) == Some(parent) {
                        let tag = self.expr(arguments[0])?.kind;
                        if matches!(tag, ExpressionKind::Literal { value } if value == base.key()?.into())
                        {
                            return self.render(*parent, r);
                        }
                    }
                }
            }
        }
        let rendered = self.render(typed.unwrap_or(*parent), r)?;
        let rendered = r.guard_key(rendered);
        let (identity, fields) = if typed.is_some() {
            (FACT.to_string(), BTreeSet::new())
        } else {
            (identity.clone(), BTreeSet::from([identity]))
        };
        let key = format!("{rendered}->semantic:{}", plan.id);
        let index = if let Some(index) = r.semantic.get(&key) {
            *index
        } else {
            let index = r.joins.len();
            let alias = format!("{}_{}", label(&plan.name), index + 1);
            r.joins.push(Join::Semantic {
                plan: plan.id,
                alias,
                parent: rendered,
                identity,
                fields,
            });
            r.semantic.insert(key, index);
            index
        };
        if let Join::Semantic { alias, fields, .. } = &mut r.joins[index] {
            fields.insert(field_name.clone());
            Ok(format!("{}.{}", quote(alias), quote(field_name)))
        } else {
            Err("invalid semantic join".into())
        }
    }
    /// Membership of `value` in the distinct values of `set`: a LEFT JOIN to
    /// the set's CTE instead of an `IN (SELECT ...)` subquery. A null value
    /// gives null, as `IN` does.
    fn member_join(&mut self, value: String, set: &str, r: &mut Renderer) -> String {
        let set = self.cte(set, Some("members"));
        let value = r.guard_key(value);
        let key = format!("member:{set}:{value}");
        let alias = if let Some(alias) = r.join_by_key.get(&key) {
            alias.clone()
        } else {
            let alias = format!("member_{}", r.joins.len() + 1);
            r.join_by_key.insert(key, alias.clone());
            r.joins.push(Join::Sql(format!(
                "LEFT JOIN {set} AS {} ON {value} = {}.\"__value\"",
                quote(&alias),
                quote(&alias)
            )));
            alias
        };
        format!(
            "CASE WHEN {value} IS NULL THEN NULL ELSE ({}.\"__value\" IS NOT NULL) END",
            quote(&alias)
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
    fn source_signature(&mut self, source: &Source) -> Result<String> {
        Ok(match source {
            Source::Plan { id } => format!("plan {id}"),
            Source::Unit => "unit".into(),
            Source::Group {
                input,
                group_key,
                dimension_filter,
                ..
            } => format!(
                "group({}, {:?}, {:?})",
                self.source_signature(input)?,
                group_key.map(|id| self.key(id)).transpose()?,
                dimension_filter.map(|id| self.key(id)).transpose()?
            ),
            Source::Filter {
                input,
                dimension_filter,
                ..
            } => format!(
                "filter({}, {})",
                self.source_signature(input)?,
                self.key(*dimension_filter)?
            ),
        })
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
        self.untagged(parent, key_expression)
    }
    fn metric_relation(&mut self, id: Id, e: &Expression, r: &mut Renderer) -> Result<String> {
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
        let parent = self.render(parent, r)?;
        let parent = r.guard_key(parent);
        let key = format!("{parent}->{}", self.key(id)?);
        let window = matches!(
            self.expr(*value)?,
            Expression {
                kind: ExpressionKind::Window { .. },
                ..
            }
        );
        let aggregated = !self.aggregates([*value])?.is_empty();
        // Aggregates over one source by one key share one GROUP BY.
        // Windows over one source by one key share one stage too.
        let signature = self.source_signature(source)?;
        let group = format!(
            "{parent}|{signature}|{}|{window}",
            self.key(key_expression)?
        );
        if asof.is_none() && (window || aggregated) && id < self.original {
            let members = self.relation_groups.entry(group.clone()).or_default();
            if !members.contains(&id) {
                members.push(id);
            }
        }
        if let Some(alias) = r.join_by_key.get(&key) {
            let column = r
                .join_by_key
                .get(&format!("{key}#column"))
                .cloned()
                .unwrap_or_else(|| "__value".into());
            return Ok(format!("{}.{}", quote(alias), quote(&column)));
        }
        let name = meta
            .name
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or("metric");
        let alias = format!("{}_{}", label(name), r.joins.len() + 1);
        let mut entries = vec![Entry {
            name: "__key".into(),
            expression: key_expression,
        }];
        let mut column = "__value".to_string();
        let shared = match (asof, window, self.shared_relations.get(&id).cloned()) {
            (None, _, Some(members)) => members,
            _ => vec![id],
        };
        for member in shared {
            let expression = self.expr(member)?;
            let ExpressionKind::MetricRelation {
                value: member_value,
                value_source: member_source,
                ..
            } = &expression.kind
            else {
                continue;
            };
            if member != id {
                let member_window = matches!(
                    self.expr(*member_value)?.kind,
                    ExpressionKind::Window { .. }
                );
                if self.source_signature(member_source)? != signature || member_window != window {
                    continue;
                }
                let (member_parent, member_key) = self.relation_keys(&expression)?;
                if self.render(member_parent, r)? != parent
                    || self.key(member_key)? != self.key(key_expression)?
                {
                    continue;
                }
            }
            let name = if entries.len() == 1 {
                "__value".to_string()
            } else {
                format!("__value_{}", entries.len())
            };
            if member == id {
                column = name.clone();
            }
            let member_key = format!("{parent}->{}", self.key(member)?);
            r.join_by_key.insert(member_key.clone(), alias.clone());
            r.join_by_key
                .insert(format!("{member_key}#column"), name.clone());
            entries.push(Entry {
                name,
                expression: *member_value,
            });
        }
        r.join_by_key.insert(key.clone(), alias.clone());
        r.join_by_key
            .insert(format!("{key}#column"), column.clone());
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
        let mut sql = if window || aggregates.is_empty() {
            self.compile_entries(entries, source.clone())?
        } else {
            self.aggregate_stages(entries, plan, aggregates, Some(source))?
        };
        if asof.is_some() {
            sql=format!("SELECT \"__key\", \"__value\", LEAD(\"__key\") OVER (ORDER BY \"__key\") AS \"__next\", ROW_NUMBER() OVER (ORDER BY \"__key\") AS \"__position\"\nFROM {}\nWHERE \"__key\" IS NOT NULL AND \"__value\" IS NOT NULL",self.cte(&sql,Some("asof_values")));
        }
        let target = format!("{}.", quote(&alias));
        let condition = if asof.is_none() {
            format!("{parent} = {target}\"__key\"")
        } else {
            format!("{parent} IS NOT NULL AND ({parent} >= {target}\"__key\"{}) AND ({parent} < {target}\"__next\" OR {target}\"__next\" IS NULL)",if asof == Some(crate::formula::AsofFallback::Next){format!(" OR {target}\"__position\" = 1")}else{String::new()})
        };
        r.joins.push(Join::Sql(format!(
            "LEFT JOIN {} AS {} ON {condition}",
            self.cte(&sql, Some(name)),
            quote(&alias)
        )));
        Ok(format!("{}.{}", quote(&alias), quote(&column)))
    }
    fn top(&mut self, e: &Expression, r: &mut Renderer, project_key: bool) -> Result<String> {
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
        let mut lines = vec![
            format!("SELECT {exact} AS \"__value\""),
            format!("FROM {} AS {}", self.cte(&input, None), quote(&alias)),
        ];
        lines.extend(self.joins(&inner)?);
        let mut groups = vec![carrier.clone()];
        let mut order = vec![format!("{carrier} ASC")];
        if exact != carrier {
            order.push(format!("{exact} ASC"));
            groups.push(exact.clone());
        }
        lines.extend([
            format!("WHERE {exact} IS NOT NULL"),
            format!("GROUP BY {}", groups.join(", ")),
            format!("ORDER BY SUM({by}) DESC NULLS LAST, {}", order.join(", ")),
            format!("LIMIT {limit}"),
        ]);
        let candidates = self.cte(&lines.join("\n"), Some("top"));
        let exact = self.render(key, r)?;
        let probe = r.guard_key(exact.clone());
        let joined = format!("top:{candidates}:{probe}");
        let matched = if let Some(m) = r.join_by_key.get(&joined) {
            m.clone()
        } else {
            let m = format!("__top_match_{}", r.joins.len() + 1);
            r.join_by_key.insert(joined, m.clone());
            r.joins.push(Join::Sql(format!(
                "LEFT JOIN {candidates} AS {} ON {probe} = {}.\"__value\"",
                quote(&m),
                quote(&m)
            )));
            m
        };
        let other = *other;
        let (selected, other) = if project_key {
            (exact.clone(), self.fact_key(other)?.unwrap_or(other))
        } else {
            (self.render(value, r)?, other)
        };
        // A null category stays null (strict top, §3).
        Ok(format!(
            "CASE WHEN {}.\"__value\" IS NOT NULL THEN {selected} WHEN {exact} IS NULL THEN NULL ELSE {} END",
            quote(&matched),
            self.render(other, r)?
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

fn physical_read_label(plan: &Relation) -> Result<String> {
    let Some(FactDomain::PhysicalRead(binding)) = plan.fact_domain.as_ref() else {
        return Err(crate::CoreError::Internal(
            "physical read has no fact identity".into(),
        ));
    };
    literal(&format!("read:{binding}").into())
}

pub(crate) fn compile_graph(graph: Graph) -> Result<CompiledQuery> {
    let original = graph.expressions.next_id();
    let mut first = Compiler::new(graph.clone());
    first.original = original;
    first.compile_entries(first.graph.entries.clone(), first.graph.source.clone())?;
    let mut compiler = Compiler::new(graph);
    compiler.original = original;
    compiler.widened = first.requested;
    for members in first.relation_groups.into_values() {
        if members.len() > 1 {
            for member in &members {
                compiler.shared_relations.insert(*member, members.clone());
            }
        }
    }
    let sql = compiler.compile_entries(
        compiler.graph.entries.clone(),
        compiler.graph.source.clone(),
    )?;
    let parameters = compiler.parameters()?;
    Ok(CompiledQuery {
        dialect: "snowflake".into(),
        sql: compiler.finish(sql),
        parameters,
    })
}

impl Compiler {
    fn compile_plan(&mut self, id: Id, mut required: Option<BTreeSet<String>>) -> Result<String> {
        if let Some(required) = &mut required {
            if required.remove(FACT) {
                return self.compile_facts(id, std::mem::take(required));
            }
        }
        let p = self.plan(id)?;
        // A catalog read keeps its literal rows whole and identifies a row by
        // its record number; a table read selects only the requested columns
        // and identifies a row by its row key columns, which `required` need
        // not list (semantics §5.4).
        let read = p.identity.as_deref() == Some(crate::model::READ_IDENTITY);
        let required = match &p.plan {
            Plan::Values { .. } if read => None,
            _ => required,
        };
        // Two parts of one physical table share its read.
        let widen = match &p.plan {
            Plan::Table { table } => Some(format!("table:{table}\0{:?}", p.row_key)),
            Plan::Result { .. } => Some(format!("plan:{id}")),
            _ => None,
        };
        let required = match (required, widen) {
            (Some(mut required), Some(widen)) => {
                self.requested
                    .entry(widen.clone())
                    .or_default()
                    .extend(required.iter().cloned());
                if let Some(wider) = self.widened.get(&widen) {
                    required.extend(wider.iter().cloned());
                }
                Some(required)
            }
            (required, _) => required,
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
                        columns.push(format!(
                            "{} AS {}",
                            self.render(
                                c.expression.ok_or("cross field has no expression")?,
                                &mut renderer
                            )?,
                            quote(&c.name)
                        ));
                    }
                    if columns.is_empty() {
                        columns.push("1 AS \"__row\"".into());
                    }
                    format!(
                        "SELECT\n  {}\nFROM {} AS {}\nCROSS JOIN {} AS {}",
                        columns.join(",\n  "),
                        self.cte(&ls, None),
                        quote(&l),
                        self.cte(&rs, None),
                        quote(&r)
                    )
                }
                Plan::Values { rows: values } => {
                    let mut rows = Vec::new();
                    for (index, row) in values.iter().enumerate() {
                        let mut columns = Vec::new();
                        for c in &selected {
                            if c.name == crate::model::READ_IDENTITY && c.physical.is_none() {
                                columns.push(format!(
                                    "ARRAY_CONSTRUCT({}, {}) AS {}",
                                    physical_read_label(&p)?,
                                    index + 1,
                                    quote(&c.name)
                                ));
                                continue;
                            }
                            let value = row.get(&c.name).unwrap_or(&crate::datum::Datum::Null);
                            let value = if value.is_null()
                                || matches!(
                                    c.kind,
                                    StorageKind::Date | StorageKind::DateTime | StorageKind::Time
                                ) {
                                format!("CAST({} AS {})", literal(value)?, sql_type(c.kind)?)
                            } else {
                                literal(value)?
                            };
                            columns.push(format!("{value} AS {}", quote(&c.name)));
                        }
                        if columns.is_empty() {
                            columns.push("1 AS \"__row\"".into());
                        }
                        rows.push(format!("SELECT {}", columns.join(", ")));
                    }
                    if rows.is_empty() {
                        let mut columns = Vec::new();
                        for c in &selected {
                            columns.push(format!(
                                "CAST(NULL AS {}) AS {}",
                                sql_type(c.kind)?,
                                quote(&c.name)
                            ));
                        }
                        if columns.is_empty() {
                            columns.push("1 AS \"__row\"".into());
                        }
                        rows.push(format!("SELECT {} WHERE FALSE", columns.join(", ")));
                    }
                    rows.join("\nUNION ALL\n")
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
                                .and_then(|c| c.physical.as_ref())
                                .map(|physical| format!("{}.{}", quote(&alias), quote(physical)))
                                .ok_or("row key has no physical column")
                        })
                        .collect::<std::result::Result<Vec<_>, _>>()?;
                    let mut columns = Vec::new();
                    for c in &selected {
                        if c.name == crate::model::READ_IDENTITY && c.physical.is_none() {
                            let mut identity = vec![physical_read_label(&p)?];
                            identity.extend(key.iter().cloned());
                            columns.push(format!(
                                "ARRAY_CONSTRUCT({}) AS {}",
                                identity.join(", "),
                                quote(&c.name)
                            ));
                            continue;
                        }
                        let physical = c
                            .physical
                            .as_ref()
                            .ok_or("table field has no physical column")?;
                        columns.push(format!(
                            "{}.{} AS {}",
                            quote(&alias),
                            quote(physical),
                            quote(&c.name)
                        ));
                    }
                    if columns.is_empty() {
                        columns.push("1 AS \"__row\"".into());
                    }
                    // A row whose whole scalar key is null is not a fact; a
                    // tuple key with a null component still is one.
                    let tail = match key.as_slice() {
                        [key] => format!("\nWHERE {key} IS NOT NULL"),
                        _ => String::new(),
                    };
                    format!(
                        "SELECT\n  {}\nFROM {} AS {}{tail}",
                        columns.join(",\n  "),
                        qualified(table),
                        quote(&alias)
                    )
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
                        columns.push(format!(
                            "{} AS {}",
                            self.render(
                                c.expression.ok_or("project field has no expression")?,
                                &mut renderer
                            )?,
                            quote(&c.name)
                        ));
                    }
                    if columns.is_empty() {
                        columns.push("1 AS \"__row\"".into());
                    }
                    let mut conditions = Vec::new();
                    let mut windows = Vec::new();
                    for condition in predicates {
                        let rendered = self.render(*condition, &mut renderer)?;
                        if self.contains(*condition, |node| {
                            matches!(node, ExpressionKind::Window { .. })
                        })? {
                            windows.push(rendered)
                        } else {
                            conditions.push(rendered)
                        }
                    }
                    let mut tail = Vec::new();
                    if !conditions.is_empty() {
                        tail.push(format!("WHERE {}", conditions.join(" AND ")));
                    }
                    if !windows.is_empty() {
                        tail.push(format!("QUALIFY {}", windows.join(" AND ")));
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
            _ => p.name,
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
    fn grouping_terms(&mut self, id: Id, renderer: &mut Renderer) -> Result<Vec<String>> {
        // The carrier remains available for projections, including compound
        // keys. Only the exact key determines whether equal carriers coalesce.
        let carrier = self.render(id, renderer)?;
        let mut values = vec![carrier.clone()];
        if let Some(key) = self.fact_key(id)? {
            let key = self.render(key, renderer)?;
            if key != carrier {
                values.push(key);
            }
        }
        Ok(values)
    }
    fn tail(
        &mut self,
        dimensions: &[Id],
        r: &mut Renderer,
        aggregates: &[Id],
    ) -> Result<Vec<String>> {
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
                    let sql = self.render(predicate, r)?;
                    if aggregate {
                        having.push(sql);
                    } else {
                        predicates.push(sql);
                    }
                }
            }
        }
        if !predicates.is_empty() {
            tail.push(format!("WHERE {}", predicates.join(" AND ")));
        }
        if !dimensions.is_empty() {
            let mut groups = Vec::new();
            for id in dimensions {
                groups.extend(self.grouping_terms(*id, r)?);
            }
            tail.push(format!("GROUP BY {}", groups.join(", ")));
        }
        if !having.is_empty() {
            tail.push(format!("HAVING {}", having.join(" AND ")));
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
    ) -> Result<String> {
        let dimensions = self.dimensions(&branches[0])?;
        let shared_keys = self.group_identity(&dimensions)?;
        for branch in &branches[1..] {
            let keys = self.dimensions(branch)?;
            if self.group_identity(&keys)? != shared_keys {
                return Err("aggregate branches have no common result keys".into());
            }
        }
        let mut renderer = Renderer::default();
        let mut from = Vec::new();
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
            let alias = quote("__aggregate_rows");
            let mut projections = Vec::new();
            for (index, id) in dimensions.iter().enumerate() {
                let name = format!("__branch_dimension_{}", index + 1);
                renderer
                    .overrides
                    .insert(self.key(*id)?, format!("{alias}.{}", quote(&name)));
                projections.push(Entry {
                    name: name.clone(),
                    expression: *id,
                });
                if let Some(exact) = self.fact_key(*id)? {
                    let name = format!("__branch_identity_{}", index + 1);
                    renderer
                        .overrides
                        .insert(self.key(exact)?, format!("{alias}.{}", quote(&name)));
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
            from.push(format!(
                "FROM {} AS {alias}",
                self.cte(&rows, Some("aggregate_rows"))
            ));
        }
        for (index, branch) in branches.into_iter().enumerate() {
            let alias = quote(&format!("__aggregate_branch_{}", index + 1));
            let mut values = keys.clone();
            for (position, id) in branch.iter().enumerate() {
                let name = format!("__branch_value_{}", position + 1);
                renderer
                    .overrides
                    .insert(self.key(*id)?, format!("{alias}.{}", quote(&name)));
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
            if from.is_empty() {
                from.push(format!("FROM {cte} AS {alias}"));
            } else if keys.is_empty() {
                // An ungrouped aggregate emits exactly one row, even on empty input.
                from.push(format!("CROSS JOIN {cte} AS {alias}"));
            } else {
                let conditions = keys
                    .iter()
                    .map(|key| {
                        let name = quote(&key.name);
                        format!("{alias}.{name} = {}.{name}", quote("__aggregate_rows"))
                    })
                    .collect::<Vec<_>>();
                from.push(format!(
                    "LEFT JOIN {cte} AS {alias} ON {}",
                    conditions.join(" AND ")
                ));
            }
        }
        let columns = self.aggregate_columns(&entries, &mut renderer)?;
        let mut sql = vec![format!("SELECT\n  {}", columns.join(",\n  "))];
        sql.extend(from);
        sql.extend(self.joins(&renderer)?);
        Ok(sql.join("\n"))
    }

    fn aggregate_stages(
        &mut self,
        entries: Vec<Entry>,
        plan: Id,
        aggregates: Vec<Id>,
        population: Option<&Source>,
    ) -> Result<String> {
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
            for aggregate in &aggregates {
                expressions.extend(self.expr(*aggregate)?.meta.dimension_filter);
            }
            let wanted = self.required(&expressions, plan)?;
            let alias = self.alias(plan, "q");
            if let Some((input, renderer)) =
                self.branch_row_stage(plan, &expressions, &wanted, &alias, &[])?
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
    ) -> Result<Vec<String>> {
        let mut columns = Vec::new();
        for entry in entries {
            columns.push(format!(
                "{} AS {}",
                self.render(entry.expression, renderer)?,
                quote(&entry.name)
            ));
        }
        if columns.is_empty() {
            columns.push("1 AS \"__row\"".into());
        }
        Ok(columns)
    }

    fn aggregate_input_stage(
        &mut self,
        plan: Id,
        aggregates: Vec<Id>,
        population: Option<&Source>,
    ) -> Result<(String, Renderer)> {
        let alias = quote("__aggregate_input");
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
                .insert(key, format!("{alias}.{}", quote(&name)));
            if let Some(exact) = self.fact_key(id)? {
                let name = format!("__dim_key_{}", index + 1);
                entries.push(Entry {
                    name: name.clone(),
                    expression: exact,
                });
                renderer
                    .overrides
                    .insert(self.key(exact)?, format!("{alias}.{}", quote(&name)));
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
                    .insert(self.key(*id)?, format!("{alias}.{}", quote(&name)));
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
    fn compile_entries(&mut self, entries: Vec<Entry>, source: Source) -> Result<String> {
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
