//! SQL lowering over a closed graph, with plan IDs for sources and semantic targets.
use crate::formula::{Aggregate, ExpressionKind, Operator, Window};
use crate::model::{CubeCast, CubeProjection, FactDomain, StorageKind};
use crate::operations::{ScalarCall, SqlSyntax};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod facts;
use facts::{has_fact_domain, FactLabel, FACT, KEY};

type Id = usize;
type Result<T> = std::result::Result<T, crate::CoreError>;

pub use crate::formula::Expression;
pub use crate::model::{Column, Physical, Plan, Relation, Source};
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
    pub row_plan: Option<Id>,
    pub export_grouping: bool,
    pub grouping: Option<Grouping>,
}

pub fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
pub fn qualified(value: &str) -> String {
    value.split('.').map(quote).collect::<Vec<_>>().join(".")
}
fn cube_projection(row: &str, index: usize, projection: CubeProjection) -> String {
    let role = format!("GET({row}, {})", index + 1);
    match projection {
        CubeProjection::RawValue => format!("GET({role}, 1)"),
        CubeProjection::Key => format!("GET({role}, 2)"),
        CubeProjection::Grouping => format!("CAST(GET({role}, 0) AS DOUBLE)"),
        CubeProjection::Value { cast, rolled, .. } => {
            let carrier = format!("GET({role}, 1)");
            let carrier = cast
                .sql()
                .map_or(carrier.clone(), |cast| format!("CAST({carrier} AS {cast})"));
            if rolled {
                format!(
                    "CASE WHEN (CAST(GET({role}, 0) AS DOUBLE) = 0) THEN {carrier} ELSE NULL END"
                )
            } else {
                carrier
            }
        }
    }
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
    overrides: HashMap<usize, String>,
    partition_grouping: HashMap<usize, String>,
    input_grouping: HashMap<usize, String>,
    input_filters: HashSet<usize>,
    dimension_filter: bool,
}

