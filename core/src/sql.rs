//! SQL lowering over a closed graph, with plan IDs for sources and semantic targets.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod facts;
use facts::{has_fact_domain, FACT, KEY};

pub(crate) const EXACT_KEY: &str = "__typeql_exact_key";
pub(crate) const KEYED_VALUE: &str = "__typeql_keyed_value";
const TOP_KEY: &str = "__typeql_top_key";

type Id = usize;
type Result<T> = std::result::Result<T, crate::CoreError>;

pub use crate::model::{Column, Physical, Plan, Source};
pub use crate::formula::Expression;
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Entry {
    pub name: String,
    pub expression: Id,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Graph {
    pub version: u32,
    pub expressions: crate::formula::Expressions,
    pub plans: Vec<Plan>,
    #[serde(default)]
    pub entries: Vec<Entry>,
    pub source: Source,
    pub row_plan: Option<Id>,
    #[serde(default)]
    pub export_grouping: bool,
    pub grouping: Option<Value>,
    #[serde(default = "dialect")]
    pub dialect: String,
}
fn dialect() -> String {
    "snowflake".into()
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
fn literal(value: &Value) -> Result<String> {
    Ok(match value {
        Value::Null => "NULL".into(),
        Value::Bool(v) => if *v { "TRUE" } else { "FALSE" }.into(),
        Value::Number(v) => v.to_string(),
        Value::String(v) => format!("'{}'", v.replace('\\', "\\\\").replace('\'', "''")),
        _ => return Err("unsupported SQL literal type".into()),
    })
}
fn sql_type(kind: &str) -> Result<&'static str> {
    match kind {
        "string" | "null" => Ok("VARCHAR"),
        "number" => Ok("NUMBER"),
        "boolean" => Ok("BOOLEAN"),
        "date" => Ok("DATE"),
        "datetime" => Ok("TIMESTAMP_TZ"),
        "time" => Ok("TIME"),
        "any" => Ok("VARIANT"),
        _ => Err(format!("no SQL type for {kind}").into()),
    }
}
fn indent(sql: &str) -> String {
    sql.lines()
        .map(|v| format!("  {v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Default)]
struct Renderer {
    context: HashMap<Id, String>,
    joins: Vec<Join>,
    join_by_key: HashMap<String, String>,
    semantic: HashMap<String, usize>,
    overrides: HashMap<String, String>,
    partition_grouping: HashMap<String, String>,
    input_grouping: HashMap<String, String>,
    dimension_filter: bool,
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
    fn at(plan: Id, alias: String) -> Self {
        Self {
            context: HashMap::from([(plan, alias)]),
            ..Self::default()
        }
    }
}
struct Compiler {
    graph: Graph,
    plans: HashMap<Id, Plan>,
    keys: HashMap<Id, String>,
    key_visiting: HashSet<Id>,
    alias_index: usize,
    aliases: HashMap<(Id, String), String>,
    ctes: Vec<(String, String)>,
    cte_by_sql: HashMap<String, String>,
    sql_names: HashMap<String, String>,
    plan_sql: HashMap<(Id, String), String>,
    compiling: HashSet<(Id, String)>,
    fact_domains: HashMap<String, String>,
    fact_dependencies: HashMap<Id, BTreeSet<String>>,
    unit_plan: Option<Id>,
}
impl Compiler {
    fn new(graph: Graph) -> Result<Self> {
        if graph.version != 1 {
            return Err(format!("unsupported TypeQL graph version {}", graph.version).into());
        }
        if !graph.dialect.eq_ignore_ascii_case("snowflake") {
            return Err(format!("unsupported SQL dialect {}", graph.dialect).into());
        }
        let plans = graph.plans.iter().map(|p| (p.id, p.clone())).collect();
        Ok(Self {
            graph,
            plans,
            keys: HashMap::new(),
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
            unit_plan: None,
        })
    }
    fn source_plan(&mut self, source: &Source) -> Option<Id> {
        if let Some(plan) = source.plan() {
            return Some(plan);
        }
        if source.tag != "unit" {
            return source.input.as_deref().and_then(|input| self.source_plan(input));
        }
        let plan = *self.unit_plan.get_or_insert_with(|| {
            let id = self.plans.keys().max().copied().unwrap_or(0) + 1;
            self.plans.insert(id, Plan {
                id, tag: "values".into(), name: "Unit".into(), schema: vec![], identity: None,
                fact_domain: None, table: None, input: None, left: None, right: None, branches: vec![],
                conditions: vec![], rows: vec![BTreeMap::new()], result_source: None,
                projections: BTreeMap::new(),
            });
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
    fn plan(&self, id: Id) -> Result<Plan> {
        self.plans
            .get(&id)
            .cloned()
            .ok_or_else(|| crate::CoreError::Invalid(format!("unknown plan {id}")))
    }
    fn key(&mut self, id: Id) -> Result<String> {
        if let Some(v) = self.keys.get(&id) {
            return Ok(v.clone());
        }
        if !self.key_visiting.insert(id) {
            return Err("cyclic SQL expression graph".into());
        }
        let e = self.expr(id)?;
        let mut data = e.data();
        data.remove("origin");
        for (name, field) in [
            ("left", crate::formula::Field::Left),
            ("right", crate::formula::Field::Right),
            ("operand", crate::formula::Field::Operand),
            ("metric", crate::formula::Field::Metric),
            ("parent", crate::formula::Field::Parent),
            ("value", crate::formula::Field::Value),
            ("candidate", crate::formula::Field::Candidate),
            ("key", crate::formula::Field::Key),
            ("by", crate::formula::Field::By),
            ("other", crate::formula::Field::Other),
            ("default", crate::formula::Field::Default),
            ("parameter", crate::formula::Field::Parameter),
        ] {
            if is_expression_field(e.tag(), name) {
                if let Ok(id) = e.id(field) {
                    data.insert(name.into(), json!(self.key(id)?));
                }
            }
        }
        for (name, field) in [
            ("arguments", crate::formula::Field::Arguments),
            ("dimensions", crate::formula::Field::Dimensions),
            ("candidates", crate::formula::Field::Candidates),
            ("partition_by", crate::formula::Field::PartitionBy),
            ("order_by", crate::formula::Field::OrderBy),
            ("alternatives", crate::formula::Field::Alternatives),
            ("values", crate::formula::Field::Values),
        ] {
            if data.contains_key(name) {
                let mut keys = Vec::new();
                for v in e.ids(field) {
                    keys.push(self.key(v)?);
                }
                data.insert(name.into(), json!(keys));
            }
        }
        if e.tag() == "case" {
            let mut branches = Vec::new();
            for branch in e
                .value(crate::formula::Field::Branches)
                .as_array()
                .into_iter()
                .flatten()
            {
                branches.push(json!([
                    self.key(branch["when"].as_u64().unwrap_or(0) as Id)?,
                    self.key(branch["then_value"].as_u64().unwrap_or(0) as Id)?
                ]));
            }
            data.insert("branches".into(), json!(branches));
        }
        let key = format!(
            "{}:{}",
            e.tag(),
            serde_json::to_string(&data).map_err(|e| crate::CoreError::Invalid(e.to_string()))?
        );
        self.key_visiting.remove(&id);
        self.keys.insert(id, key.clone());
        Ok(key)
    }
    fn children(&self, id: Id) -> Result<Vec<Id>> {
        let mut e = self.expr(id)?;
        let tag = e.tag();
        let mut out = Vec::new();
        e.map_links(false, &mut |child, name| {
            let exclude = name == "named_fields"
                || name == "dimension_filter"
                || name == "field_parent"
                || tag == "group"
                || matches!(tag, "in_query" | "range_contains") && name != "value"
                || matches!(tag, "property" | "relation" | "metric_relation") && name != "parent"
                || tag == "in" && name == "candidates" && self.expr(child)?.tag() == "parameter";
            if child > 0 && !exclude {
                out.push(child);
            }
            Ok(child)
        })?;
        Ok(out)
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
    fn contains(&self, id: Id, tag: &str) -> Result<bool> {
        let mut nodes = Vec::new();
        self.walk(id, &mut nodes)?;
        Ok(nodes.into_iter().any(|v| {
            self.graph
                .expressions
                .get(v)
                .is_some_and(|e| e.tag() == tag)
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
    fn origin(&mut self, id: Id, seen: &mut HashSet<String>) -> Result<Id> {
        let e = self.expr(id)?;
        if e.tag() != "field" {
            return Ok(id);
        }
        if !seen.insert(self.key(id)?) {
            return Ok(id);
        }
        let p = self.plan(e.id(crate::formula::Field::Plan)?)?;
        let field_name = e.text(crate::formula::Field::Name)?;
        let column = p.schema.iter().find(|c| c.name == field_name);
        if let Some(formula) = column.and_then(|c| c.formula.or(c.expression)) {
            return self.origin(formula, seen);
        }
        Ok(id)
    }
    fn local_property(&mut self, id: Id, plan: Id) -> Result<Option<String>> {
        let e = self.expr(id)?;
        let parent = self.expr(e.id(crate::formula::Field::Parent)?)?;
        if parent.tag() != "field" || parent.id(crate::formula::Field::Plan)? != plan {
            return Ok(None);
        }
        let parent_id = self.origin(e.id(crate::formula::Field::Parent)?, &mut HashSet::new())?;
        let parent = self.expr(parent_id)?;
        if parent.tag() != "field" {
            return Ok(None);
        }
        let original = self.plan(parent.id(crate::formula::Field::Plan)?)?;
        if original.identity.as_deref() != Some(parent.text(crate::formula::Field::Name)?)
            || e.meta().target_plan != Some(original.id)
        {
            return Ok(None);
        }
        for column in self.plan(plan)?.schema {
            if column.expression.is_none()
                && column.formula.is_none()
                && plan == parent.id(crate::formula::Field::Plan)?
                && column.name == e.text(crate::formula::Field::Name)?
            {
                return Ok(Some(column.name));
            }
            if let Some(expr) = column.expression.or(column.formula) {
                let origin = self.origin(expr, &mut HashSet::new())?;
                let field = self.expr(origin)?;
                if field.tag() == "field"
                    && field.id(crate::formula::Field::Plan)?
                        == parent.id(crate::formula::Field::Plan)?
                    && field.text(crate::formula::Field::Name)?
                        == e.text(crate::formula::Field::Name)?
                {
                    return Ok(Some(column.name));
                }
            }
        }
        Ok(None)
    }
    fn required(&mut self, expressions: &[Id], plan: Id) -> Result<BTreeSet<String>> {
        let mut names = BTreeSet::new();
        for expression in expressions {
            let mut nodes = Vec::new();
            self.walk(*expression, &mut nodes)?;
            for id in nodes {
                let e = self.expr(id)?;
                if e.tag() == "field" && e.id(crate::formula::Field::Plan)? == plan {
                    let name=e.text(crate::formula::Field::Name)?;
                    let column = if name==KEY {
                        FACT.into()
                    } else if name==FACT {
                        let population = self.plan(plan)?;
                        if population.tag == "union" {
                            names.insert(FACT.into());
                        }
                        population.identity.ok_or("logical fact has no bound identity")?
                    }else{name.into()};
                    names.insert(column);
                } else if e.tag() == "property" {
                    if let Some(name) = self.local_property(id, plan)? {
                        names.insert(name);
                    }
                } else if e.tag() == "relation" {
                    let parent = self.expr(e.id(crate::formula::Field::Parent)?)?;
                    if parent.tag() == "field" && parent.id(crate::formula::Field::Plan)? == plan {
                        let p = self.plan(plan)?;
                        let parent_name = parent.text(crate::formula::Field::Name)?;
                        let physical = p
                            .schema
                            .iter()
                            .find(|c| c.name == parent_name)
                            .and_then(|c| c.physical.as_ref());
                        if physical.is_some_and(|v| {
                            v.table
                                == e.value(crate::formula::Field::Identity)["table"]
                                    .as_str()
                                    .unwrap_or("")
                                && v.column
                                    == e.value(crate::formula::Field::Identity)["column"]
                                        .as_str()
                                        .unwrap_or("")
                        }) {
                            for c in p.schema {
                                if c.physical.is_some_and(|v| {
                                    v.table
                                        == e.value(crate::formula::Field::Target)["table"]
                                            .as_str()
                                            .unwrap_or("")
                                        && v.column
                                            == e.value(crate::formula::Field::Target)["column"]
                                                .as_str()
                                                .unwrap_or("")
                                }) {
                                    names.insert(c.name);
                                }
                            }
                        }
                    }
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
fn is_expression_field(tag: &str, key: &str) -> bool {
    match key {
        "value" => tag != "literal",
        "key" => tag == "metric_relation",
        "parameter" => tag == "range_contains",
        _ => true,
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
            Expression::Field { plan, name, .. } => {
                let alias = r.context.get(plan).ok_or_else(|| {
                    format!(
                        "SQL renderer has no scope for field {} from plan {}",
                        name.as_str(),
                        *plan
                    )
                })?;
                let name=if name==KEY {
                    FACT.into()
                } else if name==FACT {
                    self.plan(*plan)?.identity.ok_or("logical fact has no bound identity")?
                }else{name.clone()};
                format!("{}.{}", quote(alias), quote(&name))
            }
            Expression::Null { .. } => "NULL".into(),
            Expression::Literal { value, meta, .. } => {
                if meta.nonfinite.unwrap_or(false) {
                    return Err("SQL literals must be finite numbers".into());
                }
                literal(value)?
            }
            Expression::Parameter { name, .. } => format!(":{}", name.as_str()),
            Expression::Binary {
                left,
                right,
                operator,
                ..
            }
            | Expression::Compare {
                left,
                right,
                operator,
                ..
            }
            | Expression::Boolean {
                left,
                right,
                operator,
                ..
            } => format!(
                "({} {} {})",
                self.render(*left, r)?,
                operator.as_str(),
                self.render(*right, r)?
            ),
            Expression::Unary {
                operator, operand, ..
            } => format!("({} {})", operator.as_str(), self.render(*operand, r)?),
            Expression::Call { .. } => self.call(&e, r)?,
            Expression::Coalesce { arguments, .. } => {
                let values = self.render_list(arguments.clone(), r)?;
                format!("COALESCE({})", values.join(", "))
            }
            Expression::Case {
                branches, default, ..
            } => {
                let mut parts = vec!["CASE".into()];
                for b in branches {
                    parts.push(format!(
                        "WHEN {} THEN {}",
                        self.render(b.when, r)?,
                        self.render(b.then_value, r)?
                    ));
                }
                parts.push(format!("ELSE {}", self.render(*default, r)?));
                parts.push("END".into());
                parts.join(" ")
            }
            Expression::In {
                value,
                candidates,
                meta,
                ..
            } => {
                let ids = candidates.clone();
                if ids.is_empty() {
                    return Ok("FALSE".into());
                }
                let values = self.render_list(ids.clone(), r)?;
                let value = self.render(*value, r)?;
                if ids.len() == 1 && self.expr(ids[0])?.tag() == "parameter" {
                    let kind = if meta.value_kind.as_deref().unwrap_or("").is_empty() {
                        "string"
                    } else {
                        meta.value_kind.as_deref().unwrap_or("")
                    };
                    let target = if kind == "number" {
                        "DOUBLE"
                    } else {
                        sql_type(kind)?
                    };
                    format!("({value} IN (SELECT CAST(value AS {target}) FROM TABLE(FLATTEN(INPUT => PARSE_JSON({})))))",values[0])
                } else {
                    format!("({value} IN ({}))", values.join(", "))
                }
            }
            Expression::InQuery {
                value,
                candidate,
                candidate_source,
                ..
            } => {
                let source: Source = serde_json::from_value(
                    serde_json::to_value(candidate_source)
                        .map_err(|e| crate::CoreError::Invalid(e.to_string()))?,
                )
                .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
                let (value, candidate) = self.fact_keys(*value, *candidate, &source)?;
                let entries = vec![Entry { name: "__value".into(), expression: candidate }];
                let sql = self.compile_entries(entries, source)?;
                let candidates = self.cte(&sql, Some("candidates"));
                format!(
                    "({} IN (SELECT \"__value\" FROM {candidates}))",
                    self.render(value, r)?
                )
            }
            Expression::NullCheck { value, meta, .. } => {
                let value_id = *value;
                let value = self.render(*value, r)?;
                let check = format!(
                    "({value} IS {}NULL)",
                    if meta.negated.unwrap_or(false) {
                        "NOT "
                    } else {
                        ""
                    }
                );
                if r.dimension_filter && meta.negated.unwrap_or(false) {
                    if let Some(flag) = r.input_grouping.get(&self.key(value_id)?) {
                        format!("({flag} = 1 OR {check})")
                    } else {
                        check
                    }
                } else {
                    check
                }
            }
            Expression::RangeContains {
                value, parameter, ..
            } => {
                let parameter = self.expr(*parameter)?;
                let Expression::Parameter { name, .. } = parameter else {
                    return Err("range parameter must be a parameter expression".into());
                };
                let value = self.render(*value, r)?;
                format!("COALESCE((({value} >= :{name}_from) AND ({value} < :{name}_to)), FALSE)")
            }
            Expression::Property { .. } => self.property(id, &e, r)?,
            Expression::Relation { .. } => self.relation(&e, r)?,
            Expression::MetricRelation { .. } => self.metric_relation(id, &e, r)?,
            Expression::Aggregate {
                metric, name, meta, ..
            } => {
                let value = self.render(*metric, r)?;
                match name.as_str() {
                    "uniq" => format!("NULLIF(COUNT(DISTINCT {value}), 0)"),
                    "count" => format!("NULLIF(COUNT({value}), 0)"),
                    "sum" if meta.metric_type.as_deref().unwrap_or("") == "boolean" => {
                        format!("SUM(CASE {value} WHEN TRUE THEN 1 WHEN FALSE THEN 0 END)")
                    }
                    "min" | "max" if meta.metric_type.as_deref() == Some("boolean") => {
                        let op = name.to_ascii_uppercase();
                        format!("CASE {op}(CASE {value} WHEN TRUE THEN 1 WHEN FALSE THEN 0 END) WHEN 1 THEN TRUE WHEN 0 THEN FALSE END")
                    }
                    name => format!("{}({value})", name.to_ascii_uppercase()),
                }
            }
            Expression::Window {
                metric,
                name,
                arguments,
                partition_by,
                order_by,
                ..
            } => {
                let mut args = if name.as_str() == "row_number" {
                    Vec::new()
                } else {
                    vec![self.render(*metric, r)?]
                };
                args.extend(self.render_list(arguments.clone(), r)?);
                let mut clauses = Vec::new();
                if !partition_by.clone().is_empty() {
                    let mut values = Vec::new();
                    for value in partition_by.clone() {
                        let key = self.fact_key(value)?.unwrap_or(value);
                        values.push(self.render(key, r)?);
                        if let Some(flag) = r.partition_grouping.get(&self.key(value)?) {
                            values.push(flag.clone());
                        }
                    }
                    clauses.push(format!("PARTITION BY {}", values.join(", ")));
                }
                if !order_by.clone().is_empty() {
                    clauses.push(format!(
                        "ORDER BY {}",
                        self.render_list(order_by.clone(), r)?.join(", ")
                    ));
                }
                format!(
                    "{}({}) OVER ({})",
                    name.as_str().to_ascii_uppercase(),
                    args.join(", "),
                    clauses.join(" ")
                )
            }
            Expression::GroupingFlag { value, .. } => {
                if let Some(flag) = r.input_grouping.get(&self.key(*value)?) {
                    flag.clone()
                } else {
                    format!("GROUPING({})", self.render(*value, r)?)
                }
            }
            Expression::Cube { value, .. } => self.render(*value, r)?,
            Expression::Top { .. } => self.top(&e, r, false)?,
            Expression::ValueUnion { alternatives, .. } => format!(
                "COALESCE({})",
                self.render_list(alternatives.clone(), r)?.join(", ")
            ),
            Expression::Pair { .. }
            | Expression::Record { .. }
            | Expression::Result { .. }
            | Expression::Struct { .. }
            | Expression::Unused { .. }
            | Expression::Group { .. } => {
                return Err(format!("unsupported SQL expression tag {}", e.tag()).into())
            }
        })
    }
    fn render_list(&mut self, ids: Vec<Id>, r: &mut Renderer) -> Result<Vec<String>> {
        ids.into_iter().map(|id| self.render(id, r)).collect()
    }
    fn call(&mut self, e: &Expression, r: &mut Renderer) -> Result<String> {
        let name = e.text(crate::formula::Field::Name)?;
        let operands = e.ids(crate::formula::Field::Arguments);
        if name == TOP_KEY {
            let top = self.expr(*operands.first().ok_or("missing ranked expression")?)?;
            return self.top(&top, r, true);
        }
        if matches!(name, EXACT_KEY | KEYED_VALUE) {
            let value = *operands.first().ok_or("missing value for logical fact key")?;
            let value = if name == EXACT_KEY {
                self.fact_key(value)?.unwrap_or(value)
            } else {
                value
            };
            return self.render(value, r);
        }
        let args = self.render_list(operands, r)?;
        let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
        Ok(match name {
            "cast_string" | "cast_number" | "cast_boolean" | "cast_date" | "cast_time"
            | "cast_timestamp" => format!(
                "CAST({} AS {})",
                arg(0),
                match name {
                    "cast_string" => "VARCHAR",
                    "cast_number" => "NUMBER",
                    "cast_boolean" => "BOOLEAN",
                    "cast_date" => "DATE",
                    "cast_time" => "TIME",
                    _ => "TIMESTAMP_TZ",
                }
            ),
            "to_number" if args.len() == 1 => format!("TO_DOUBLE({})", arg(0)),
            "to_timestamp" => format!("TO_TIMESTAMP_TZ({})", args.join(", ")),
            "convert_timezone" => format!("CONVERT_TIMEZONE({}, {})", arg(1), arg(0)),
            "tuple" => format!("ARRAY_CONSTRUCT({})", args.join(", ")),
            KEY => format!("CASE WHEN {} IS NOT NULL THEN ARRAY_CONSTRUCT({}, {}) END", arg(1), arg(0), arg(1)),
            "compact_tuple" => format!("ARRAY_CONSTRUCT_COMPACT({})", args.join(", ")),
            "utc_date" => format!(
                "TO_TIMESTAMP_TZ(TO_CHAR({}, 'YYYY-MM-DD') || ' 00:00:00 +00:00')",
                arg(0)
            ),
            "utc_week" => {
                let utc = format!("CONVERT_TIMEZONE('UTC', {})", arg(0));
                format!("CAST(DATEADD('day', 1 - DAYOFWEEKISO({utc}), DATE_TRUNC('day', {utc})) AS DATE)")
            }
            "add_elapsed_seconds" => format!(
                "DATEADD('nanosecond', {} * 1000000000, CONVERT_TIMEZONE('UTC', {}))",
                arg(1),
                arg(0)
            ),
            "add_calendar_months" => format!(
                "DATEADD('month', {}, CONVERT_TIMEZONE('UTC', {}))",
                arg(1),
                arg(0)
            ),
            "elapsed_seconds" => format!(
                "(DATEDIFF('nanosecond', {}, {}) / 1000000000.0)",
                arg(1),
                arg(0)
            ),
            _ if name.starts_with("tuple_left_") || name.starts_with("tuple_right_") || name.starts_with("tuple_element_") => {
                let (index, kind) = if let Some(kind) = name.strip_prefix("tuple_left_") {
                    ("0".into(), kind)
                } else if let Some(kind) = name.strip_prefix("tuple_element_") {
                    (arg(1), kind)
                } else {
                    ("1".into(), name.strip_prefix("tuple_right_").unwrap())
                };
                let value = format!("GET({}, {index})", arg(0));
                let target = match kind {
                    "string" => Some("VARCHAR"),
                    "number" => Some("DOUBLE"),
                    "boolean" => Some("BOOLEAN"),
                    "datetime" => Some("TIMESTAMP_TZ"),
                    "date" => Some("DATE"),
                    "time" => Some("TIME"),
                    _ => None,
                };
                target
                    .map(|t| format!("CAST({value} AS {t})"))
                    .unwrap_or(value)
            }
            _ if name.starts_with("utc_period_") || name.starts_with("period_") => {
                let (unit, value) = if let Some(unit) = name.strip_prefix("utc_period_") {
                    (unit, format!("CONVERT_TIMEZONE('UTC', {})", arg(0)))
                } else {
                    (&name[7..], arg(0))
                };
                let truncated = format!("DATE_TRUNC({}, {value})", literal(&json!(unit))?);
                if matches!(unit, "year" | "quarter" | "month" | "week" | "day") {
                    format!("CAST({truncated} AS DATE)")
                } else {
                    truncated
                }
            }
            _ if name.starts_with("datediff_") => format!(
                "DATEDIFF({}, {}, {})",
                literal(&json!(&name[9..]))?,
                arg(1),
                arg(0)
            ),
            _ => format!("{}({})", name.to_ascii_uppercase(), args.join(", ")),
        })
    }
    fn property(&mut self, id: Id, e: &Expression, r: &mut Renderer) -> Result<String> {
        let field_name = e.text(crate::formula::Field::Name)?;
        let parent = self.expr(e.id(crate::formula::Field::Parent)?)?;
        if parent.tag() == "field" {
            if let Some(name) = self.local_property(id, parent.id(crate::formula::Field::Plan)?)? {
                let alias = r
                    .context
                    .get(&parent.id(crate::formula::Field::Plan)?)
                    .ok_or("semantic property is outside the SQL scope")?;
                return Ok(format!("{}.{}", quote(alias), quote(&name)));
            }
        }
        if e.meta().target_plan.is_none() {
            return Err(format!(
                "semantic property {} has no declared base model",
                e.text(crate::formula::Field::Name)?
            )
            .into());
        }
        let plan = self.plan(e.id(crate::formula::Field::TargetPlan)?)?;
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
                plan.name,
                e.text(crate::formula::Field::Name)?
            )
            .into());
        }
        if !plan.schema.iter().any(|c| c.name == field_name) {
            return Err(format!(
                "semantic property {}.{} has no row realization",
                plan.name,
                e.text(crate::formula::Field::Name)?
            )
            .into());
        }
        let parent = e.id(crate::formula::Field::Parent)?;
        let typed = if has_fact_domain(&plan) {
            self.fact_key(parent)?
        } else {
            None
        };
        let rendered = self.render(typed.unwrap_or(parent), r)?;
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
            fields.insert(e.text(crate::formula::Field::Name)?.into());
            Ok(format!(
                "{}.{}",
                quote(alias),
                quote(e.text(crate::formula::Field::Name)?)
            ))
        } else {
            Err("invalid semantic join".into())
        }
    }
    fn relation(&mut self, e: &Expression, r: &mut Renderer) -> Result<String> {
        let parent = self.expr(e.id(crate::formula::Field::Parent)?)?;
        let identity: Physical =
            serde_json::from_value(e.value(crate::formula::Field::Identity).clone())
                .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
        let target: Physical =
            serde_json::from_value(e.value(crate::formula::Field::Target).clone())
                .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
        if parent.tag() == "field" {
            if let Some(alias) = r.context.get(&parent.id(crate::formula::Field::Plan)?) {
                let p = self.plan(parent.id(crate::formula::Field::Plan)?)?;
                let parent_name = parent.text(crate::formula::Field::Name)?;
                let physical = p
                    .schema
                    .iter()
                    .find(|c| c.name == parent_name)
                    .and_then(|c| c.physical.as_ref());
                if physical
                    .is_some_and(|v| v.table == identity.table && v.column == identity.column)
                {
                    if let Some(column) = p.schema.iter().find(|c| {
                        c.physical
                            .as_ref()
                            .is_some_and(|v| v.table == target.table && v.column == target.column)
                    }) {
                        return Ok(format!("{}.{}", quote(alias), quote(&column.name)));
                    }
                }
            }
        }
        let parent = self.render(e.id(crate::formula::Field::Parent)?, r)?;
        let key = format!("{parent}->{}:{}", target.table, identity.column);
        let alias = if let Some(alias) = r.join_by_key.get(&key) {
            alias.clone()
        } else {
            let base = target
                .source_name
                .as_deref()
                .unwrap_or(&target.table)
                .rsplit('.')
                .next()
                .unwrap_or("relation");
            let alias = format!("{}_{}", label(base), r.joins.len() + 1);
            r.join_by_key.insert(key, alias.clone());
            r.joins.push(Join::Sql(format!(
                "LEFT JOIN {} AS {} ON {parent} = {}.{}",
                qualified(&target.table),
                quote(&alias),
                quote(&alias),
                quote(&identity.column)
            )));
            alias
        };
        Ok(format!("{}.{}", quote(&alias), quote(&target.column)))
    }
    fn metric_relation(&mut self, id: Id, e: &Expression, r: &mut Renderer) -> Result<String> {
        let source: Source = serde_json::from_value(e.value(crate::formula::Field::ValueSource).clone())
            .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
        let parent = e.id(crate::formula::Field::Parent)?;
        let key_expression = e.id(crate::formula::Field::Key)?;
        let (parent, key_expression) = if e.text(crate::formula::Field::Asof)?.is_empty() {
            self.fact_keys(parent, key_expression, &source)?
        } else {
            (parent, key_expression)
        };
        let parent = self.render(parent, r)?;
        let key = format!("{parent}->{}", self.key(id)?);
        let alias = if let Some(alias) = r.join_by_key.get(&key) {
            alias.clone()
        } else {
            let name = if e.text(crate::formula::Field::Name)?.is_empty() {
                "metric"
            } else {
                e.text(crate::formula::Field::Name)?
            };
            let alias = format!("{}_{}", label(name), r.joins.len() + 1);
            r.join_by_key.insert(key, alias.clone());
            let entries = vec![
                Entry {
                    name: "__key".into(),
                    expression: key_expression,
                },
                Entry {
                    name: "__value".into(),
                    expression: e.id(crate::formula::Field::Value)?,
                },
            ];
            let plan = self
                .source_plan(&source)
                .ok_or("computed metric relation has no source plan")?;
            let (outer, inner) = self.levels(&entries)?;
            let window = matches!(
                self.expr(e.id(crate::formula::Field::Value)?)?,
                Expression::Window { .. }
            );
            let mut sql = if window || outer.is_empty() && inner.is_empty() {
                self.compile_entries(entries, source)?
            } else if inner.is_empty() {
                self.flat(entries, plan, outer, false)?
            } else {
                self.nested(entries, plan, outer, inner, false)?
            };
            let asof = e.text(crate::formula::Field::Asof)?;
            if !asof.is_empty() {
                sql=format!("SELECT \"__key\", \"__value\", LEAD(\"__key\") OVER (ORDER BY \"__key\") AS \"__next\", ROW_NUMBER() OVER (ORDER BY \"__key\") AS \"__position\"\nFROM {}\nWHERE \"__key\" IS NOT NULL AND \"__value\" IS NOT NULL",self.cte(&sql,Some("asof_values")));
            }
            let target = format!("{}.", quote(&alias));
            let condition = if asof.is_empty() {
                format!("{parent} = {target}\"__key\"")
            } else {
                format!("{parent} IS NOT NULL AND ({parent} >= {target}\"__key\"{}) AND ({parent} < {target}\"__next\" OR {target}\"__next\" IS NULL)",if asof=="next"{format!(" OR {target}\"__position\" = 1")}else{String::new()})
            };
            r.joins.push(Join::Sql(format!(
                "LEFT JOIN {} AS {} ON {condition}",
                self.cte(&sql, Some(name)),
                quote(&alias)
            )));
            alias
        };
        Ok(format!("{}.\"__value\"", quote(&alias)))
    }
    fn top(&mut self, e: &Expression, r: &mut Renderer, project_key: bool) -> Result<String> {
        let source: Source =
            serde_json::from_value(e.value(crate::formula::Field::InputSource).clone())
                .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
        let plan = source.plan().ok_or("top dimension has no row plan")?;
        let value = e.id(crate::formula::Field::Value)?;
        let key = self.fact_key(value)?.unwrap_or(value);
        let wanted = self.required(
            &[value, key, e.id(crate::formula::Field::By)?],
            plan,
        )?;
        let input = self.compile_plan(plan, Some(wanted))?;
        let alias = self.alias(plan, "top");
        let mut inner = Renderer::at(plan, alias.clone());
        let carrier = self.render(value, &mut inner)?;
        let exact = self.render(key, &mut inner)?;
        let by = self.render(e.id(crate::formula::Field::By)?, &mut inner)?;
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
            format!("LIMIT {}", e.value(crate::formula::Field::Limit)),
        ]);
        let candidates = self.cte(&lines.join("\n"), Some("top"));
        let exact = self.render(key, r)?;
        let joined = format!("top:{candidates}:{exact}");
        let matched = if let Some(m) = r.join_by_key.get(&joined) {
            m.clone()
        } else {
            let m = format!("__top_match_{}", r.joins.len() + 1);
            r.join_by_key.insert(joined, m.clone());
            r.joins.push(Join::Sql(format!(
                "LEFT JOIN {candidates} AS {} ON {exact} = {}.\"__value\"",
                quote(&m),
                quote(&m)
            )));
            m
        };
        let other = e.id(crate::formula::Field::Other)?;
        let (selected, other) = if project_key {
            (exact, self.fact_key(other)?.unwrap_or(other))
        } else {
            (self.render(value, r)?, other)
        };
        Ok(format!(
            "CASE WHEN {}.\"__value\" IS NOT NULL THEN {selected} ELSE {} END",
            quote(&matched),
            self.render(other, r)?
        ))
    }
}

#[cfg(test)]
#[test]
fn sql_rejects_cyclic_expression_graphs() {
    let graph = serde_json::from_value(json!({
        "version":1,"source":{"tag":"plan","id":1},"plans":[
            {"id":1,"tag":"values","name":"Anchor","schema":[{"name":"id","kind":"number"}],"rows":[{"id":1}]}
        ],
        "expressions":{"nodes":{"1":{"tag":"unary","operator":"NOT","operand":1}},"next":2},
        "entries":[{"name":"value","expression":1}]
    })).unwrap();
    assert!(compile_graph(graph).unwrap_err().to_string().contains("cyclic"));
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CompiledQuery {
    pub dialect: String,
    pub sql: String,
    pub parameters: Vec<Value>,
    pub grouping: Option<Value>,
}

pub(crate) fn compile_graph(graph: Graph) -> Result<CompiledQuery> {
    let mut compiler = Compiler::new(graph)?;
    let sql = if let Some(plan) = compiler.graph.row_plan {
        compiler.compile_plan(plan, None)?
    } else {
        compiler.compile_entries(
            compiler.graph.entries.clone(),
            compiler.graph.source.clone(),
        )?
    };
    let parameters = compiler.parameters()?;
    Ok(CompiledQuery {
        dialect: "snowflake".into(),
        sql: compiler.finish(sql),
        parameters,
        grouping: compiler.graph.grouping,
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
        // A terminal implementation read has one execution-local row numbering
        // for this request. Different projections must share its complete CTE.
        let required=if matches!(p.tag.as_str(),"table"|"values") && p.identity.as_deref()==Some("__typeql_read_identity") {None}else{required};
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
                if p.name.is_empty() { &p.tag } else { &p.name }
            )
            .into());
        }
        let sql = {
            match p.tag.as_str() {
                "result" | "cube" => {
                    let entries = selected
                        .iter()
                        .map(|c| {
                            Ok(Entry {
                                name: c.name.clone(),
                                expression: c.expression.ok_or("result field has no expression")?,
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let source = p.result_source.clone().ok_or("result plan has no source")?;
                    if p.tag == "cube" {
                        self.compile_cube_rows(entries, source)?
                    } else {
                        self.compile_entries(entries, source)?
                    }
                }
                "cross" => {
                    let left = p.left.ok_or("cross plan has no left input")?;
                    let right = p.right.ok_or("cross plan has no right input")?;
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
                "values" => {
                    let mut rows = Vec::new();
                    for (index, row) in p.rows.iter().enumerate() {
                        let mut columns = Vec::new();
                        for c in &selected {
                            if c.name=="__typeql_read_identity" && c.physical.is_none() {
                                columns.push(format!("ARRAY_CONSTRUCT({}, {}) AS {}",literal(&json!(p.fact_domain))?,index+1,quote(&c.name)));
                                continue;
                            }
                            let value = row.get(&c.name).unwrap_or(&Value::Null);
                            let value = if value.is_null()
                                || matches!(c.kind.as_str(), "date" | "datetime" | "time")
                            {
                                format!("CAST({} AS {})", literal(value)?, sql_type(&c.kind)?)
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
                                sql_type(&c.kind)?,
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
                "model" => {
                    return Err(format!(
                    "logical dimension {} requires an explicit physical binding",
                    p.name
                )
                    .into())
                }
                "table" => {
                    let alias = label(&p.name);
                    let mut columns = Vec::new();
                    for c in &selected {
                        if c.name=="__typeql_read_identity" && c.physical.is_none() {
                            columns.push(format!("ARRAY_CONSTRUCT({}, ROW_NUMBER() OVER (ORDER BY NULL)) AS {}",literal(&json!(p.fact_domain))?,quote(&c.name)));
                            continue;
                        }
                        let physical = c
                            .physical
                            .as_ref()
                            .ok_or("table field has no physical column")?;
                        columns.push(format!(
                            "{}.{} AS {}",
                            quote(&alias),
                            quote(&physical.column),
                            quote(&c.name)
                        ));
                    }
                    if columns.is_empty() {
                        columns.push("1 AS \"__row\"".into());
                    }
                    format!(
                        "SELECT\n  {}\nFROM {} AS {}",
                        columns.join(",\n  "),
                        qualified(p.table.as_deref().ok_or("table plan has no address")?),
                        quote(&alias)
                    )
                }
                "filter" => {
                    let input = p.input.ok_or("filter has no input")?;
                    let mut wanted = self.required(&p.conditions, input)?;
                    wanted.extend(names.iter().cloned());
                    let sql = self.compile_plan(input, Some(wanted))?;
                    let alias = self.alias(input, "p");
                    let mut renderer = Renderer::at(input, alias.clone());
                    let mut columns = selected
                        .iter()
                        .map(|c| {
                            format!("{}.{} AS {}", quote(&alias), quote(&c.name), quote(&c.name))
                        })
                        .collect::<Vec<_>>();
                    if columns.is_empty() {
                        columns.push("1 AS \"__row\"".into());
                    }
                    let (mut conditions, mut windows) = (Vec::new(), Vec::new());
                    for condition in &p.conditions {
                        let is_window = self.contains(*condition, "window")?;
                        let rendered = self.render(*condition, &mut renderer)?;
                        if is_window {
                            windows.push(rendered);
                        } else {
                            conditions.push(rendered);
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
                "project" => {
                    let input = p.input.ok_or("projection has no input")?;
                    let expressions = selected
                        .iter()
                        .filter_map(|c| c.expression)
                        .collect::<Vec<_>>();
                    let mut wanted = self.required(&expressions, input)?;
                    wanted.extend(self.required(&p.conditions,input)?);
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
                    let mut conditions=Vec::new();let mut windows=Vec::new();
                    for condition in &p.conditions {let rendered=self.render(*condition,&mut renderer)?;if self.contains(*condition,"window")? {windows.push(rendered)}else{conditions.push(rendered)}}
                    let mut tail=Vec::new();if !conditions.is_empty(){tail.push(format!("WHERE {}",conditions.join(" AND ")));}if !windows.is_empty(){tail.push(format!("QUALIFY {}",windows.join(" AND ")));}
                    self.select(columns, sql, &alias, &renderer, tail)?
                }
                "union" => self.compile_fact_union(&p, &selected, false)?,
                tag => return Err(format!("unsupported row plan {tag}").into()),
            }
        };
        self.compiling.remove(&cache);
        self.plan_sql.insert(cache, sql.clone());
        self.sql_names
            .insert(sql.clone(), if p.name.is_empty() { p.tag } else { p.name });
        Ok(sql)
    }
    fn levels(&mut self, entries: &[Entry]) -> Result<(Vec<Id>, Vec<Id>)> {
        let mut aggregates = Vec::new();
        for entry in entries {
            let mut nodes = Vec::new();
            self.walk(entry.expression, &mut nodes)?;
            for id in nodes {
                if self.expr(id)?.tag() == "aggregate" {
                    aggregates.push(id);
                }
            }
        }
        let aggregates = self.unique(aggregates)?;
        let mut nested = HashSet::new();
        for id in &aggregates {
            let mut nodes = Vec::new();
            self.walk(
                self.expr(*id)?.id(crate::formula::Field::Metric)?,
                &mut nodes,
            )?;
            for id in nodes {
                if self.expr(id)?.tag() == "aggregate" {
                    nested.insert(self.key(id)?);
                }
            }
        }
        let (mut outer, mut inner) = (Vec::new(), Vec::new());
        for id in aggregates {
            let contains = self.contains(
                self.expr(id)?.id(crate::formula::Field::Metric)?,
                "aggregate",
            )?;
            if nested.contains(&self.key(id)?) {
                if contains {
                    return Err("more than two aggregation levels are not supported".into());
                }
                inner.push(id);
            } else {
                outer.push(id);
            }
        }
        if !inner.is_empty() {
            for id in &outer {
                if !self.contains(
                    self.expr(*id)?.id(crate::formula::Field::Metric)?,
                    "aggregate",
                )? {
                    return Err(
                        "mixing raw and nested aggregation levels in one result is ambiguous"
                            .into(),
                    );
                }
            }
        }
        Ok((outer, inner))
    }
    fn dimensions(&mut self, aggregates: &[Id]) -> Result<Vec<Id>> {
        let mut values = Vec::new();
        for id in aggregates {
            values.extend(self.expr(*id)?.ids(crate::formula::Field::Dimensions));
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
            let mut conjuncts = vec![predicate];
            while let Some(predicate) = conjuncts.pop() {
                if let Expression::Boolean { operator: crate::formula::Operator::And, left, right, .. } = self.expr(predicate)? {
                    conjuncts.extend([right, left]);
                    continue;
                }
                if seen.insert(self.key(predicate)?) {
                    let aggregate = self.contains(predicate, "aggregate")?;
                    r.dimension_filter = !aggregate;
                    let sql = self.render(predicate, r)?;
                    r.dimension_filter = false;
                    if aggregate { having.push(sql); } else { predicates.push(sql); }
                }
            }
        }
        if !predicates.is_empty() {
            tail.push(format!("WHERE {}", predicates.join(" AND ")));
        }
        if !dimensions.is_empty() {
            let mut groups = Vec::new();
            let mut rolled = Vec::new();
            for id in dimensions {
                if self.expr(*id)?.tag() == "cube" {
                    rolled.push(self.render(*id, r)?);
                } else {
                    groups.extend(self.grouping_terms(*id, r)?);
                }
            }
            if !rolled.is_empty() {
                groups.push(format!("CUBE({})", rolled.join(", ")));
            }
            tail.push(format!("GROUP BY {}", groups.join(", ")));
        }
        if !having.is_empty() {
            tail.push(format!("HAVING {}", having.join(" AND ")));
        }
        Ok(tail)
    }
    fn grouped_projections(&mut self, entries: &[Entry], mut dimensions: Vec<Id>) -> Result<Vec<Id>> {
        if dimensions.is_empty() {
            return Ok(dimensions);
        }
        let mut keys = HashSet::new();
        for dimension in &dimensions {
            if self.expr(*dimension)?.tag() == "cube" {
                return Ok(dimensions);
            }
            keys.insert(self.key(*dimension)?);
        }
        let mut visited = HashSet::new();
        let mut added = HashSet::new();
        let mut pending = entries.iter().rev().map(|entry| entry.expression).collect::<Vec<_>>();
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            match self.expr(id)? {
                Expression::Aggregate { .. } => (),
                Expression::MetricRelation { parent, .. } | Expression::Property { parent, .. }
                    if keys.contains(&self.key(parent)?) => {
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
    fn flat(
        &mut self,
        entries: Vec<Entry>,
        plan: Id,
        aggregates: Vec<Id>,
        export: bool,
    ) -> Result<String> {
        let mut expressions = entries.iter().map(|e| e.expression).collect::<Vec<_>>();
        for id in &aggregates {
            let e = self.expr(*id)?;
            expressions.extend(e.ids(crate::formula::Field::Dimensions));
            if let Some(filter) = e.meta().dimension_filter {
                expressions.push(filter);
            }
        }
        let wanted = self.required(&expressions, plan)?;
        let input = self.compile_plan(plan, Some(wanted))?;
        let alias = self.alias(plan, "q");
        let mut renderer = Renderer::at(plan, alias.clone());
        let dimensions = self.dimensions(&aggregates)?;
        for id in &dimensions {
            let e = self.expr(*id)?;
            if e.tag() == "cube" {
                let flag = format!(
                    "GROUPING({})",
                    self.render(e.id(crate::formula::Field::Value)?, &mut renderer)?
                );
                renderer
                    .partition_grouping
                    .insert(self.key(*id)?, flag.clone());
                renderer
                    .partition_grouping
                    .insert(self.key(e.id(crate::formula::Field::Value)?)?, flag);
            }
        }
        let mut columns = Vec::new();
        for e in &entries {
            columns.push(format!(
                "{} AS {}",
                self.render(e.expression, &mut renderer)?,
                quote(&e.name)
            ));
        }
        if export {
            for (index, id) in dimensions.iter().enumerate() {
                if self.expr(*id)?.tag() == "cube" {
                    let name = format!("__typeql_grouping_{}", index + 1);
                    if entries.iter().any(|e| e.name == name) {
                        return Err(format!("reserved grouping column {name}").into());
                    }
                    columns.push(format!(
                        "{} AS {}",
                        renderer
                            .partition_grouping
                            .get(&self.key(*id)?)
                            .ok_or("missing grouping flag")?,
                        quote(&name)
                    ));
                }
            }
        }
        if columns.is_empty() {
            columns.push("1 AS \"__row\"".into());
        }
        let dimensions = self.grouped_projections(&entries, dimensions)?;
        let tail = self.tail(&dimensions, &mut renderer, &aggregates)?;
        self.select(columns, input, &alias, &renderer, tail)
    }
    fn nested(
        &mut self,
        entries: Vec<Entry>,
        plan: Id,
        outer: Vec<Id>,
        inner: Vec<Id>,
        export: bool,
    ) -> Result<String> {
        let wanted = self.required(
            &entries.iter().map(|e| e.expression).collect::<Vec<_>>(),
            plan,
        )?;
        let input = self.compile_plan(plan, Some(wanted))?;
        let alias = self.alias(plan, "q");
        let mut r = Renderer::at(plan, alias.clone());
        let dimensions = self.dimensions(&inner)?;
        let mut columns = Vec::new();
        let mut projected = Vec::new();
        let mut flags = HashMap::new();
        for (index, id) in dimensions.iter().enumerate() {
            let name = format!("__dim_{}", index + 1);
            columns.push(format!("{} AS {}", self.render(*id, &mut r)?, quote(&name)));
            projected.push((*id, name));
            if let Some(key) = self.fact_key(*id)? {
                let name = format!("__dim_key_{}", index + 1);
                columns.push(format!("{} AS {}", self.render(key, &mut r)?, quote(&name)));
                projected.push((key, name));
            }
            let e = self.expr(*id)?;
            if e.tag() == "cube" {
                let flag = format!("__grouping_{}", index + 1);
                columns.push(format!(
                    "GROUPING({}) AS {}",
                    self.render(e.id(crate::formula::Field::Value)?, &mut r)?,
                    quote(&flag)
                ));
                flags.insert(self.key(*id)?, flag);
            }
        }
        for (index, id) in inner.iter().enumerate() {
            let name = format!("__agg_{}", index + 1);
            columns.push(format!("{} AS {}", self.render(*id, &mut r)?, quote(&name)));
            projected.push((*id, name));
        }
        let tail = self.tail(&dimensions, &mut r, &inner)?;
        let sql = self.select(columns, input, &alias, &r, tail)?;
        let level = "__level_1";
        let mut r = Renderer::default();
        for (id, name) in projected {
            let key = self.key(id)?;
            r.overrides
                .insert(key.clone(), format!("{}.{}", quote(level), quote(&name)));
            if let Some(flag) = flags.get(&key) {
                let reference = format!("{}.{}", quote(level), quote(flag));
                r.partition_grouping.insert(key, reference.clone());
                r.partition_grouping.insert(
                    self.key(self.expr(id)?.id(crate::formula::Field::Value)?)?,
                    reference,
                );
            }
        }
        r.input_grouping = r.partition_grouping.clone();
        let mut columns = Vec::new();
        for e in &entries {
            columns.push(format!(
                "{} AS {}",
                self.render(e.expression, &mut r)?,
                quote(&e.name)
            ));
        }
        let mut groups = Vec::new();
        for (index, id) in self.dimensions(&outer)?.iter().enumerate() {
            let key = self.key(*id)?;
            let e = self.expr(*id)?;
            if export && e.tag() == "cube" {
                let name = format!("__typeql_grouping_{}", index + 1);
                if entries.iter().any(|e| e.name == name) {
                    return Err(format!("reserved grouping column {name}").into());
                }
                let reference = if let Some(flag) = r.partition_grouping.get(&key) {
                    flag.clone()
                } else {
                    format!("GROUPING({})", self.render(*id, &mut r)?)
                };
                columns.push(format!("{reference} AS {}", quote(&name)));
            }
            if let Some(flag) = flags.get(&key) {
                groups.push(self.render(*id, &mut r)?);
                groups.push(format!("{}.{}", quote(level), quote(flag)));
            } else {
                if e.tag() == "cube" {
                    groups.push(format!("CUBE({})", self.render(*id, &mut r)?));
                } else {
                    groups.extend(self.grouping_terms(*id, &mut r)?);
                }
            }
        }
        let mut tail = self.tail(&[], &mut r, &outer)?;
        if !groups.is_empty() {
            let index = tail.iter().position(|clause| clause.starts_with("HAVING ")).unwrap_or(tail.len());
            tail.insert(index, format!("GROUP BY {}", groups.join(", ")));
        }
        self.select(columns, sql, level, &r, tail)
    }
    fn compile_entries(&mut self, entries: Vec<Entry>, source: Source) -> Result<String> {
        let plan = self
            .source_plan(&source)
            .ok_or("SQL query requires at least one physical or constructed source")?;
        let (mut outer, inner) = self.levels(&entries)?;
        let group = source.grouping();
        if source.dimension_filter.is_some() || (outer.is_empty() && group.is_some()) {
            let mut data = BTreeMap::new();
            data.insert("dimensions".into(), json!(group.map_or(source.dimensions.as_slice(), |group| &group.dimensions)));
            if let Some(filter) = source.dimension_filter {
                data.insert("dimension_filter".into(), json!(filter));
            }
            let id = self.graph.expressions.add(Expression::new("group", data))?;
            outer.push(id);
        }
        if inner.is_empty() {
            self.flat(entries, plan, outer, self.graph.export_grouping)
        } else {
            self.nested(entries, plan, outer, inner, self.graph.export_grouping)
        }
    }
    fn compile_cube_rows(&mut self, mut entries: Vec<Entry>, source: Source) -> Result<String> {
        // Keep the no-axis group even when the filtered input is empty and
        // the population has no selected observation metrics.
        let metric = self.graph.expressions.add(Expression::Literal {
            meta: Default::default(), value: 1.into(),
        })?;
        let expression = self.graph.expressions.add(Expression::Aggregate {
            meta: crate::formula::Metadata { dimension_filter: source.dimension_filter, ..Default::default() },
            name: "count".into(), metric, dimensions: source.dimensions.clone(), metric_source: None,
        })?;
        entries.push(Entry { name: "__typeql_group_exists".into(), expression });
        self.compile_entries(entries, source)
    }
    fn parameters(&mut self) -> Result<Vec<Value>> {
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
        if let Some(plan) = self.graph.row_plan.or(self.graph.source.plan()) {
            let required = self.required(&expressions, plan)?;
            self.parameter_plan(plan, Some(required), &mut collector)?;
        }
        Ok(collector.ordered)
    }
    fn parameter_expression(&mut self, id: Id, c: &mut Parameters) -> Result<()> {
        let mut nodes = Vec::new();
        self.walk(id, &mut nodes)?;
        for id in nodes {
            let e = self.expr(id)?;
            match e.tag() {
                "parameter" => c.add(e.text(crate::formula::Field::Name)?, &e, "value")?,
                "aggregate" => {
                    if let Some(predicate) = e.meta().dimension_filter {
                        self.parameter_expression(predicate, c)?;
                    }
                }
                "range_contains" => {
                    let parameter = self.expr(e.id(crate::formula::Field::Parameter)?)?;
                    c.add(
                        &format!("{}_from", parameter.text(crate::formula::Field::Name)?),
                        &parameter,
                        "range_start",
                    )?;
                    c.add(
                        &format!("{}_to", parameter.text(crate::formula::Field::Name)?),
                        &parameter,
                        "range_end",
                    )?;
                }
                "in" => {
                    let ids = e.ids(crate::formula::Field::Candidates);
                    if ids.len() == 1 {
                        let p = self.expr(ids[0])?;
                        if p.tag() == "parameter" {
                            c.add(p.text(crate::formula::Field::Name)?, &p, "set")?;
                        }
                    }
                }
                "in_query" => {
                    self.parameter_expression(e.id(crate::formula::Field::Candidate)?, c)?;
                    let s: Source = serde_json::from_value(
                        e.value(crate::formula::Field::CandidateSource).clone(),
                    )
                    .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
                    if let Some(plan) = s.plan() {
                        let wanted =
                            self.required(&[e.id(crate::formula::Field::Candidate)?], plan)?;
                        self.parameter_plan(plan, Some(wanted), c)?;
                    }
                }
                "metric_relation" => {
                    self.parameter_expression(e.id(crate::formula::Field::Key)?, c)?;
                    self.parameter_expression(e.id(crate::formula::Field::Value)?, c)?;
                    let s: Source =
                        serde_json::from_value(e.value(crate::formula::Field::ValueSource).clone())
                            .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
                    if let Some(plan) = s.plan() {
                        let wanted = self.required(
                            &[
                                e.id(crate::formula::Field::Key)?,
                                e.id(crate::formula::Field::Value)?,
                            ],
                            plan,
                        )?;
                        self.parameter_plan(plan, Some(wanted), c)?;
                    }
                }
                "top" => {
                    let s: Source =
                        serde_json::from_value(e.value(crate::formula::Field::InputSource).clone())
                            .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
                    if let Some(plan) = s.plan() {
                        let wanted = self.required(
                            &[
                                e.id(crate::formula::Field::Value)?,
                                e.id(crate::formula::Field::By)?,
                            ],
                            plan,
                        )?;
                        self.parameter_plan(plan, Some(wanted), c)?;
                    }
                }
                "property" => {
                    let parent = self.expr(e.id(crate::formula::Field::Parent)?)?;
                    let local = parent.tag() == "field"
                        && self
                            .local_property(id, parent.id(crate::formula::Field::Plan)?)?
                            .is_some();
                    if let Some(target) = e.meta().target_plan.filter(|_| !local) {
                        let plan = self.plan(target)?;
                        let mut names =
                            BTreeSet::from([e.text(crate::formula::Field::Name)?.into()]);
                        if let Some(identity) = plan.identity {
                            names.insert(identity);
                        }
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
        if self.fact_dependencies.contains_key(&id) {
            if let Some(source) = &p.result_source {
                for expression in source
                    .dimensions
                    .iter()
                    .chain(source.dimension_filter.iter())
                {
                    self.parameter_expression(*expression, c)?;
                }
            }
        }
        let mut expressions = Vec::new();
        for column in selected {
            if let Some(expr) = column.expression {
                expressions.push(expr);
                self.parameter_expression(expr, c)?;
            }
        }
        for condition in p.conditions {
            expressions.push(condition);
            self.parameter_expression(condition, c)?;
        }
        for input in [p.left, p.right].into_iter().flatten() {
            let wanted = self.required(&expressions, input)?;
            self.parameter_plan(input, Some(wanted), c)?;
        }
        if let Some(input) = p.input {
            let mut wanted = self.required(&expressions, input)?;
            if p.tag == "filter" {
                wanted.extend(names.iter().cloned());
            }
            self.parameter_plan(input, Some(wanted), c)?;
        }
        for branch in p.branches {
            self.parameter_plan(branch, Some(names.iter().cloned().collect()), c)?;
        }
        Ok(())
    }
}
struct Parameters {
    ordered: Vec<Value>,
    by_name: HashMap<String, Value>,
    visited: HashSet<(Id, String)>,
}
impl Parameters {
    fn add(&mut self, name: &str, p: &Expression, role: &str) -> Result<()> {
        let mut item = json!({"name":name,"binding":format!(":{name}"),"value_type":p.value(crate::formula::Field::ValueType),"role":role,"parameter":p.text(crate::formula::Field::Name)?});
        if !p.value(crate::formula::Field::Description).is_null() {
            item["description"] = p.value(crate::formula::Field::Description).clone();
        }
        if role == "set" {
            item["encoding"] = json!("json_array");
        }
        if let Some(previous) = self.by_name.get(name) {
            if previous["value_type"] != item["value_type"]
                || previous["description"] != item["description"]
                || previous["role"] != item["role"]
            {
                return Err(format!("parameter {name} has conflicting declarations").into());
            }
            return Ok(());
        }
        self.by_name.insert(name.into(), item.clone());
        self.ordered.push(item);
        Ok(())
    }
}
