//! The one naming pass before printing (sql-generation.md §7, «Имена»).
//! Internal names are the identity of columns and CTEs until the last
//! structural pass; here every relation gets readable names, one-to-one, and
//! every reference follows: readers of a column, join keys, lateral
//! references, relation aliases.
use super::*;

/// Names that the model and the probes read as they are.
const KEPT: [&str; 2] = [crate::model::FACT_IDENTITY, crate::model::READ_IDENTITY];

/// Rename the CTEs, their columns and the relation aliases of every select.
/// `ctes` is in reverse dependency order, as the printer takes them.
pub(super) fn assign_names(ctes: Vec<(String, Query)>, output: Query) -> (Vec<(String, Query)>, Query) {
    let ordered = ctes.into_iter().rev().collect::<Vec<_>>();
    let tables = cte_names(&ordered, &output);
    let columns = column_names(&ordered, &output);
    let rename = |query: &Query, own: Option<&HashMap<String, String>>| {
        // An item that is a bare column is named by that column: keep its
        // name while the column it reads is renamed.
        let query = query.map_selects(&mut |mut select| {
            for item in &mut select.projection {
                if let (Expression::Column(column), Some(name)) = (item.0.as_ref(), item.output_name()) {
                    if !column.relation.is_empty() {
                        *item = item.clone().aliased(&name.to_owned());
                    }
                }
            }
            select
        });
        let query = rename_input_columns(&query, &columns);
        let query = match own {
            Some(own) => rename_outputs(&query, own),
            None => query,
        };
        relation_aliases(&query, &tables)
            .map_ctes(&|name| tables.get(name).map(|display| RelationRef::Cte(display.clone())))
    };
    let mut result = ordered
        .iter()
        .map(|(name, query)| (tables[name].clone(), rename(query, columns.get(name))))
        .collect::<Vec<_>>();
    result.reverse();
    let output = rename(&output, None);
    (result, output)
}

/// CTE names say what the CTE holds instead of the planner's unique
/// internal names (`__typeql_<n>_<hint>`): a table read is named by its
/// table, an inline catalog read keeps its binding identity, any other CTE
/// by its hint; equal names get a numeric suffix in the order of definition.
/// Names of tables read without their database are taken: a CTE of that
/// name would shadow the table. Names are compared without case. `ctes` is in dependency order.
fn cte_names(ctes: &[(String, Query)], output: &Query) -> HashMap<String, String> {
    fn hint(name: &str) -> String {
        let mut hint = name.strip_prefix("__typeql_").unwrap_or(name);
        if let Some((counter, rest)) = hint.split_once('_') {
            if !counter.is_empty() && counter.bytes().all(|byte| byte.is_ascii_digit()) {
                hint = rest;
            }
        }
        // A read's binding identity is not a counter.
        if hint.starts_with("read_") {
            return hint.to_owned();
        }
        if let Some((rest, counter)) = hint.rsplit_once('_') {
            if !counter.is_empty() && counter.bytes().all(|byte| byte.is_ascii_digit()) && !rest.is_empty() {
                hint = rest;
            }
        }
        hint.to_owned()
    }
    fn input_cte(query: &Query) -> Option<String> {
        let Node::Select(select) = query.0.as_ref() else {
            return None;
        };
        match &select.from {
            Some(From { relation: RelationRef::Cte(name), .. }) => Some(name.clone()),
            _ => None,
        }
    }
    fn table(query: &Query) -> Option<String> {
        let Node::Select(select) = query.0.as_ref() else {
            return None;
        };
        let Some(From { relation: RelationRef::Table(table), .. }) = &select.from else {
            return None;
        };
        let last = table.rsplit('.').next()?.trim_matches('"');
        (!last.is_empty()).then(|| last.to_owned())
    }
    let mut taken = HashSet::new();
    for query in ctes.iter().map(|(_, query)| query).chain([output]) {
        query.rewrite_selects(&mut |select| {
            let tables = select
                .from
                .iter()
                .chain(select.joins.iter().map(JoinClause::target))
                .filter_map(|input| match &input.relation {
                    RelationRef::Table(table) => Some(table.clone()),
                    _ => None,
                });
            // Only a table read without its database can be shadowed.
            for table in tables.filter(|table| !table.contains('.')) {
                taken.insert(table.trim_matches('"').to_lowercase());
            }
            select.query()
        });
    }
    let mut names = HashMap::<String, String>::new();
    for (name, query) in ctes {
        let mut wanted = hint(name);
        if wanted.starts_with("read_") {
            // A read by its table; a filtered read by the read it filters;
            // rows written in the model are an inline catalog.
            wanted = match (table(query), input_cte(query)) {
                (Some(table), _) => table.to_lowercase(),
                (None, Some(input)) => names.get(&input).cloned().unwrap_or(input),
                (None, None) => "inline".to_owned(),
            };
        }
        let wanted = bounded(&wanted);
        let mut display = wanted.clone();
        let mut next = 1;
        while !taken.insert(display.to_lowercase()) {
            next += 1;
            display = format!("{wanted}_{next}");
        }
        names.insert(name.clone(), display);
    }
    names
}