#[derive(PartialEq, Eq, Hash)]
struct AggregateStageKey {
    input: Option<Box<Source>>,
    dimensions: Vec<usize>,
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
    fact_domains: HashMap<FactLabel, String>,
    fact_dependencies: HashMap<Id, BTreeSet<String>>,
    unit_plan: Option<Id>,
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
            unit_plan: None,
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
        let Expression { mut meta, kind } = self.expr(id)?;
        let kind = kind.try_map_refs(&mut |child| self.key(child), &mut Ok, &mut Ok)?;
        // Origin and nominal fact identity do not change the rendered carrier.
        meta.origin = None;
        meta.fact_domain = None;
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
        if let Some(formula) = column.and_then(|column| column.formula.or(column.expression)) {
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
            if let Some(expr) = column.expression.or(column.formula) {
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
    fn required(&mut self, expressions: &[Id], plan: Id) -> Result<BTreeSet<String>> {
        let mut names = BTreeSet::new();
        for expression in expressions {
            let mut nodes = Vec::new();
            self.walk(*expression, &mut nodes)?;
            for id in nodes {
                match self.expr(id)?.kind {
                    ExpressionKind::Field {
                        plan: field_plan,
                        name,
                    } if field_plan == plan => {
                        let column = match name.as_str() {
                            KEY => FACT.into(),
                            FACT => {
                                let population = self.plan(plan)?;
                                if matches!(population.plan, Plan::Union { .. }) {
                                    names.insert(FACT.into());
                                }
                                population
                                    .identity
                                    .ok_or("logical fact has no bound identity")?
                            }
                            _ => name,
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
                let (left, right) = self.comparison_keys(*left, *right)?;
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
                kind: ExpressionKind::Coalesce { arguments, .. },
                ..
            } => {
                let values = self.render_list(arguments.clone(), r)?;
                format!("COALESCE({})", values.join(", "))
            }
            Expression {
                kind:
                    ExpressionKind::Case {
                        branches, default, ..
                    },
                ..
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
                    let kind = meta.value_kind.unwrap_or(StorageKind::String);
                    let target = if kind == StorageKind::Number {
                        "DOUBLE"
                    } else {
                        sql_type(kind)?
                    };
                    format!("({value} IN (SELECT CAST(value AS {target}) FROM TABLE(FLATTEN(INPUT => PARSE_JSON({})))))",values[0])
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
                let (value, candidate) = self.fact_keys(*value, *candidate, source)?;
                let entries = vec![Entry {
                    name: "__value".into(),
                    expression: candidate,
                }];
                let sql = self.compile_entries(entries, source.clone())?;
                let candidates = self.cte(&sql, Some("candidates"));
                format!(
                    "({} IN (SELECT \"__value\" FROM {candidates}))",
                    self.render(value, r)?
                )
            }
            Expression {
                meta,
                kind: ExpressionKind::NullCheck { value, .. },
            } => {
                let value_id = *value;
                let value = self.render(*value, r)?;
                let check = format!(
                    "({value} IS {}NULL)",
                    if meta.negated { "NOT " } else { "" }
                );
                if r.dimension_filter && meta.negated {
                    if let Some(flag) = r.input_grouping.get(&self.key(value_id)?) {
                        format!("({flag} = 1 OR {check})")
                    } else {
                        check
                    }
                } else {
                    check
                }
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
                    name.sql(),
                    args.join(", "),
                    clauses.join(" ")
                )
            }
            Expression {
                kind: ExpressionKind::GroupingFlag { value, .. },
                ..
            } => {
                if let Some(flag) = r.input_grouping.get(&self.key(*value)?) {
                    flag.clone()
                } else {
                    format!("GROUPING({})", self.render(*value, r)?)
                }
            }
            Expression {
                kind: ExpressionKind::Cube { value },
                ..
            } => self.render(*value, r)?,
            Expression {
                kind:
                    ExpressionKind::CubeAxis {
                        row,
                        index,
                        projection,
                    },
                ..
            } => {
                let row = self.render(*row, r)?;
                cube_projection(&row, *index, *projection)
            }
            Expression {
                kind: ExpressionKind::CubeLevel { row, roles },
                ..
            } => {
                let row = self.render(*row, r)?;
                let mut arguments = Vec::with_capacity(roles.len());
                for (index, role) in roles.iter().enumerate() {
                    let value = literal(&role.name.as_str().into())?;
                    arguments.push(if role.rolled {
                        let bit = cube_projection(&row, index, CubeProjection::Grouping);
                        format!("CASE WHEN ({bit} = 0) THEN {value} ELSE NULL END")
                    } else {
                        value
                    });
                }
                format!("ARRAY_CONSTRUCT_COMPACT({})", arguments.join(", "))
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
                kind: ExpressionKind::Pair { .. },
                ..
            }
            | Expression {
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
        let args = self.render_list(operands.clone(), r)?;
        let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
        let syntax = ScalarCall::from_name(name).map_or(SqlSyntax::Function, ScalarCall::syntax);
        Ok(match syntax {
            SqlSyntax::Cast(target) => format!("CAST({} AS {target})", arg(0)),
            SqlSyntax::Number if args.len() == 1 => format!("TO_DOUBLE({})", arg(0)),
            SqlSyntax::Timestamp => format!("TO_TIMESTAMP_TZ({})", args.join(", ")),
            SqlSyntax::ConvertTimezone => format!("CONVERT_TIMEZONE({}, {})", arg(1), arg(0)),
            SqlSyntax::Tuple => format!("ARRAY_CONSTRUCT({})", args.join(", ")),
            SqlSyntax::FactKey => format!(
                "CASE WHEN {} IS NOT NULL THEN ARRAY_CONSTRUCT({}, {}) END",
                arg(1),
                arg(0),
                arg(1)
            ),
            SqlSyntax::CompactTuple => format!("ARRAY_CONSTRUCT_COMPACT({})", args.join(", ")),
            SqlSyntax::UtcDate => format!(
                "TO_TIMESTAMP_TZ(TO_CHAR({}, 'YYYY-MM-DD') || ' 00:00:00 +00:00')",
                arg(0)
            ),
            SqlSyntax::UtcWeek => {
                let utc = format!("CONVERT_TIMEZONE('UTC', {})", arg(0));
                format!("CAST(DATEADD('day', 1 - DAYOFWEEKISO({utc}), DATE_TRUNC('day', {utc})) AS DATE)")
            }
            SqlSyntax::AddSeconds => format!(
                "DATEADD('nanosecond', {} * 1000000000, CONVERT_TIMEZONE('UTC', {}))",
                arg(1),
                arg(0)
            ),
            SqlSyntax::AddMonths => format!(
                "DATEADD('month', {}, CONVERT_TIMEZONE('UTC', {}))",
                arg(1),
                arg(0)
            ),
            SqlSyntax::ElapsedSeconds => format!(
                "(DATEDIFF('nanosecond', {}, {}) / 1000000000.0)",
                arg(1),
                arg(0)
            ),
            _ if name.starts_with("tuple_left_")
                || name.starts_with("tuple_right_")
                || name.starts_with("tuple_element_") =>
            {
                let (index, kind) = if let Some(kind) = name.strip_prefix("tuple_left_") {
                    ("0".into(), kind)
                } else if let Some(kind) = name.strip_prefix("tuple_element_") {
                    (arg(1), kind)
                } else {
                    ("1".into(), name.strip_prefix("tuple_right_").unwrap())
                };
                let value = format!("GET({}, {index})", arg(0));
                let target = crate::storage_kind::StorageKind::from_name(kind)
                    .and_then(|kind| CubeCast::from_storage(kind).sql());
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
                arg(1),
                arg(0)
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
        let rendered = self.render(typed.unwrap_or(*parent), r)?;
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
    fn metric_relation(&mut self, id: Id, e: &Expression, r: &mut Renderer) -> Result<String> {
        let Expression {
            meta,
            kind:
                ExpressionKind::MetricRelation {
                    parent,
                    key,
                    value,
                    value_source,
                },
        } = e
        else {
            return Err("expected a computed metric relation".into());
        };
        let asof = meta.asof;
        let source = value_source.as_ref();
        let (parent, key_expression) = if asof.is_none() {
            self.fact_keys(*parent, *key, source)?
        } else {
            (*parent, *key)
        };
        let parent = self.render(parent, r)?;
        let key = format!("{parent}->{}", self.key(id)?);
        let alias = if let Some(alias) = r.join_by_key.get(&key) {
            alias.clone()
        } else {
            let name = meta
                .name
                .as_deref()
                .filter(|name| !name.is_empty())
                .unwrap_or("metric");
            let alias = format!("{}_{}", label(name), r.joins.len() + 1);
            r.join_by_key.insert(key, alias.clone());
            let entries = vec![
                Entry {
                    name: "__key".into(),
                    expression: key_expression,
                },
                Entry {
                    name: "__value".into(),
                    expression: *value,
                },
            ];
            let plan = self
                .source_plan(&source)
                .ok_or("computed metric relation has no source plan")?;
            let aggregates = self.aggregates(entries.iter().map(|entry| entry.expression))?;
            let window = matches!(
                self.expr(*value)?,
                Expression {
                    kind: ExpressionKind::Window { .. },
                    ..
                }
            );
            let mut sql = if window || aggregates.is_empty() {
                self.compile_entries(entries, source.clone())?
            } else {
                self.aggregate_stages(entries, plan, aggregates, false, Some(&source))?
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
            alias
        };
        Ok(format!("{}.\"__value\"", quote(&alias)))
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
        let other = *other;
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
    let mut expressions = crate::formula::Expressions::standalone();
    let expression = expressions
        .add(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Unary {
                operator: Operator::Not,
                operand: 1,
            },
        })
        .unwrap();
    let graph = Graph {
        expressions,
        plans: vec![],
        entries: vec![Entry {
            name: "value".into(),
            expression,
        }],
        source: Source::Unit,
        row_plan: None,
        export_grouping: false,
        grouping: None,
    };
    assert!(compile_graph(graph)
        .unwrap_err()
        .to_string()
        .contains("cyclic"));
}

#[cfg(test)]
#[test]
fn mixed_fact_comparison_does_not_fall_back_to_raw_carriers() {
    use crate::formula::Branch;
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};

    for operator in [Operator::Equal, Operator::NotEqual] {
        for swap_operands in [false, true] {
            let mut expressions = crate::formula::Expressions::standalone();
            let mut add = |kind, fact_domain| {
                expressions
                    .add(Expression {
                        meta: crate::formula::Metadata {
                            fact_domain,
                            ..Default::default()
                        },
                        kind,
                    })
                    .unwrap()
            };
            let user = add(
                ExpressionKind::Literal { value: "shared".into() },
                Some(FactDomain::Nominal(BaseIdentity::Declared(NominalDeclKey {
                    namespace: "fixture".into(),
                    name: "User".into(),
                }))),
            );
            let raw = add(ExpressionKind::Literal { value: "shared".into() }, None);
            let yes = add(ExpressionKind::Literal { value: true.into() }, None);
            let mixed = add(
                ExpressionKind::Case {
                    branches: vec![Branch { when: yes, then_value: user }],
                    default: raw,
                },
                None,
            );
            let (left, right) = if swap_operands { (raw, mixed) } else { (mixed, raw) };
            let expression = add(ExpressionKind::Compare { left, right, operator }, None);
            let graph = Graph {
                expressions,
                plans: vec![],
                entries: vec![Entry { name: "result".into(), expression }],
                source: Source::Unit,
                row_plan: None,
                export_grouping: false,
                grouping: None,
            };
            assert_eq!(
                compile_graph(graph).unwrap_err().to_string(),
                "cannot compare a fact with an untyped value"
            );
        }
    }
}

#[cfg(test)]
#[test]
fn aggregate_stage_diagnostics_distinguish_incompatible_keys_from_missing_planner_state() {
    use crate::CoreError;

    let mut compiler = Compiler::new(Graph {
        expressions: crate::formula::Expressions::standalone(),
        plans: vec![],
        entries: vec![],
        source: Source::Unit,
        row_plan: None,
        export_grouping: false,
        grouping: None,
    });
    let mut add = |kind| {
        compiler
            .graph
            .expressions
            .add(Expression {
                kind,
                meta: Default::default(),
            })
            .unwrap()
    };
    let key = add(ExpressionKind::Literal { value: 1.into() });
    let other_key = add(ExpressionKind::Literal { value: 2.into() });
    let cube = add(ExpressionKind::Cube { value: key });
    let mut aggregate = |dimension| {
        add(ExpressionKind::Aggregate {
            name: Aggregate::Count,
            metric: key,
            dimensions: vec![dimension],
            metric_source: None,
        })
    };
    let first = aggregate(key);
    let other = aggregate(other_key);
    let rolled = aggregate(cube);
    let population = |dimension| Source::Group {
        input: Box::new(Source::Unit),
        dimensions: vec![dimension],
        dimension_filter: None,
        key: None,
    };
    let mut join = |left, right, source: Option<&Source>| {
        compiler
            .join_aggregate_branches(vec![], 0, vec![vec![left], vec![right]], source, true)
            .unwrap_err()
    };
    assert_eq!(
        join(first, other, Some(&population(key))),
        CoreError::Invalid("aggregate branches have no common result keys".into())
    );
    assert_eq!(
        join(first, first, None),
        CoreError::Internal("aggregate branches lack a result population".into())
    );
    assert_eq!(
        join(first, first, Some(&Source::Unit)),
        CoreError::Internal("aggregate branches lack a grouped result population".into())
    );
    assert_eq!(
        join(first, first, Some(&population(other_key))),
        CoreError::Invalid("aggregate branches have no proven common group identity".into())
    );
    assert_eq!(
        join(rolled, rolled, Some(&population(cube))),
        CoreError::Invalid("aggregate branches need a common ordinary grouping".into())
    );
    let mut renderer = Renderer::default();
    assert_eq!(
        compiler
            .aggregate_columns(&[], &[cube], &mut renderer, true)
            .unwrap_err(),
        CoreError::Internal("missing grouping flag".into())
    );
    let reserved = Entry {
        name: "__typeql_grouping_1".into(),
        expression: key,
    };
    assert_eq!(
        compiler
            .aggregate_columns(&[reserved], &[cube], &mut renderer, true)
            .unwrap_err(),
        CoreError::Invalid("reserved grouping column __typeql_grouping_1".into())
    );
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Grouping {
    pub cube: CubeGrouping,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CubeGrouping {
    pub schema: String,
    pub axes: Vec<CubeGroupingAxis>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CubeGroupingAxis {
    pub role: String,
    pub key: String,
    pub grouping: Option<String>,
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
    pub grouping: Option<Grouping>,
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
    let mut compiler = Compiler::new(graph);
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
        let required = if matches!(p.plan, Plan::Table { .. } | Plan::Values { .. })
            && p.identity.as_deref() == Some(crate::model::READ_IDENTITY)
        {
            None
        } else {
            required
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
        let sql = {
            match &p.plan {
                Plan::Result { result_source } | Plan::Image { result_source } | Plan::Cube { result_source } => {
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
                    if matches!(p.plan, Plan::Cube { .. }) {
                        self.compile_cube_rows(entries, source)?
                    } else {
                        self.compile_entries(entries, source)?
                    }
                }
                Plan::Cross { left, right } => {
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
                    let alias = label(&p.name);
                    let mut columns = Vec::new();
                    for c in &selected {
                        if c.name == crate::model::READ_IDENTITY && c.physical.is_none() {
                            columns.push(format!(
                                "ARRAY_CONSTRUCT({}, ROW_NUMBER() OVER (ORDER BY NULL)) AS {}",
                                physical_read_label(&p)?,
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
                        qualified(table),
                        quote(&alias)
                    )
                }
                Plan::Filter {
                    input,
                    conditions: predicates,
                } => {
                    let input = *input;
                    let mut wanted = self.required(predicates, input)?;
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
                    for condition in predicates {
                        let is_window = self.contains(*condition, |node| {
                            matches!(node, ExpressionKind::Window { .. })
                        })?;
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
        self.sql_names.insert(
            sql.clone(),
            if p.name.is_empty() {
                p.plan.name().into()
            } else {
                p.name
            },
        );
        Ok(sql)
    }
    fn group_dimensions(&self, id: Id) -> Result<Vec<Id>> {
        match self.expr(id)?.kind {
            ExpressionKind::Aggregate { dimensions, .. } | ExpressionKind::Group { dimensions } => {
                Ok(dimensions)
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
                dimensions,
                metric_source,
                ..
            } = self.expr(*id)?.kind
            {
                inputs.push(metric);
                inputs.extend(dimensions);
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
                    dimensions: group.dimensions().to_vec(),
                },
            })?;
            aggregates.push(id);
        }
        Ok((aggregates, population))
    }
    fn dimensions(&mut self, aggregates: &[Id]) -> Result<Vec<Id>> {
        let mut values = Vec::new();
        for id in aggregates {
            values.extend(self.group_dimensions(*id)?);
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
                    r.dimension_filter = !aggregate;
                    let sql = self.render(predicate, r)?;
                    r.dimension_filter = false;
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
            let mut rolled = Vec::new();
            for id in dimensions {
                if matches!(self.expr(*id)?.kind, ExpressionKind::Cube { .. }) {
                    let value = self.render(*id, r)?;
                    if let Some(flag) = r.input_grouping.get(&self.key(*id)?) {
                        groups.push(value);
                        groups.push(flag.clone());
                    } else {
                        rolled.push(value);
                    }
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
            if matches!(self.expr(*dimension)?.kind, ExpressionKind::Cube { .. }) {
                return Ok(dimensions);
            }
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
                } if keys.contains(&self.key(parent)?) => {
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
    fn aggregate_branches(&mut self, aggregates: &[Id]) -> Result<Vec<Vec<Id>>> {
        let mut indexes = HashMap::new();
        let mut branches: Vec<Vec<Id>> = Vec::new();
        for id in aggregates {
            let expr = self.expr(*id)?;
            let ExpressionKind::Aggregate {
                metric_source,
                dimensions,
                ..
            } = expr.kind
            else {
                continue;
            };
            let dimensions = self.dimension_keys(&dimensions)?;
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
                dimensions,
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

    fn dimension_keys(&mut self, dimensions: &[Id]) -> Result<Vec<usize>> {
        dimensions.iter().map(|id| self.key(*id)).collect()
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
        export: bool,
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
                if matches!(self.expr(*id)?.kind, ExpressionKind::Cube { .. }) {
                    return Err("aggregate branches need a common ordinary grouping".into());
                }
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
            let sql = self.aggregate_stages(values, branch_plan, branch, false, None)?;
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
        let columns = self.aggregate_columns(&entries, &dimensions, &mut renderer, export)?;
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
        export: bool,
        population: Option<&Source>,
    ) -> Result<String> {
        let branches = self.aggregate_branches(&aggregates)?;
        if branches.len() > 1 {
            return self.join_aggregate_branches(entries, plan, branches, population, export);
        }
        let dimensions = self.dimensions(&aggregates)?;
        for node in self.stage_nodes(entries.iter().map(|entry| entry.expression))? {
            if matches!(self.expr(node)?.kind, ExpressionKind::Window { .. })
                && !self.aggregates(self.children(node)?)?.is_empty()
            {
                let (input, mut renderer) =
                    self.aggregate_input_stage(plan, aggregates, population)?;
                let columns =
                    self.aggregate_columns(&entries, &dimensions, &mut renderer, export)?;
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
            let input = self.compile_plan(plan, Some(wanted))?;
            let alias = self.alias(plan, "q");
            let renderer = Renderer::at(plan, alias.clone());
            (input, alias, renderer)
        } else {
            let (input, renderer) =
                self.aggregate_input_stage(plan, dependencies, input_population.as_ref())?;
            (input, "__aggregate_input".into(), renderer)
        };
        for id in &dimensions {
            if let ExpressionKind::Cube { value } = self.expr(*id)?.kind {
                let key = self.key(*id)?;
                let flag = match renderer.input_grouping.get(&key) {
                    Some(flag) => flag.clone(),
                    None => format!("GROUPING({})", self.render(value, &mut renderer)?),
                };
                renderer.partition_grouping.insert(key, flag.clone());
                renderer.partition_grouping.insert(self.key(value)?, flag);
            }
        }
        let columns = self.aggregate_columns(&entries, &dimensions, &mut renderer, export)?;
        let dimensions = self.grouped_projections(&entries, dimensions)?;
        let tail = self.tail(&dimensions, &mut renderer, &aggregates)?;
        self.select(columns, input, &alias, &renderer, tail)
    }

    fn aggregate_columns(
        &mut self,
        entries: &[Entry],
        dimensions: &[Id],
        renderer: &mut Renderer,
        export: bool,
    ) -> Result<Vec<String>> {
        let mut columns = Vec::new();
        for entry in entries {
            columns.push(format!(
                "{} AS {}",
                self.render(entry.expression, renderer)?,
                quote(&entry.name)
            ));
        }
        if export {
            for (index, id) in dimensions.iter().enumerate() {
                if matches!(self.expr(*id)?.kind, ExpressionKind::Cube { .. }) {
                    let name = format!("__typeql_grouping_{}", index + 1);
                    if entries.iter().any(|entry| entry.name == name) {
                        return Err(format!("reserved grouping column {name}").into());
                    }
                    columns.push(format!(
                        "{} AS {}",
                        renderer
                            .partition_grouping
                            .get(&self.key(*id)?)
                            .ok_or_else(|| {
                                crate::CoreError::Internal("missing grouping flag".into())
                            })?,
                        quote(&name)
                    ));
                }
            }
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
            if let ExpressionKind::Cube { value } = self.expr(id)?.kind {
                let flag = format!(
                    "{alias}.{}",
                    quote(&format!("__typeql_grouping_{}", index + 1))
                );
                renderer.input_grouping.insert(key, flag.clone());
                renderer.input_grouping.insert(self.key(value)?, flag);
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
        renderer.partition_grouping = renderer.input_grouping.clone();
        let input = self.aggregate_stages(entries, plan, aggregates, true, population)?;
        Ok((input, renderer))
    }
    fn compile_entries(&mut self, entries: Vec<Entry>, source: Source) -> Result<String> {
        let plan = self
            .source_plan(&source)
            .ok_or("SQL query requires at least one physical or constructed source")?;
        let mut outer = self.aggregates(entries.iter().map(|entry| entry.expression))?;
        let group = source.grouping();
        if source.dimension_filter().is_some() || (outer.is_empty() && group.is_some()) {
            let dimensions = group.map_or(source.dimensions(), Source::dimensions);
            let id = self.graph.expressions.add(Expression {
                meta: crate::formula::Metadata {
                    dimension_filter: source.dimension_filter(),
                    ..Default::default()
                },
                kind: ExpressionKind::Group {
                    dimensions: dimensions.to_vec(),
                },
            })?;
            outer.push(id);
        }
        self.aggregate_stages(
            entries,
            plan,
            outer,
            self.graph.export_grouping,
            Some(&source),
        )
    }
    fn compile_cube_rows(&mut self, mut entries: Vec<Entry>, source: Source) -> Result<String> {
        // Keep the no-axis group even when the filtered input is empty and
        // the population has no selected observation metrics.
        let metric = self.graph.expressions.add(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Literal { value: 1.into() },
        })?;
        let expression = self.graph.expressions.add(Expression {
            meta: crate::formula::Metadata {
                dimension_filter: source.dimension_filter(),
                ..Default::default()
            },
            kind: ExpressionKind::Aggregate {
                name: Aggregate::Count,
                metric,
                dimensions: source.dimensions().to_vec(),
                metric_source: None,
            },
        })?;
        entries.push(Entry {
            name: "__typeql_group_exists".into(),
            expression,
        });
        self.compile_entries(entries, source)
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
        if let Some(plan) = self.graph.row_plan {
            self.parameter_plan(plan, None, &mut collector)?;
        } else {
            let source = self.graph.source.clone();
            self.parameter_source(&source, expressions, &mut collector)?;
        }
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
        let passthrough = matches!(p.plan, Plan::Filter { .. });
        match p.plan {
            Plan::Result { result_source } | Plan::Image { result_source } | Plan::Cube { result_source } => {
                self.parameter_source(&result_source, expressions, c)?;
            }
            Plan::Filter { input, conditions } | Plan::Project { input, conditions } => {
                for condition in conditions {
                    expressions.push(condition);
                    self.parameter_expression(condition, c)?;
                }
                let mut wanted = self.required(&expressions, input)?;
                if passthrough {
                    wanted.extend(names.iter().cloned());
                }
                self.parameter_plan(input, Some(wanted), c)?;
            }
            Plan::Cross { left, right } => {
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
