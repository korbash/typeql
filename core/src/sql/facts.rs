//! Set union operates on facts, independently of the visible projection.
//! Carry an exact (not hashed) identity through views, then remove repeated
//! occurrences before any consumer can count, aggregate or navigate the union.
use super::*;

const FACT: &str = "__typeql_fact_identity";
const COUNT: &str = "__typeql_fact_variants";

impl Compiler {
    fn fact_domain_label(&mut self, key: String) -> String {
        let next = self.fact_domains.len() + 1;
        self.fact_domains
            .entry(key)
            .or_insert_with(|| format!("fact{next}"))
            .clone()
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

    fn compile_facts(&mut self, id: Id, required: BTreeSet<String>) -> Result<String> {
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
        let sql = if p.tag == "cube" {
            let mut entries = selected.iter().map(|column| Ok(Entry {
                name: column.name.clone(),
                expression: column.expression.ok_or("cube field has no expression")?,
            })).collect::<Result<Vec<_>>>()?;
            let expression = p.schema.iter().find(|column| Some(&column.name) == p.identity.as_ref())
                .and_then(|column| column.expression).ok_or("cube has no structural fact expression")?;
            entries.push(Entry { name: FACT.into(), expression });
            self.compile_cube_rows(entries, p.result_source.clone().ok_or("cube has no grouping source")?)?
        } else if p.tag == "result" && p.fact_domain.is_none() {
            // Bound dimensions have an explicit nominal domain and decoded
            // identity. Only anonymous result populations use grouping keys.
            let source = p.result_source.clone().ok_or("result plan has no source")?;
            let mut entries = selected
                .iter()
                .map(|c| {
                    Ok(Entry {
                        name: c.name.clone(),
                        expression: c.expression.ok_or("result field has no expression")?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let domain =
                self.fact_domain_label(p.fact_domain.clone().unwrap_or_else(|| "group".into()));
            let mut arguments =
                vec![self.graph.expressions.add(Expression::from_value(json!({
                    "tag":"literal","value":domain
                }))?)?];
            arguments.extend(source.grouping().map_or(source.dimensions.as_slice(), |group| &group.dimensions));
            let fact = self.graph.expressions.add(Expression::from_value(json!({
                "tag":"call","name":"tuple","arguments":arguments
            }))?)?;
            entries.push(Entry {
                name: FACT.into(),
                expression: fact,
            });
            self.compile_entries(entries, source)?
        } else if p.fact_domain.is_some() || matches!(p.tag.as_str(), "model" | "table" | "values")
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
                })
                .unwrap_or_else(|| format!("plan:{}", p.id));
            let domain = self.fact_domain_label(domain);
            let mut identity = vec![literal(&json!(domain))?];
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
        } else if p.tag == "union" {
            self.compile_fact_union(&p, &selected, true)?
        } else if matches!(p.tag.as_str(), "filter" | "project") {
            let input = p.input.ok_or("fact view has no input")?;
            let mut expressions = selected
                .iter()
                .filter_map(|c| c.expression)
                .collect::<Vec<_>>();
            expressions.extend(&p.conditions);
            let mut wanted = self.required(&expressions, input)?;
            if p.tag == "filter" {
                wanted.extend(required);
            }
            let sql = self.compile_facts(input, wanted)?;
            let alias = self.alias(input, "f");
            let mut renderer = Renderer::at(input, alias.clone());
            let mut columns = Vec::new();
            for c in &selected {
                let value = if p.tag == "filter" {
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
            let mut conditions = Vec::new();
            let mut windows = Vec::new();
            for condition in &p.conditions {
                let value = self.render(*condition, &mut renderer)?;
                if self.contains(*condition, "window")? {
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
        } else if p.tag == "cross" {
            let left = p.left.ok_or("fact product has no left input")?;
            let right = p.right.ok_or("fact product has no right input")?;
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
            return Err(format!("cannot recover fact identity for {}", p.tag).into());
        };
        self.compiling.remove(&cache);
        self.plan_sql.insert(cache, sql.clone());
        Ok(sql)
    }

    pub(super) fn compile_fact_union(
        &mut self,
        p: &Plan,
        selected: &[Column],
        keep_fact: bool,
    ) -> Result<String> {
        let mut branches = Vec::new();
        for id in &p.branches {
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
                    format!("CAST(NULL AS {})", sql_type(&c.kind)?)
                };
                if c.kind == "any" && available.is_some_and(|v| v.kind != "any") {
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
        let alias = self.alias(p.id, "u");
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