fn branches(query: &Query) -> Vec<&Select> {
    match query.0.as_ref() {
        Node::Select(select) => vec![select],
        Node::Union { inputs, .. } => inputs.iter().flat_map(branches).collect(),
    }
}

fn lateral_names(select: &Select) -> HashSet<String> {
    let mut referenced = HashSet::new();
    select.clone().expressions_mut(|value| {
        value.visit_columns(&mut |column| {
            if column.relation.is_empty() {
                referenced.insert(column.name.clone());
            }
        })
    });
    referenced
}

/// The relations a select reads by alias: the CTE, or `None` for a table
/// or a flattened value whose columns are not all known.
fn inputs(select: &Select) -> HashMap<String, Option<String>> {
    select
        .from
        .iter()
        .chain(select.joins.iter().map(JoinClause::target))
        .filter_map(|from| {
            let (default, cte) = match &from.relation {
                RelationRef::Cte(name) => (name.clone(), Some(name.clone())),
                RelationRef::Table(table) | RelationRef::Batches(table) => (table.clone(), None),
                RelationRef::Flatten(_) => (from.alias.clone()?, None),
            };
            Some((from.alias.clone().unwrap_or(default), cte))
        })
        .collect()
}

/// The internal names of a query's outputs, by position.
fn heads(query: &Query) -> Vec<Option<String>> {
    branches(query)
        .first()
        .map(|head| head.projection.iter().map(|item| item.output_name().map(str::to_owned)).collect())
        .unwrap_or_default()
}

/// A name within Snowflake's 255 characters, with room for a numeric
/// suffix: a longer one is cut at a character boundary.
fn bounded(name: &str) -> String {
    const LIMIT: usize = 240;
    if name.len() <= LIMIT {
        return name.to_owned();
    }
    let mut end = LIMIT;
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_owned()
}

thread_local! {
    /// Display names of service columns, set where the column is created
    /// (`flat` layout slots and staged join keys) for this print.
    static HINTS: std::cell::RefCell<HashMap<String, String>> = Default::default();
}

/// Sets the display name of a service column where it is created.
pub(in crate::sql) fn remember_hint(internal: &str, display: String) {
    HINTS.with(|hints| {
        hints.borrow_mut().entry(internal.to_owned()).or_insert(display);
    });
}

/// Forgets the hints of the previous print.
pub(in crate::sql) fn clear_hints() {
    HINTS.with(|hints| hints.borrow_mut().clear());
}

/// The display meaning of a service column: its hint, otherwise its
/// internal name without the service prefix and counter.
pub(in crate::sql) fn readable(internal: &str) -> String {
    if let Some(hint) = HINTS.with(|hints| hints.borrow().get(internal).cloned()) {
        return hint;
    }
    plain_readable(internal)
}

