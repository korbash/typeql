//! Set union operates on facts, independently of the visible projection.
//! Carry an exact (not hashed) identity through views, then remove repeated
//! occurrences before any consumer can count, aggregate or navigate the union.
use super::*;
use crate::formula::ExpressionKind;

pub(super) use crate::model::{FACT_IDENTITY as FACT, FACT_KEY as KEY};
const COUNT: &str = "__typeql_fact_variants";

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(super) enum FactLabel {
    Group,
    Domain(FactDomain),
    Plan(Id),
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

impl Compiler {
    /// Build the key of a typed fact without changing its projected value.
    pub(super) fn fact_key(&mut self, id: Id) -> Result<Option<Id>> {
        let expression = self.expr(id)?;
        if let Some(domain) = &expression.meta().fact_domain {
            return Ok(Some(self.tag_fact(id, domain.clone())?));
        }
        let expression = match expression {
            Expression {
                kind: ExpressionKind::Top { value, .. },
                ..
            } if self.fact_key(value)?.is_some() => Expression {
                meta: Default::default(),
                kind: ExpressionKind::TopKey { ranked: id },
            },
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
                    let roles = serde_json::to_string(&roles).map_err(|error| error.to_string())?;
                    let label = format!("tuple roles {roles}");
                    arguments.push(self.graph.expressions.add(Expression {
                        meta: Default::default(),
                        kind: ExpressionKind::Literal {
                            value: label.into(),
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
                    Plan::Union { .. } => true,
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
                meta,
                kind:
                    ExpressionKind::Case {
                        mut branches,
                        mut default,
                    },
            } => {
                let mut typed = false;
                for branch in &mut branches {
                    if let Some(key) = self.fact_key(branch.then_value)? {
                        branch.then_value = key;
                        typed = true;
                    }
                }
                if let Some(key) = self.fact_key(default)? {
                    default = key;
                    typed = true;
                }
                if !typed {
                    return Ok(None);
                }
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
                let Some(value) = self.fact_key(value)? else {
                    return Ok(None);
                };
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
                meta,
                kind: ExpressionKind::Coalesce { ref arguments },
            } => {
                let keys = arguments
                    .iter()
                    .map(|id| self.fact_key(*id))
                    .collect::<Result<Vec<_>>>()?;
                if keys.iter().all(Option::is_none) {
                    return Ok(None);
                }
                let arguments = keys
                    .into_iter()
                    .zip(arguments)
                    .map(|(key, value)| key.unwrap_or(*value))
                    .collect();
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

    pub(super) fn comparison_keys(&mut self, left: Id, right: Id) -> Result<(Id, Id)> {
        match (self.fact_key(left)?, self.fact_key(right)?) {
            (Some(left), Some(right)) => Ok((left, right)),
            (None, None) => Ok((left, right)),
            _ => Err("cannot compare a fact with an untyped value".into()),
        }
    }

    fn column_fact_key(&mut self, plan: Id, name: &str, value: Id) -> Result<Option<Id>> {
        let domain = self
            .plan(plan)?
            .schema
            .into_iter()
            .find(|column| column.name == name)
            .and_then(|column| column.type_key)
            .map(FactDomain::Nominal);
        domain
            .map(|domain| self.tag_fact(value, domain))
            .transpose()
    }

    pub(super) fn fact_keys(&mut self, left: Id, right: Id, source: &Source) -> Result<(Id, Id)> {
        let Some(left_key) = self.fact_key(left)? else {
            return Ok((left, right));
        };
        let right_key = if let Some(key) = self.fact_key(right)? {
            Some(key)
        } else {
            match self.expr(right)?.kind {
                // A scalar image can be compared as a scalar. When it is a
                // branch of a union, membership uses the branch identity.
                ExpressionKind::Field { plan, name }
                    if name == FACT && matches!(self.plan(plan)?.plan, Plan::Image { .. }) =>
                {
                    Some(self.graph.expressions.add(fact_field(plan))?)
                }
                _ => source
                    .grouping()
                    .map(|group| self.group_fact_key(group.dimensions()))
                    .transpose()?,
            }
        };
        Ok(right_key.map_or((left, right), |key| (left_key, key)))
    }

    fn group_fact_key(&mut self, keys: &[Id]) -> Result<Id> {
        if let [key] = keys {
            if let Some(identity) = self.fact_key(*key)? {
                return Ok(identity);
            }
        }
        let domain = self.fact_domain_label(FactLabel::Group)?;
        let tag = self.graph.expressions.add(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Literal {
                value: domain.into(),
            },
        })?;
        let mut arguments = vec![tag];
        for key in keys {
            arguments.push(self.fact_key(*key)?.unwrap_or(*key));
        }
        self.graph.expressions.add(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Call {
                name: "tuple".into(),
                arguments,
            },
        })
    }

    fn tag_fact(&mut self, value: Id, domain: crate::model::FactDomain) -> Result<Id> {
        let domain = self.fact_domain_label(FactLabel::Domain(domain))?;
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

    fn fact_domain_label(&mut self, key: FactLabel) -> Result<String> {
        // A nominal tag must survive different SQL requests and bindings.
        if let FactLabel::Domain(FactDomain::Nominal(base)) = &key {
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
            // Bound dimensions have an explicit nominal domain and decoded
            // identity. Only anonymous result populations use grouping keys.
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
            let keys = source
                .grouping()
                .map_or(source.dimensions(), Source::dimensions);
            let fact = self.group_fact_key(keys)?;
            entries.push(Entry {
                name: FACT.into(),
                expression: fact,
            });
            self.compile_entries(entries, source)?
        } else if p.fact_domain.is_some()
            || matches!(p.plan, Plan::Table { .. } | Plan::Values { .. })
        {
            // A declared ID is authoritative. Otherwise a relation's complete
            // record is its synthetic key; projected fields alone are never it.
            let keys = if let Some(identity) = p
                .identity
                .as_ref()
                .and_then(|name| p.schema.iter().find(|c| c.name == *name))
            {
                vec![identity.clone()]
            } else if let Some(identity) = p.schema.iter().find(|c| c.unique && !c.nullable) {
                vec![identity.clone()]
            } else {
                p.schema.iter().filter(|c| !c.unused).cloned().collect()
            };
            let mut wanted = required.clone();
            wanted.extend(keys.iter().map(|c| c.name.clone()));
            self.fact_dependencies
                .entry(id)
                .or_default()
                .extend(wanted.iter().cloned());
            let sql = self.compile_plan(id, Some(wanted))?;
            let alias = self.alias(id, "f");
            let domain = p
                .fact_domain
                .clone()
                .or_else(|| {
                    p.identity
                        .as_ref()
                        .and_then(|name| p.schema.iter().find(|c| c.name == *name))
                        .and_then(|c| c.type_key.clone())
                        .map(FactDomain::Nominal)
                })
                .map_or(FactLabel::Plan(p.id), FactLabel::Domain);
            let domain = self.fact_domain_label(domain)?;
            let mut identity = vec![literal(&domain.into())?];
            identity.extend(
                keys.iter()
                    .map(|c| format!("{}.{}", quote(&alias), quote(&c.name))),
            );
            let mut columns = Self::fact_columns(&selected, &alias, false);
            columns.push(format!(
                "ARRAY_CONSTRUCT({}) AS {}",
                identity.join(", "),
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
        } else if let Plan::Filter { input, conditions } | Plan::Project { input, conditions } =
            &p.plan
        {
            let input = *input;
            let mut expressions = selected
                .iter()
                .filter_map(|c| c.expression)
                .collect::<Vec<_>>();
            expressions.extend(conditions);
            let mut wanted = self.required(&expressions, input)?;
            if matches!(p.plan, Plan::Filter { .. }) {
                wanted.extend(required);
            }
            let sql = self.compile_facts(input, wanted)?;
            let alias = self.alias(input, "f");
            let mut renderer = Renderer::at(input, alias.clone());
            let mut columns = Vec::new();
            for c in &selected {
                let value = if matches!(p.plan, Plan::Filter { .. }) {
                    format!("{}.{}", quote(&alias), quote(&c.name))
                } else {
                    self.render(
                        c.expression.ok_or("fact projection has no expression")?,
                        &mut renderer,
                    )?
                };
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
        } else if let Plan::Cross { left, right } = &p.plan {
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
            columns.push(format!(
                "ARRAY_CONSTRUCT({}.{}, {}.{}) AS {}",
                quote(&l),
                quote(FACT),
                quote(&r),
                quote(FACT),
                quote(FACT)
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

    pub(super) fn compile_fact_union(
        &mut self,
        plan: Id,
        inputs: &[Id],
        selected: &[Column],
        keep_fact: bool,
    ) -> Result<String> {
        let mut branches = Vec::new();
        for id in inputs {
            let branch = self.plan(*id)?;
            let wanted = selected
                .iter()
                .filter(|c| branch.schema.iter().any(|v| v.name == c.name))
                .map(|c| c.name.clone())
                .collect();
            let sql = self.compile_facts(*id, wanted)?;
            let alias = self.alias(*id, "u");
            let mut columns = Vec::new();
            for c in selected {
                let available = branch.schema.iter().find(|v| v.name == c.name);
                let mut value = if available.is_some() {
                    format!("{}.{}", quote(&alias), quote(&c.name))
                } else {
                    format!("CAST(NULL AS {})", sql_type(c.kind)?)
                };
                if c.kind == StorageKind::Any
                    && available.is_some_and(|v| v.kind != StorageKind::Any)
                {
                    value = format!("TO_VARIANT({value})");
                }
                columns.push(format!("{value} AS {}", quote(&c.name)));
            }
            columns.push(format!(
                "{}.{} AS {}",
                quote(&alias),
                quote(FACT),
                quote(FACT)
            ));
            branches.push(format!(
                "SELECT\n  {}\nFROM {} AS {}",
                columns.join(",\n  "),
                self.cte(&sql, None),
                quote(&alias)
            ));
        }
        // DISTINCT includes the invisible identity, so equal displayed values
        // belonging to different facts remain separate. It is independent of
        // the consumer's choice of columns, including a zero-column count.
        let alias = self.alias(plan, "u");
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
