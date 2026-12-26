//! Admission weight of the surviving DAG. Counting pre-normalization
//! allocations would include the interner and all discarded rewrites.
//! Count reserved vector and string storage, including unprinted literals.
use super::*;
use std::mem::size_of;

fn array<T>(v: &Vec<T>) -> usize {
    size_of::<T>() * v.capacity()
}

fn literal(value: Option<&Literal>) -> usize {
    match value {
        Some(Literal::Text(text)) => text.capacity(),
        _ => 0,
    }
}

pub(super) fn query(query: &Query) -> usize {
    let mut bytes = size_of::<Node>() + 2 * size_of::<usize>();
    let select = match query.0.as_ref() {
        Node::Union { inputs, .. } => return bytes + array(inputs),
        Node::Select(select) => select,
    };
    bytes += array(&select.projection) + array(&select.joins) + array(&select.clauses);
    bytes += select.cost_origin.weight();

    for source in select
        .from
        .iter()
        .chain(select.joins.iter().map(JoinClause::target))
    {
        bytes += source.alias.as_ref().map_or(0, String::capacity);
        match &source.relation {
            RelationRef::Table(s) | RelationRef::Batches(s) | RelationRef::Cte(s) => {
                bytes += s.capacity()
            }
            RelationRef::Flatten(_) => (),
        }
    }
    for join in &select.joins {
        bytes += match join {
            JoinClause::Equal { keys, .. } | JoinClause::Full { keys, .. } => {
                array(keys) + keys.iter().map(|k| k.column.capacity()).sum::<usize>()
            }
            JoinClause::On { condition, .. } => array(condition),
            _ => 0,
        };
    }
    for clause in &select.clauses {
        bytes += match clause {
            Clause::Where(v) | Clause::Group(v) | Clause::Order(v) => array(v),
            Clause::GroupingSets { keys, sizes } => array(keys) + array(sizes),
            Clause::Limit(_) => 0,
        };
    }

    bytes
}

pub(super) fn scalar(value: &Sql) -> usize {
    let mut bytes = size_of::<Expression>() + 2 * size_of::<usize>();
    if let Some(value) = value.2.literal.as_deref() {
        bytes += size_of::<Literal>() + literal(Some(value));
    }
    bytes
        + match value.0.as_ref() {
            Expression::Native(_, args) | Expression::Value(_, args) => array(args),
            Expression::Column(col) => {
                col.relation.capacity() + col.name.capacity() + literal(col.literal.as_deref())
            }
            Expression::Alias { name, .. }
            | Expression::Parameter { name, .. }
            | Expression::AllColumns(name) => name.capacity(),
            Expression::Literal(value) => literal(Some(value)),
            Expression::GroupAggregate(_) | Expression::FlattenValue => 0,
            Expression::Found(..) => return usize::MAX,
        }
}