/// The readable form of an internal name that nothing better names: a
/// service name by its meaning, without the planner's prefix and counter.
fn plain_readable(internal: &str) -> String {
    let mut name = internal.trim_start_matches('_');
    name = name.strip_prefix("typeql_").unwrap_or(name);
    if let Some((stem, counter)) = name.rsplit_once('_') {
        if !stem.is_empty() && !counter.is_empty() && counter.bytes().all(|byte| byte.is_ascii_digit()) {
            name = stem;
        }
    }
    let name = match name {
        "present" => "found",
        "row_column" => "column",
        "" => return internal.to_owned(),
        name => name,
    };
    name.to_owned()
}

/// The readable name of every output column of every CTE, by priority: a
/// column carried from an input keeps that input's name (one name along the
/// chain of rows), a column of a table its physical name, a computed column
/// the name its reader gives it (`c AS name`, passed down through carried
/// copies from the result), otherwise its service meaning. Equal names in
/// one relation get a numeric suffix; names are compared without case, so
/// they stay distinct where quoted names ignore case. A lateral alias never equals a column
/// of an input of its select; over a table, whose columns are not all known,
/// it keeps its internal name.
fn column_names(ctes: &[(String, Query)], output: &Query) -> HashMap<String, HashMap<String, String>> {
    // Names readers give, from the result down.
    let mut suggested = HashMap::<(String, String), String>::new();
    let suggest = |owner: Option<&String>, query: &Query, suggested: &mut HashMap<(String, String), String>| {
        let heads = heads(query);
        for select in branches(query) {
            let inputs = inputs(select);
            for (position, item) in select.projection.iter().enumerate() {
                let Some(Some(internal)) = heads.get(position) else { continue };
                let here = match owner {
                    None => Some(internal.clone()),
                    Some(owner) => suggested.get(&(owner.clone(), internal.clone())).cloned(),
                };
                let (Some(here), Expression::Column(column)) = (here, item.unaliased().0.as_ref()) else {
                    continue;
                };
                if let Some(Some(input)) = inputs.get(&column.relation) {
                    suggested.entry((input.clone(), column.name.clone())).or_insert(here);
                }
            }
        }
    };
    suggest(None, output, &mut suggested);
    for (name, query) in ctes.iter().rev() {
        suggest(Some(name), query, &mut suggested);
    }
    // The final SELECT has fixed public names. Its lateral references are
    // unqualified, so a newly readable input name must not shadow them.
    let mut reserved = HashMap::<String, HashSet<String>>::new();
    for select in branches(output) {
        let aliases = lateral_names(select);
        if !aliases.is_empty() {
            for input in inputs(select).into_values().flatten() {
                reserved.entry(input).or_default().extend(aliases.iter().map(|name| name.to_lowercase()));
            }
        }
    }
    // CTEs whose columns a reader takes all at once keep their names.
    let mut starred = HashSet::new();
    for query in ctes.iter().map(|(_, query)| query).chain([output]) {
        for select in branches(query) {
            let inputs = inputs(select);
            for item in &select.projection {
                let read = std::cell::RefCell::new(Vec::new());
                let _ = item.contains(|expression| {
                    if let Expression::AllColumns(alias) = expression {
                        read.borrow_mut().push(alias.clone());
                    }
                    false
                });
                for alias in read.into_inner() {
                    if let Some(Some(input)) = inputs.get(&alias) {
                        starred.insert(input.clone());
                    }
                }
            }
        }
    }
    let mut display = HashMap::<String, HashMap<String, String>>::new();
    for (name, query) in ctes {
        let heads = heads(query);
        if starred.contains(name) {
            display.insert(name.clone(), heads.iter().flatten().map(|head| (head.clone(), head.clone())).collect());
            continue;
        }
        // Positions that some branch reads by a lateral reference: each
        // branch names its items itself, the union names them by position.
        let mut lateral_positions = HashSet::new();
        let mut input_names = HashSet::new();
        let mut opaque = false;
        for select in branches(query) {
            let referenced = lateral_names(select);
            for (position, item) in select.projection.iter().enumerate() {
                if item.output_name().is_some_and(|name| referenced.contains(name)) {
                    lateral_positions.insert(position);
                }
            }
            for (_, input) in inputs(select) {
                match input.and_then(|input| display.get(&input)) {
                    Some(names) => input_names.extend(names.values().map(|name| name.to_lowercase())),
                    None => opaque = true,
                }
            }
        }
        let Some(head) = branches(query).first().map(|head| (*head).clone()) else { continue };
        let head_inputs = inputs(&head);
        let mut taken = reserved.remove(name).unwrap_or_default();
        let mut names = HashMap::new();
        // Names kept as they are go first.
        for (position, internal) in heads.iter().enumerate() {
            let Some(internal) = internal else { continue };
            if KEPT.contains(&internal.as_str()) || (opaque && lateral_positions.contains(&position)) {
                taken.insert(internal.to_lowercase());
                names.insert(internal.clone(), internal.clone());
            }
        }
        // The role of the row a left join finds: the readable name of the
        // column its single key probes with (`ON rows.buyer = users.id`).
        let roles = head
            .joins
            .iter()
            .filter_map(|join| {
                let JoinClause::Equal { target, keys, inner: false } = join else { return None };
                let [key] = keys.as_slice() else { return None };
                let Expression::Column(probe) = key.probe.0.as_ref() else { return None };
                let probe_name = match head_inputs.get(&probe.relation) {
                    Some(Some(input)) => display.get(input).and_then(|names| names.get(&probe.name)).cloned()?,
                    Some(None) => probe.name.clone(),
                    None => return None,
                };
                Some((target.alias.clone()?, probe_name.to_lowercase()))
            })
            .collect::<HashMap<_, _>>();
        for (position, item) in head.projection.iter().enumerate() {
            let Some(internal) = item.output_name() else { continue };
            if names.contains_key(internal) {
                continue;
            }
            let wanted = match item.unaliased().0.as_ref() {
                Expression::Column(column) if !column.relation.is_empty() => {
                    let carried = match head_inputs.get(&column.relation) {
                        Some(Some(input)) => display
                            .get(input)
                            .and_then(|names| names.get(&column.name))
                            .cloned()
                            .unwrap_or_else(|| column.name.clone()),
                        _ => column.name.clone(),
                    };
                    carried
                }
                _ => suggested
                    .get(&(name.clone(), internal.to_owned()))
                    .cloned()
                    .unwrap_or_else(|| readable(internal)),
            };
            let laterally = lateral_positions.contains(&position);
            let mut chosen = wanted.clone();
            // A column of a found row that meets an equal name is named by
            // that row's role first.
            if taken.contains(&chosen.to_lowercase()) {
                if let Expression::Column(column) = item.unaliased().0.as_ref() {
                    if let Some(role) = roles.get(&column.relation) {
                        chosen = format!("{role}_{wanted}");
                    }
                }
            }
            let wanted = bounded(&chosen);
            let mut chosen = wanted.clone();
            let mut next = 1;
            while taken.contains(&chosen.to_lowercase())
                || (laterally && input_names.contains(&chosen.to_lowercase()))
            {
                next += 1;
                chosen = format!("{wanted}_{next}");
            }
            taken.insert(chosen.to_lowercase());
            names.insert(internal.to_owned(), chosen);
        }
        display.insert(name.clone(), names);
    }
    display
}

