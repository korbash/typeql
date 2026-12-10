//! One computation per row body (sql-generation.md §7.2, «Одно тело строк»).
//! The rows of a select are fixed by its body: the input, the joins and
//! WHERE. Two selects with one body compute the same rows, whatever they
//! project or group. A plain select of a body (no grouping, DISTINCT, order
//! or limit) is the one computation of those rows: every other select with
//! the same body reads it instead of joining again, with the columns it
//! needs added to the plain select's projection. Valid for any data: the
//! rows are equal by construction.
use super::*;

type Body = (Option<From>, Vec<JoinClause>, Vec<Sql>);

/// The aliases a select binds, in order: its input, then each join.
fn bound(select: &Select) -> Vec<String> {
    let name = |from: &From| match (&from.alias, &from.relation) {
        (Some(alias), _) => Some(alias.clone()),
        (None, RelationRef::Cte(name) | RelationRef::Table(name)) => Some(name.clone()),
        (None, RelationRef::Flatten(_)) => None,
    };
    select.from.iter().chain(select.joins.iter().map(JoinClause::target)).filter_map(name).collect()
}

/// The body of a select that joins or filters, with its aliases replaced by
/// their positions: two selects whose bodies differ only in alias names
/// compute the same rows. Reading one input as is is no computation to
/// share.
fn body(select: &Select) -> Option<Body> {
    let condition = select.clauses.iter().find_map(|clause| match clause {
        Clause::Where(parts) => Some(parts.clone()),
        _ => None,
    });
    if select.joins.is_empty() && condition.is_none() {
        return None;
    }
    let aliases = bound(select);
    let position = aliases.iter().enumerate()
        .map(|(index, alias)| (alias.clone(), format!("#{index}")))
        .collect::<HashMap<_, _>>();
    let rename = |value: &mut Sql| value.map_columns(&|column| {
        position.get(&column.relation).map(|canonical| column.at(canonical, &column.name))
    });
    let renamed = |from: &From| From { relation: from.relation.clone(), alias: None };
    let mut joins = select.joins.clone();
    for join in &mut joins {
        join.expressions_mut(&mut |value| rename(value));
        match join {
            JoinClause::Cross(target) | JoinClause::Role(target) => *target = renamed(target),
            JoinClause::Equal { target, .. } | JoinClause::Temporal { target, .. } | JoinClause::On { target, .. } => *target = renamed(target),
        }
    }
    let mut condition = condition.unwrap_or_default();
    condition.iter_mut().for_each(rename);
    Some((select.from.as_ref().map(renamed), joins, condition))
}

fn plain(select: &Select) -> bool {
    !select.distinct
        && !select.inline
        && select.clauses.iter().all(|clause| matches!(clause, Clause::Where(_)))
        && !select.projection.iter().any(Sql::contains_group_aggregate)
}

pub(super) fn share_row_bodies(ctes: Vec<(String, Query)>, output: Query) -> (Vec<(String, Query)>, Query) {
    let mut providers = HashMap::<Body, String>::new();
    for (name, query) in &ctes {
        if let Node::Select(select) = query.0.as_ref() {
            if let Some(body) = body(select).filter(|_| plain(select)) {
                providers.entry(body).or_insert_with(|| name.clone());
            }
        }
    }
    if providers.is_empty() {
        return (ctes, output);
    }
    let order = ctes.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
    let mut sharing = Sharing {
        providers,
        queries: ctes.into_iter().collect(),
        result: Vec::with_capacity(order.len()),
        placed: HashSet::new(),
    };
    for name in &order {
        if sharing.placed.contains(name) {
            continue;
        }
        let query = sharing.queries[name].clone();
        let query = sharing.readers(&query, Some(name));
        sharing.queries.insert(name.clone(), query);
        sharing.placed.insert(name.clone());
        sharing.result.push(name.clone());
    }
    let output = sharing.readers(&output, None);
    let Sharing { mut queries, result, .. } = sharing;
    let ctes = result.into_iter().map(|name| {
        let query = queries.remove(&name).expect("placed CTE");
        (name, query)
    }).collect();
    (ctes, output)
}

struct Sharing {
    providers: HashMap<Body, String>,
    queries: HashMap<String, Query>,
    result: Vec<String>,
    placed: HashSet<String>,
}

impl Sharing {
    /// `query` (CTE `own`, or the output) with every select of a shared body
    /// (a branch of a union too) reading its provider. A provider read
    /// before its own place moves up to its first reader: its inputs are
    /// the body's, already placed.
    fn readers(&mut self, query: &Query, own: Option<&String>) -> Query {
        match query.0.as_ref() {
            Node::Union { inputs, all } => {
                let inputs = inputs.iter().map(|input| self.readers(input, own)).collect();
                Query::union(inputs, *all)
            }
            Node::Select(_) => {
                let Some(provider) = provider_of(query, &self.providers).filter(|provider| Some(provider) != own) else {
                    return query.clone();
                };
                if self.placed.insert(provider.clone()) {
                    self.result.push(provider.clone());
                }
                match read_provider(query, &provider, &self.queries[&provider]) {
                    Some((reader, extended)) => {
                        self.queries.insert(provider, extended);
                        reader
                    }
                    None => query.clone(),
                }
            }
        }
    }
}

