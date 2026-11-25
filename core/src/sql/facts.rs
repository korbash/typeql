//! Set union operates on facts, independently of the visible projection.
//! Carry an exact (not hashed) identity through views, then remove repeated
//! occurrences before any consumer can count, aggregate or navigate the union.
use super::*;
use crate::formula::ExpressionKind;

pub(super) use crate::model::{FACT_IDENTITY as FACT, FACT_KEY as KEY};
const COUNT: &str = "__typeql_fact_variants";

fn tuple_role_tag(roles: &[&str]) -> String {
    // Role names are validated identifiers and cannot contain commas.
    format!("tuple roles {}", roles.join(","))
}

pub(super) fn has_fact_domain(plan: &Relation) -> bool {
    matches!(
        plan.fact_domain.as_ref(),
        Some(FactDomain::Nominal(_) | FactDomain::PhysicalRead(_))
    )
}

fn fact_field(plan: Id) -> Expression {
    Expression {
        meta: Default::default(),
        kind: ExpressionKind::Field {
            plan,
            name: KEY.into(),
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyShape {
    Null,
    Scalar(StorageKind),
    Array,
    Variant,
}

impl KeyShape {
    fn scalar(kind: StorageKind) -> Self {
        match kind {
            StorageKind::Null => Self::Null,
            StorageKind::Any => Self::Variant,
            kind => Self::Scalar(kind),
        }
    }

    fn common(self, other: Self) -> Self {
        match (self, other) {
            (Self::Null, shape) | (shape, Self::Null) => shape,
            (Self::Scalar(StorageKind::Unknown), shape @ Self::Scalar(_))
            | (shape @ Self::Scalar(_), Self::Scalar(StorageKind::Unknown)) => shape,
            (left, right) if left == right => left,
            _ => Self::Variant,
        }
    }
}

impl Compiler {
    /// Build the key of a typed fact without changing its projected value.
    pub(super) fn fact_key(&mut self, id: Id) -> Result<Option<Id>> {
        let expression = self.expr(id)?;
        let expression = match expression {
            Expression {
                kind: ExpressionKind::Top { value, .. },
                ..
            } if self.fact_key(value)?.is_some() => Expression {
                meta: Default::default(),
                kind: ExpressionKind::TopKey { ranked: id },
            },
            Expression {
                kind: ExpressionKind::Unit {},
                ..
            } => return Ok(Some(id)),
            Expression {
                kind: ExpressionKind::KeyedValue { key, .. },
                ..
            } => return Ok(Some(key)),
            Expression {
                kind: ExpressionKind::Call { name, arguments },
                ..
            } if name.starts_with("tuple_left_keyed_")
                || name.starts_with("tuple_right_keyed_") =>
            {
                let Some(key) = self.fact_key(arguments[0])? else {
                    return Ok(None);
                };
                let side = if name.starts_with("tuple_left_") {
                    "left"
                } else {
                    "right"
                };
                Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Call {
                        name: format!("tuple_{side}_any"),
                        arguments: vec![key],
                    },
                }
            }
            Expression {
                meta,
                kind:
                    ExpressionKind::Call {
                        name,
                        mut arguments,
                    },
            } if name == "tuple" => {
                let mut typed = false;
                if let Some(fields) = &meta.named_fields {
                    let roles = fields
                        .iter()
                        .map(|field| field.name.as_str())
                        .collect::<Vec<_>>();
                    arguments.push(self.graph.expressions.add(Expression {
                        meta: Default::default(),
                        kind: ExpressionKind::Literal {
                            value: tuple_role_tag(&roles).into(),
                        },
                    })?);
                    typed = true;
                }
                for value in &mut arguments {
                    if let Some(key) = self.fact_key(*value)? {
                        *value = key;
                        typed = true;
                    }
                }
                if !typed {
                    return Ok(None);
                }
                Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Call { name, arguments },
                }
            }
            Expression {
                kind: ExpressionKind::Field { plan, name, .. },
                ..
            } if name == FACT => {
                let population = self.plan(plan)?;
                let exact = match &population.plan {
                    Plan::Cross { .. } | Plan::Union { .. } => true,
                    Plan::Image { result_source } => {
                        let [key] = result_source.dimensions() else {
                            return Err("image must have one key".into());
                        };
                        self.fact_key(*key)?.is_some()
                    }
                    _ => false,
                };
                if exact {
                    fact_field(plan)
                } else if population.identity.as_deref() == Some(crate::model::FACT_VALUE_IDENTITY)
                {
                    // A recovered image is identified by its rebuilt key,
                    // typed exactly as the computed image's key.
                    let identity = self.graph.expressions.add(Expression {
                        meta: Default::default(),
                        kind: ExpressionKind::Field {
                            plan,
                            name: crate::model::FACT_VALUE_IDENTITY.into(),
                        },
                    })?;
                    return self.column_fact_key(plan, crate::model::FACT_VALUE_IDENTITY, identity);
                } else if has_fact_domain(&population) {
                    return Ok(Some(self.tag_fact(id, population.fact_domain.unwrap())?));
                } else {
                    return Ok(None);
                }
            }
            Expression {
                kind: ExpressionKind::Field { plan, name, .. },
                ..
            } => {
                return self.column_fact_key(plan, &name, id);
            }
            Expression {
                meta,
                kind: ExpressionKind::Property { name, .. },
            } => {
                return match meta.target_plan {
                    Some(plan) => self.column_fact_key(plan, &name, id),
                    None => Ok(None),
                };
            }
            Expression {
                mut meta,
                kind:
                    ExpressionKind::Case {
                        mut branches,
                        mut default,
                    },
            } => {
                let mut typed = false;
                for branch in &mut branches {
                    if let Some(key) = self.fact_key(branch.then_value)? {
                        typed |= branch.then_value != key;
                        branch.then_value = key;
                    }
                }
                if let Some(key) = self.fact_key(default)? {
                    typed |= default != key;
                    default = key;
                }
                if !typed {
                    return Ok(None);
                }
                let values = branches.iter().map(|b| b.then_value).chain([default]);
                meta.value_kind = self.variant_key_kind(values)?;
                Expression {
                    meta,
                    kind: ExpressionKind::Case { branches, default },
                }
            }
            Expression {
                meta,
                kind:
                    ExpressionKind::MetricRelation {
                        parent,
                        key,
                        value,
                        value_source,
                    },
            } => {
                let original = value;
                let Some(value) = self.fact_key(value)? else {
                    return Ok(None);
                };
                // A value tagged after the lookup: the value and its fact key
                // share one join.
                if let ExpressionKind::Call { name, arguments } = self.expr(value)?.kind {
                    if name == KEY && arguments.get(1) == Some(&original) {
                        return Ok(Some(self.graph.expressions.add(Expression {
                            meta: Default::default(),
                            kind: ExpressionKind::Call {
                                name,
                                arguments: vec![arguments[0], id],
                            },
                        })?));
                    }
                }
                Expression {
                    meta,
                    kind: ExpressionKind::MetricRelation {
                        parent,
                        key,
                        value,
                        value_source,
                    },
                }
            }
            Expression {
                mut meta,
                kind: ExpressionKind::Coalesce { ref arguments },
            } => {
                let keys = arguments
                    .iter()
                    .map(|id| self.fact_key(*id))
                    .collect::<Result<Vec<_>>>()?;
                if keys
                    .iter()
                    .zip(arguments)
                    .all(|(key, value)| key.unwrap_or(*value) == *value)
                {
                    return Ok(None);
                }
                let arguments: Vec<_> = keys
                    .into_iter()
                    .zip(arguments)
                    .map(|(key, value)| key.unwrap_or(*value))
                    .collect();
                meta.value_kind = self.variant_key_kind(arguments.iter().copied())?;
                Expression {
                    meta,
                    kind: ExpressionKind::Coalesce { arguments },
                }
            }
            Expression {
                meta,
                kind:
                    ExpressionKind::Window {
                        name: Window::Lag,
                        metric,
                        arguments,
                        partition_by,
                        order_by,
                    },
            } => {
                let Some(metric) = self.fact_key(metric)? else {
                    return Ok(None);
                };
                Expression {
                    meta,
                    kind: ExpressionKind::Window {
                        name: Window::Lag,
                        metric,
                        arguments,
                        partition_by,
                        order_by,
                    },
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(self.graph.expressions.add(expression)?))
    }

    fn variant_key_kind(
        &mut self,
        values: impl IntoIterator<Item = Id>,
    ) -> Result<Option<StorageKind>> {
        let mut shape = KeyShape::Null;
        for value in values {
            shape = shape.common(self.key_shape(value)?);
        }
        Ok((shape == KeyShape::Variant).then_some(StorageKind::Any))
    }

    fn key_shape(&mut self, value: Id) -> Result<KeyShape> {
        use crate::datum::Datum;
        use ExpressionKind::*;
        let Expression { kind, meta } = self.expr(value)?;
        let shape = match kind {
            Null {} | Literal { value: Datum::Null } => KeyShape::Null,
            Unit {}
            | Literal {
                value: Datum::List(_),
            } => KeyShape::Array,
            Literal {
                value: Datum::Boolean(_),
            } => KeyShape::scalar(StorageKind::Boolean),
            Literal {
                value: Datum::String(_),
            } => KeyShape::scalar(StorageKind::String),
            Literal {
                value: Datum::Integer(_) | Datum::Unsigned(_) | Datum::Number(_),
            } => KeyShape::scalar(StorageKind::Number),
            Field { plan, name } if name == KEY => self.population_key_shape(plan)?,
            Field { plan, name } => self.column_key_shape(plan, &name)?,
            Property { name, .. } if meta.target_plan.is_some() => {
                self.column_key_shape(meta.target_plan.unwrap(), &name)?
            }
            ExactKey { value } => {
                let key = self.fact_key(value)?.unwrap_or(value);
                self.key_shape(key)?
            }
            MetricRelation { value, .. }
            | Window {
                name: crate::formula::Window::Lag,
                metric: value,
                ..
            } => self.key_shape(value)?,
            Call { name, .. } if name == KEY || name == "tuple" => KeyShape::Array,
            Call { name, .. }
                if name == "to_variant"
                    || name == "tuple_left_any"
                    || name == "tuple_right_any" =>
            {
                KeyShape::Variant
            }
            Case { branches, default } if meta.value_kind != Some(StorageKind::Any) => {
                let mut shape = self.key_shape(default)?;
                for branch in branches {
                    shape = shape.common(self.key_shape(branch.then_value)?);
                }
                shape
            }
            Coalesce { arguments } if meta.value_kind != Some(StorageKind::Any) => {
                let mut shape = KeyShape::Null;
                for value in arguments {
                    shape = shape.common(self.key_shape(value)?);
                }
                shape
            }
            _ => KeyShape::scalar(meta.value_kind.unwrap_or_default()),
        };
        Ok(shape)
    }

    fn column_key_shape(&mut self, plan: Id, name: &str) -> Result<KeyShape> {
        let relation = self.plan(plan)?;
        let name = if name == FACT {
            relation.identity.as_deref().unwrap_or(name)
        } else {
            name
        };
        let Some(column) = relation.schema.iter().find(|column| column.name == name) else {
            return Ok(KeyShape::scalar(StorageKind::Unknown));
        };
        if let Some(value) = column.expression {
            let shape = self.key_shape(value)?;
            if shape != KeyShape::scalar(StorageKind::Unknown) {
                return Ok(shape);
            }
        }
        Ok(KeyShape::scalar(column.kind))
    }

    fn population_key_shape(&mut self, plan: Id) -> Result<KeyShape> {
        if let Some(shape) = self.fact_shapes.get(&plan) {
            return shape.ok_or_else(|| "cyclic fact identity".into());
        }
        self.fact_shapes.insert(plan, None);
        let shape = self.infer_population_key_shape(plan)?;
        self.fact_shapes.insert(plan, Some(shape));
        Ok(shape)
    }

    fn infer_population_key_shape(&mut self, plan: Id) -> Result<KeyShape> {
        let relation = self.plan(plan)?;
        if relation.fact_domain.is_some() {
            return Ok(KeyShape::Array);
        }
        match relation.plan {
            Plan::Result { .. } | Plan::Image { .. } => {
                let identity = relation
                    .schema
                    .iter()
                    .find(|column| Some(&column.name) == relation.identity.as_ref())
                    .ok_or("population has no fact identity column")?;
                let value = identity
                    .expression
                    .ok_or("population has no fact identity expression")?;
                let key = self.fact_key(value)?.unwrap_or(value);
                let shape = self.key_shape(key)?;
                Ok(if shape == KeyShape::scalar(StorageKind::Unknown) {
                    KeyShape::scalar(identity.kind)
                } else {
                    shape
                })
            }
            Plan::Cross { .. } => Ok(KeyShape::Array),
            Plan::Project { input, .. } => self.population_key_shape(input),
            Plan::Union { branches } => {
                let mut shape = KeyShape::Null;
                for branch in branches {
                    shape = shape.common(self.population_key_shape(branch)?);
                }
                Ok(shape)
            }
            _ => Err(format!("cannot recover fact identity for {}", relation.plan.name()).into()),
        }
    }

    fn column_fact_key(&mut self, plan: Id, name: &str, value: Id) -> Result<Option<Id>> {
        let Some(column) = self
            .plan(plan)?
            .schema
            .into_iter()
            .find(|column| column.name == name)
        else {
            return Ok(None);
        };
        if let Some(key_column) = column.fact_key_column {
            let Expression { meta, kind } = self.expr(value)?;
            let kind = match kind {
                ExpressionKind::Field { .. } => ExpressionKind::Field {
                    plan,
                    name: key_column,
                },
                ExpressionKind::Property { parent, .. } => ExpressionKind::Property {
                    parent,
                    name: key_column,
                },
                _ => return Err("fact key column must be used through a field or property".into()),
            };
            return Ok(Some(self.graph.expressions.add(Expression { meta, kind })?));
        }
        column
            .type_key
            .map(FactDomain::Nominal)
            .map(|domain| self.tag_fact(value, domain))
            .transpose()
    }

    pub(super) fn fact_keys(&mut self, left: Id, right: Id) -> Result<(Id, Id)> {
        match (self.fact_key(left)?, self.fact_key(right)?) {
            (Some(left), Some(right))
                if (matches!(self.expr(left)?.kind, ExpressionKind::Unit {})
                    || matches!(self.expr(right)?.kind, ExpressionKind::Unit {}))
                    && self.key_shape(left)? != self.key_shape(right)? =>
            {
                self.variant_keys(left, right)
            }
            (Some(left), Some(right)) => Ok((left, right)),
            (None, None) => Ok((left, right)),
            (Some(key), None) if matches!(self.expr(key)?.kind, ExpressionKind::Unit {}) => {
                self.variant_keys(key, right)
            }
            (None, Some(key)) if matches!(self.expr(key)?.kind, ExpressionKind::Unit {}) => {
                self.variant_keys(left, key)
            }
            _ => Err("cannot compare a fact with an untyped value".into()),
        }
    }

    pub(super) fn membership_keys(&mut self, left: Id, right: Id) -> Result<(Id, Id)> {
        if let (Some(left_key), None) = (self.fact_key(left)?, self.fact_key(right)?) {
            if let ExpressionKind::Field { plan, name } = self.expr(right)?.kind {
                if name == FACT && matches!(self.plan(plan)?.plan, Plan::Image { .. }) {
                    // A scalar image has its own scalar identity. Match that
                    // identity against the typed members of a mixed carrier.
                    return self.variant_keys(left_key, right);
                }
            }
        }
        self.fact_keys(left, right)
    }

    pub(super) fn grouping_keys(&mut self, left: Id, right: Id) -> Result<(Id, Id)> {
        if let (Some(left_key), None) = (self.fact_key(left)?, self.fact_key(right)?) {
            return self.variant_keys(left_key, right);
        }
        self.fact_keys(left, right)
    }

    fn variant_keys(&mut self, left: Id, right: Id) -> Result<(Id, Id)> {
        let mut variant = |value| {
            self.graph.expressions.add(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Call {
                    name: "to_variant".into(),
                    arguments: vec![value],
                },
            })
        };
        Ok((variant(left)?, variant(right)?))
    }

    fn tag_fact(&mut self, value: Id, domain: crate::model::FactDomain) -> Result<Id> {
        let domain = self.fact_domain_label(domain)?;
        let tag = self.graph.expressions.add(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Literal {
                value: domain.into(),
            },
        })?;
        self.graph.expressions.add(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Call {
                name: KEY.into(),
                arguments: vec![tag, value],
            },
        })
    }

    fn fact_domain_label(&mut self, key: FactDomain) -> Result<String> {
        // A nominal tag must survive different SQL requests and bindings.
        if let FactDomain::Nominal(base) = &key {
            return base.key();
        }
        let next = self.fact_domains.len() + 1;
        Ok(self
            .fact_domains
            .entry(key)
            .or_insert_with(|| format!("fact{next}"))
            .clone())
    }
    fn fact_columns(selected: &[Column], alias: &str, keep_fact: bool) -> Vec<String> {
        let mut columns = selected
            .iter()
            .map(|c| format!("{}.{} AS {}", quote(alias), quote(&c.name), quote(&c.name)))
            .collect::<Vec<_>>();
        if keep_fact {
            columns.push(format!(
                "{}.{} AS {}",
                quote(alias),
                quote(FACT),
                quote(FACT)
            ));
        }
        if columns.is_empty() {
            columns.push("1 AS \"__row\"".into());
        }
        columns
    }

    pub(super) fn compile_facts(&mut self, id: Id, required: BTreeSet<String>) -> Result<String> {
        let p = self.plan(id)?;
        self.fact_dependencies
            .entry(id)
            .or_default()
            .extend(required.iter().cloned());
        if p.schema.iter().any(|c| c.name == FACT || c.name == COUNT) {
            return Err("one_of input uses a reserved fact identity column".into());
        }
        let selected = p
            .schema
            .iter()
            .filter(|c| required.contains(&c.name))
            .cloned()
            .collect::<Vec<_>>();
        let cache = (
            id,
            format!(
                "facts\0{}",
                required.iter().cloned().collect::<Vec<_>>().join("\0")
            ),
        );
        if let Some(sql) = self.plan_sql.get(&cache) {
            return Ok(sql.clone());
        }
        if !self.compiling.insert(cache.clone()) {
            return Err(format!("cyclic fact identity in {}", p.name).into());
        }
        let sql = if let (Plan::Result { result_source } | Plan::Image { result_source }, None) =
            (&p.plan, &p.fact_domain)
        {
            let source = result_source.clone();
            let mut entries = selected
                .iter()
                .map(|c| {
                    Ok(Entry {
                        name: c.name.clone(),
                        expression: c.expression.ok_or("result field has no expression")?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let identity = p
                .schema
                .iter()
                .find(|column| Some(&column.name) == p.identity.as_ref())
                .and_then(|column| column.expression)
                .ok_or("result population has no fact identity expression")?;
            let fact = self.fact_key(identity)?.unwrap_or(identity);
            entries.push(Entry {
                name: FACT.into(),
                expression: fact,
            });
            self.compile_entries(entries, source)?
        } else if let Some(domain) = p.fact_domain.clone() {
            let key = p
                .identity
                .as_ref()
                .and_then(|name| p.schema.iter().find(|c| c.name == *name))
                .ok_or("bound population has no fact identity column")?;
            let mut wanted = required.clone();
            wanted.insert(key.name.clone());
            self.fact_dependencies
                .entry(id)
                .or_default()
                .extend(wanted.iter().cloned());
            let sql = self.compile_plan(id, Some(wanted))?;
            let alias = self.alias(id, "f");
            let domain = self.fact_domain_label(domain)?;
            let tag = literal(&domain.into())?;
            let mut columns = Self::fact_columns(&selected, &alias, false);
            columns.push(format!(
                "ARRAY_CONSTRUCT({tag}, {}.{}) AS {}",
                quote(&alias),
                quote(&key.name),
                quote(FACT)
            ));
            format!(
                "SELECT\n  {}\nFROM {} AS {}",
                columns.join(",\n  "),
                self.cte(&sql, None),
                quote(&alias)
            )
        } else if let Plan::Union { branches } = &p.plan {
            self.compile_fact_union(p.id, branches, &selected, true)?
        } else if let Plan::Project { input, conditions } = &p.plan {
            let input = *input;
            let mut expressions = selected
                .iter()
                .filter_map(|c| c.expression)
                .collect::<Vec<_>>();
            expressions.extend(conditions);
            let wanted = self.required(&expressions, input)?;
            let sql = self.compile_facts(input, wanted)?;
            let alias = self.alias(input, "f");
            let mut renderer = Renderer::at(input, alias.clone());
            let mut columns = Vec::new();
            for c in &selected {
                let value = self.render(
                    c.expression.ok_or("fact projection has no expression")?,
                    &mut renderer,
                )?;
                columns.push(format!("{value} AS {}", quote(&c.name)));
            }
            columns.push(format!(
                "{}.{} AS {}",
                quote(&alias),
                quote(FACT),
                quote(FACT)
            ));
            let predicates = conditions;
            let mut conditions = Vec::new();
            let mut windows = Vec::new();
            for condition in predicates {
                let value = self.render(*condition, &mut renderer)?;
                if self.contains(*condition, |node| {
                    matches!(node, ExpressionKind::Window { .. })
                })? {
                    windows.push(value);
                } else {
                    conditions.push(value);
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
        } else if let Plan::Cross { left, right, roles } = &p.plan {
            let (left, right) = (*left, *right);
            let expressions = selected
                .iter()
                .filter_map(|c| c.expression)
                .collect::<Vec<_>>();
            let lw = self.required(&expressions, left)?;
            let rw = self.required(&expressions, right)?;
            let ls = self.compile_facts(left, lw)?;
            let rs = self.compile_facts(right, rw)?;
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
                        c.expression.ok_or("product field has no expression")?,
                        &mut renderer
                    )?,
                    quote(&c.name)
                ));
            }
            let fact = quote(FACT);
            let mut components = vec![
                format!("{}.{fact}", quote(&l)),
                format!("{}.{fact}", quote(&r)),
            ];
            if !roles.is_empty() {
                let roles = roles.iter().map(String::as_str).collect::<Vec<_>>();
                components.push(literal(&tuple_role_tag(&roles).into())?);
            }
            columns.push(format!(
                "ARRAY_CONSTRUCT({}) AS {fact}",
                components.join(", ")
            ));
            format!(
                "SELECT\n  {}\nFROM {} AS {}\nCROSS JOIN {} AS {}",
                columns.join(",\n  "),
                self.cte(&ls, None),
                quote(&l),
                self.cte(&rs, None),
                quote(&r)
            )
        } else {
            return Err(format!("cannot recover fact identity for {}", p.plan.name()).into());
        };
        self.compiling.remove(&cache);
        self.plan_sql.insert(cache, sql.clone());
        Ok(sql)
    }

    /// Literal tags that start every fact key of a population, when they are
    /// known statically. A population with its own fact domain is keyed by
    /// `ARRAY_CONSTRUCT(tag, identity)` in `compile_facts`.
    fn fact_tags(&mut self, plan: Id) -> Result<Option<BTreeSet<String>>> {
        let relation = self.plan(plan)?;
        if let Some(domain) = relation.fact_domain {
            return Ok(Some(BTreeSet::from([self.fact_domain_label(domain)?])));
        }
        match relation.plan {
            Plan::Project { input, .. } => self.fact_tags(input),
            Plan::Union { branches } => {
                let mut tags = BTreeSet::new();
                for branch in branches {
                    let Some(branch) = self.fact_tags(branch)? else {
                        return Ok(None);
                    };
                    tags.extend(branch);
                }
                Ok(Some(tags))
            }
            _ => Ok(None),
        }
    }

    /// Whether the fact rows of a population hold each fact at most once.
    /// A terminal read has one distinct row identity per row; a projection
    /// filters without multiplying rows.
    fn unique_facts(&mut self, plan: Id) -> Result<bool> {
        let relation = self.plan(plan)?;
        Ok(match (&relation.fact_domain, relation.plan) {
            (Some(FactDomain::PhysicalRead(_)), Plan::Table { .. } | Plan::Values { .. }) => {
                relation.identity.as_deref() == Some(crate::model::READ_IDENTITY)
            }
            (None, Plan::Project { input, .. }) => self.unique_facts(input)?,
            (None, Plan::Union { branches }) => self.disjoint_union(&branches)?,
            _ => false,
        })
    }

    /// Branches whose facts are unique and pairwise cannot share a fact:
    /// they carry disjoint literal tags, or they filter one input by
    /// provably disjoint literal sets of one column.
    pub(super) fn disjoint_union(&mut self, branches: &[Id]) -> Result<bool> {
        let mut tags = Vec::new();
        for branch in branches {
            if !self.unique_facts(*branch)? {
                return Ok(false);
            }
            let Some(branch_tags) = self.fact_tags(*branch)? else {
                return Ok(false);
            };
            tags.push(branch_tags);
        }
        for (i, left) in branches.iter().enumerate() {
            for (j, right) in branches.iter().enumerate().skip(i + 1) {
                if !tags[i].is_disjoint(&tags[j]) && !self.disjoint_filters(*left, *right)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// `x:is(P)` where `x` is a fact of a disjoint union and `P` is exactly
    /// the population of one of its branches: membership is decided by the
    /// literal tag of the fact key, without rescanning the branch.
    pub(super) fn branch_membership(
        &mut self,
        value: Id,
        candidate: Id,
        source: &Source,
    ) -> Result<Option<BTreeSet<String>>> {
        let ExpressionKind::Field { plan: union, name } = self.expr(value)?.kind else {
            return Ok(None);
        };
        let ExpressionKind::Field {
            plan: population,
            name: candidate,
        } = self.expr(candidate)?.kind
        else {
            return Ok(None);
        };
        let Plan::Union { branches } = self.plan(union)?.plan else {
            return Ok(None);
        };
        // Only a whole population or one filter over it, exactly as a union
        // branch projects its component.
        let filter = match source {
            Source::Plan { id } if *id == population => None,
            Source::Filter {
                input,
                dimension_filter,
                ..
            } if **input == Source::relation(population) => Some(*dimension_filter),
            _ => return Ok(None),
        };
        if name != FACT || candidate != FACT || !self.disjoint_union(&branches)? {
            return Ok(None);
        }
        for branch in &branches {
            if let Plan::Project { input, conditions } = self.plan(*branch)?.plan {
                if input == population && conditions == filter.into_iter().collect::<Vec<_>>() {
                    // A tag shared with another branch does not identify it.
                    let Some(tags) = self.fact_tags(*branch)? else {
                        return Ok(None);
                    };
                    for other in &branches {
                        if other != branch
                            && self
                                .fact_tags(*other)?
                                .is_none_or(|other| !other.is_disjoint(&tags))
                        {
                            return Ok(None);
                        }
                    }
                    return Ok(Some(tags));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn compile_fact_union(
        &mut self,
        plan: Id,
        inputs: &[Id],
        selected: &[Column],
        keep_fact: bool,
    ) -> Result<String> {
        let mut branches = Vec::new();
        let variant = self.population_key_shape(plan)? == KeyShape::Variant;
        for id in inputs {
            let branch = self.plan(*id)?;
            let wanted = selected.iter().map(|c| c.name.clone()).collect();
            let sql = self.compile_facts(*id, wanted)?;
            let alias = self.alias(*id, "u");
            let mut columns = Vec::new();
            for c in selected {
                if !branch.schema.iter().any(|v| v.name == c.name) {
                    return Err(format!("one_of branch has no column {}", c.name).into());
                }
                let mut value = format!("{}.{}", quote(&alias), quote(&c.name));
                if c.kind == StorageKind::Any {
                    value = format!("TO_VARIANT({value})");
                }
                columns.push(format!("{value} AS {}", quote(&c.name)));
            }
            let identity = format!("{}.{}", quote(&alias), quote(FACT));
            let identity = if variant {
                format!("TO_VARIANT({identity})")
            } else {
                identity
            };
            columns.push(format!("{identity} AS {}", quote(FACT)));
            branches.push(format!(
                "SELECT\n  {}\nFROM {} AS {}",
                columns.join(",\n  "),
                self.cte(&sql, None),
                quote(&alias)
            ));
        }
        let alias = self.alias(plan, "u");
        // Branches with pairwise different literal key tags cannot share a
        // fact, and each one yields one row per fact: deduplication and the
        // conflict check below are no-ops, and a plain concatenation is equal.
        if self.disjoint_union(inputs)? {
            let union = branches.join("\nUNION ALL\n");
            return Ok(if keep_fact {
                union
            } else {
                format!(
                    "SELECT\n  {}\nFROM {} AS {}",
                    Self::fact_columns(selected, &alias, false).join(",\n  "),
                    self.cte(&union, None),
                    quote(&alias)
                )
            });
        }
        // DISTINCT includes the invisible identity, so equal displayed values
        // belonging to different facts remain separate. It is independent of
        // the consumer's choice of columns, including a zero-column count.
        let union = if branches.len() == 1 {
            format!(
                "SELECT DISTINCT\n  {}\nFROM {} AS {}",
                Self::fact_columns(selected, &alias, true).join(",\n  "),
                self.cte(&branches[0], None),
                quote(&alias)
            )
        } else {
            branches.join("\nUNION\n")
        };
        let mut columns = Self::fact_columns(selected, &alias, true);
        columns.push(format!(
            "COUNT(*) OVER (PARTITION BY {}.{}) AS {}",
            quote(&alias),
            quote(FACT),
            quote(COUNT)
        ));
        let counted = format!(
            "SELECT\n  {}\nFROM {} AS {}",
            columns.join(",\n  "),
            self.cte(&union, None),
            quote(&alias)
        );
        // Different requested values for one fact violate metric functionality.
        // A dynamic invalid numeric conversion raises a backend error rather
        // than picking an arbitrary row or silently discarding the fact.
        Ok(format!("SELECT\n  {}\nFROM {} AS {}\nWHERE CASE WHEN {}.{} = 1 THEN 1 ELSE TO_DOUBLE('TypeQL one_of: conflicting metric values for one fact; variants=' || TO_VARCHAR({}.{})) END = 1", Self::fact_columns(selected, &alias, keep_fact).join(",\n  "), self.cte(&counted, None), quote(&alias), quote(&alias), quote(COUNT), quote(&alias), quote(COUNT)))
    }
}