/// The select items of a CTE under their readable names, and the lateral
/// references to them. Branches of a union are named by position.
fn rename_outputs(query: &Query, own: &HashMap<String, String>) -> Query {
    let heads = heads(query);
    query.map_selects(&mut |mut select| {
        let mut branch = HashMap::new();
        for (position, item) in select.projection.iter_mut().enumerate() {
            let Some(Some(head)) = heads.get(position) else { continue };
            let Some(display) = own.get(head) else { continue };
            if let Some(name) = item.output_name() {
                branch.insert(name.to_owned(), display.clone());
            }
            if item.output_name() != Some(display.as_str()) {
                *item = item.unaliased().clone().aliased(display);
            }
        }
        select.map_columns(|column| {
            if !column.relation.is_empty() {
                return None;
            }
            branch.get(&column.name).filter(|name| **name != column.name).map(|name| column.at("", name))
        });
        select
    })
}

/// Relation aliases by meaning: the readable name of the CTE or the table a
/// select reads, with a numeric suffix where one select reads it twice.
fn relation_aliases(query: &Query, tables: &HashMap<String, String>) -> Query {
    query.map_selects(&mut |mut select| {
        let mut renames = HashMap::<String, String>::new();
        let mut taken = HashSet::new();
        let mut rename = |from: &mut From| {
            let (wanted, default) = match &from.relation {
                RelationRef::Cte(name) => (tables.get(name).cloned().unwrap_or_else(|| name.clone()), name.clone()),
                RelationRef::Table(table) => (
                    table.rsplit('.').next().unwrap_or(table).trim_matches('"').to_lowercase(),
                    table.clone(),
                ),
                RelationRef::Batches(owner) => (
                    "batches".to_owned(),
                    format!("{owner}{}", typeql_protocol::refresh::BATCHES_SUFFIX),
                ),
                RelationRef::Flatten(_) => {
                    taken.extend(from.alias.as_ref().map(|alias| alias.to_lowercase()));
                    return;
                }
            };
            let old = from.alias.clone().unwrap_or(default);
            let wanted = bounded(&wanted);
            let mut alias = wanted.clone();
            let mut next = 1;
            while alias.is_empty() || taken.contains(&alias.to_lowercase()) {
                next += 1;
                alias = format!("{wanted}_{next}");
            }
            taken.insert(alias.to_lowercase());
            renames.insert(old, alias.clone());
            from.alias = Some(alias);
        };
        select.from.iter_mut().for_each(&mut rename);
        for join in &mut select.joins {
            match join {
                JoinClause::Cross(from)
                | JoinClause::Role(from)
                | JoinClause::Equal { target: from, .. }
                | JoinClause::Full { target: from, .. }
                | JoinClause::Temporal { target: from, .. }
                | JoinClause::On { target: from, .. } => rename(from),
            }
        }
        select.map_columns(|column| {
            renames
                .get(&column.relation)
                .filter(|alias| **alias != column.relation)
                .map(|alias| column.at(alias, &column.name))
        });
        select
    })
}