fn provider_of(query: &Query, providers: &HashMap<Body, String>) -> Option<String> {
    let Node::Select(select) = query.0.as_ref() else { return None };
    providers.get(&body(select)?).cloned()
}

/// `reader` reading the rows of `provider` (a plain select of the same
/// body), and `provider` projecting every column the reader needs. The
/// aliases of the two bodies correspond by position.
fn read_provider(reader: &Query, name: &str, provider: &Query) -> Option<(Query, Query)> {
    let (Node::Select(reader), Node::Select(provider)) = (reader.0.as_ref(), provider.0.as_ref()) else {
        return None;
    };
    let theirs = bound(provider);
    let correspond = bound(reader).into_iter().zip(theirs).collect::<HashMap<_, _>>();
    let mut provider = provider.clone();
    let mut reader = reader.clone();
    reader.clauses.retain(|clause| !matches!(clause, Clause::Where(_)));
    reader.joins.clear();
    // Columns read by alias (`r.*`) cannot be renamed one by one.
    let starred = reader.projection.iter().chain(reader.clauses.iter().flat_map(Clause::expressions)).any(|value| {
        value.contains(|expression| matches!(expression, Expression::AllColumns(relation) if correspond.contains_key(relation)))
    });
    if starred {
        return None;
    }
    let mut outputs = HashMap::<(String, String), String>::new();
    let mut taken = HashSet::<String>::new();
    for item in &provider.projection {
        let name = item.output_name()?.to_owned();
        if let Expression::Column(column) = item.unaliased().0.as_ref() {
            outputs.entry((column.relation.clone(), column.name.clone())).or_insert_with(|| name.clone());
        }
        taken.insert(name);
    }
    let mut needed = Vec::new();
    reader.expressions_mut(|value| value.visit_columns(&mut |column| {
        if let Some(alias) = correspond.get(&column.relation) {
            needed.push((alias.clone(), column.clone()));
        }
    }));
    for (alias, column) in needed {
        let key = (alias.clone(), column.name.clone());
        if outputs.contains_key(&key) {
            continue;
        }
        let mut output = column.name.clone();
        let mut counter = 1;
        while taken.contains(&output) {
            counter += 1;
            output = format!("{}_{counter}", column.name);
        }
        taken.insert(output.clone());
        provider.projection.push(column.at(&alias, &column.name).aliased(&output));
        outputs.insert(key, output);
    }
    reader.from = Some(From::aliased(RelationRef::Cte(name.to_owned()), name));
    reader.expressions_mut(|value| value.map_columns(&|column| {
        let alias = correspond.get(&column.relation)?;
        let output = outputs.get(&(alias.clone(), column.name.clone()))?;
        Some(column.at(name, output))
    }));
    Some((reader.query(), provider.query()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(projection: Vec<Sql>) -> Select {
        let mut select = Select::new(projection);
        select.from = Some(From::aliased(RelationRef::Table("left".into()), "l"));
        select.joins.push(JoinClause::Equal {
            target: From::aliased(RelationRef::Table("right".into()), "r"),
            keys: vec![JoinKey { probe: Sql::column("l", "k", PhysicalType::Int, false), column: "k".into(), null_safe: false }],
            inner: true,
        });
        select
    }

    #[test]
    fn a_select_with_the_body_of_a_plain_select_reads_it() {
        let plain = joined(vec![Sql::column("l", "k", PhysicalType::Int, false).aliased("k")]);
        let mut grouped = joined(vec![
            Sql::column("r", "v", PhysicalType::Int, true).aliased("v"),
            Sql::column("l", "k", PhysicalType::Int, false).group_aggregate().aliased("n"),
        ]);
        grouped.clauses.push(Clause::Group(vec![Sql::column("r", "v", PhysicalType::Int, true)]));
        // The grouped select comes first: the plain one moves up to it.
        let ctes = vec![("grouped".to_owned(), grouped.query()), ("plain".to_owned(), plain.query())];
        let output = Select::new(vec![Sql::column("plain", "k", PhysicalType::Int, false).aliased("k")]).query();
        let (ctes, _) = share_row_bodies(ctes, output);
        assert_eq!(ctes.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["plain", "grouped"]);
        let Node::Select(reader) = ctes[1].1 .0.as_ref() else { unreachable!() };
        assert!(reader.joins.is_empty());
        assert_eq!(reader.from.as_ref().map(|from| from.relation.clone()), Some(RelationRef::Cte("plain".into())));
        let Node::Select(provider) = ctes[0].1 .0.as_ref() else { unreachable!() };
        // The provider projects the column the reader groups by.
        assert_eq!(provider.projection.len(), 2);
    }

    #[test]
    fn different_bodies_stay_apart() {
        let plain = joined(vec![Sql::column("l", "k", PhysicalType::Int, false).aliased("k")]);
        let mut other = joined(vec![Sql::column("l", "k", PhysicalType::Int, false).aliased("k")]);
        other.clauses.push(Clause::Where(vec![Sql::column("r", "flag", PhysicalType::Bool, false)]));
        let ctes = vec![("plain".to_owned(), plain.query()), ("other".to_owned(), other.query())];
        let output = Select::new(vec![Sql::int(1).aliased("x")]).query();
        let (shared, _) = share_row_bodies(ctes.clone(), output);
        assert_eq!(shared, ctes);
    }
}