/// A select whose projection starts with every output of its input CTE,
/// in order and under the same names, reads them as `p.*`. Only over a CTE
/// (a physical table's columns are not fully known), never in a grouped
/// select, and only when no later item repeats one of the names.
/// The last step before printing: it changes the text, not a column.
pub(super) fn star_projections(ctes: Vec<(String, Query)>, output: Query) -> (Vec<(String, Query)>, Query) {
    let outputs = ctes
        .iter()
        .filter_map(|(name, query)| {
            let names = query.output_names()?.into_iter().map(str::to_owned).collect::<Vec<_>>();
            Some((name.clone(), names))
        })
        .collect::<HashMap<_, _>>();
    let starred = |query: &Query| {
        query.rewrite_selects(&mut |mut select| {
            let grouped = select.clauses.iter().any(|clause| {
                    matches!(clause, Clause::Group(_) | Clause::GroupingSets { .. })
                })
                || select.projection.iter().any(Sql::contains_group_aggregate);
            let Some(From { relation: RelationRef::Cte(input), alias }) = &select.from else {
                return select.query();
            };
            let alias = alias.clone().unwrap_or_else(|| input.clone());
            let Some(names) = outputs.get(input).filter(|names| !names.is_empty()) else {
                return select.query();
            };
            let leading = select.projection.len() >= names.len()
                && select.projection.iter().zip(names).all(|(item, name)| {
                    item.output_name() == Some(name.as_str())
                        && matches!(item.unaliased().0.as_ref(), Expression::Column(column)
                            if column.relation == alias && column.name == *name)
                });
            let repeated = select.projection[names.len().min(select.projection.len())..]
                .iter()
                .any(|item| item.output_name().is_some_and(|other| names.iter().any(|name| name == other)));
            if grouped || !leading || repeated {
                return select.query();
            }
            select.projection.splice(..names.len(), [Sql::all_columns(&alias)]);
            select.query()
        })
    };
    let ctes = ctes.into_iter().map(|(name, query)| {
        let query = starred(&query);
        (name, query)
    }).collect();
    (ctes, starred(&output))
}
