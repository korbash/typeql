//! The rows facts are read from, and the select a population becomes.
//!
//! Rows are interned: a value translated on rows depends only on the cell
//! and the rows (their relation, bindings, part and stage), never on the
//! select being built. Binding another population to rows is a new record.
use super::super::relation::{JoinClause, Lookup, RelationRef};
use super::super::scalar::PhysicalType;
use super::super::Sql;
use crate::storage::CellId;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The index of interned rows (`Planner::rows`).
pub(super) type RowsId = usize;

/// The rows of one population: how a column of them is read, and how a
/// field of each population bound to them is read.
#[derive(Clone)]
pub(super) struct Rows {
    pub relation: RelationRef,
    pub access: Access,
    /// Population keys whose facts are these rows.
    pub bindings: Vec<(String, Binding)>,
    /// Found by a lookup: a fact may be missing, so every column is nullable.
    pub optional: bool,
    /// The property that identifies a fact of the rows.
    pub identity: Option<String>,
    /// The base of the facts of the rows.
    pub domain: Option<crate::semantic_plan::identity::BaseIdentity>,
    /// A fact that is the value of its key (a stored image): the recovered
    /// fields at their paths in the key's tuple, in place of `identity`.
    pub fact_value: Vec<(Vec<String>, String)>,
    /// The population whose every fact is a row here (a window over it is
    /// computed on these rows).
    pub whole: Option<String>,
    /// The part of a recovered union the facts belong to.
    pub part: Option<Part>,
    /// The groups whose aggregates are computed on these rows (a stage).
    pub stage: Option<String>,
    /// Population of the explicit symbolic fact being evaluated here. This
    /// is distinct from `whole`: a reference does not enumerate its population.
    pub symbolic_population: Option<String>,
}

/// How a column of the rows is read: a column of the relation under its
/// alias in the select, or a column of the row a lookup finds.
#[derive(Clone)]
pub(super) enum Access {
    Alias(String),
    Found(Arc<Lookup>),
}

/// How a field of a population bound to the rows is read.
#[derive(Clone, PartialEq)]
pub(super) enum Binding {
    /// A physical read: a field is a stored column.
    Read { binding: String },
    /// A recovered population: a field is a property decoded from the read
    /// (`recovery_fields`).
    Recovered {
        fields: Arc<BTreeMap<String, CellId>>,
        /// Other tables of the same set, joined by identity, for the
        /// properties they alone store.
        joins: Arc<Vec<crate::storage::bindings::Recovery>>,
    },
    /// A population whose fact is the value of a column (an image): its
    /// physical type and the value of the key it was grouped by, whose shape
    /// (components, bases) the fact read back keeps.
    Value {
        physical: PhysicalType,
        group: Option<Arc<super::value::Value>>,
    },
    /// A symbolic fact bound to its population: a tuple for a product, or
    /// a fact passed to a pointwise formula of a derived population.
    Product { fact: super::value::Value },
}

/// The select a population becomes: its rows, the joins that produce them
/// (a product) and the conditions on them.
#[derive(Clone)]
pub(super) struct Scope {
    pub rows: RowsId,
    pub joins: Vec<JoinClause>,
    pub conditions: Vec<Sql>,
    /// Conditions on stored columns of the read, evaluated in the table scan.
    pub read_conditions: Vec<Sql>,
}

/// The rows of a stage whose input has several parts: the union of a select
/// of each part. A value aggregated on the union is a column of it, computed
/// in each part (with that part's assumption).
pub(super) struct Union {
    pub name: String,
    pub rows: RowsId,
    pub parts: Vec<Scope>,
    /// The group key of the stage in each part (none without a key).
    pub groups: Vec<super::value::Value>,
    /// The values of each column, one per part.
    pub columns: Vec<Vec<Sql>>,
}

/// The facts of the rows belong to one part of a recovered union: the
/// values of the discriminator on them and the part's population.
#[derive(Clone)]
pub(super) struct Part {
    pub facts: Option<(crate::recoverability::Term, crate::semantic_plan::Type)>,
    pub population: crate::semantic_plan::evaluation::PartPopulation,
}

impl Union {
    /// The column of the union (read on its `rows`) whose value in each part
    /// is `values`.
    pub fn column(&mut self, rows: &Rows, values: Vec<Sql>) -> super::Result<Sql> {
        // A value that reads no row is the same in every part.
        if values.iter().all(|value| *value == values[0]) && super::value::constant(&values[0]) {
            return Ok(values[0].clone());
        }
        // Values of different kinds meet in the layout of their union: in
        // each part a choice whose other alternatives are never taken.
        // Null has no physical kind of its own. Null-only parts use an
        // observed carrier before deciding whether the layout is compound.
        let kinds = values
            .iter()
            .filter(|value| !super::value::always_null(value))
            .map(Sql::physical)
            .collect::<std::collections::BTreeSet<_>>();
        let carrier = kinds.iter().next().copied();
        let values = values
            .into_iter()
            .map(|value| {
                let value = match carrier {
                    Some(kind) if super::value::always_null(&value) => {
                        crate::sql::scalar::typed_null(kind)
                    }
                    _ => value,
                };
                let others = kinds
                    .iter()
                    .filter(|kind| **kind != value.physical())
                    .map(|kind| (Sql::bool(false), crate::sql::scalar::typed_null(*kind)))
                    .collect::<Vec<_>>();
                Sql::case(others, value)
            })
            .collect::<Vec<_>>();
        let physical = values[0].physical();
        let nullable = values.iter().any(Sql::nullable);
        let position = match self.columns.iter().position(|known| *known == values) {
            Some(position) => position,
            None => {
                self.columns.push(values);
                self.columns.len() - 1
            }
        };
        let name = format!("__input_{}", position + 1);
        Ok(match physical {
            PhysicalType::Variant => rows.logical(&name),
            physical => rows.at(&name, physical, nullable),
        })
    }
}

impl Part {
    pub fn assumption(&self) -> crate::semantic_plan::evaluation::Assumption {
        crate::semantic_plan::evaluation::Assumption {
            facts: self.facts.clone(),
            part: Some(self.population.clone()),
        }
    }
}

impl Rows {
    pub fn new(relation: RelationRef, alias: &str, bindings: Vec<(String, Binding)>) -> Self {
        Self {
            relation,
            access: Access::Alias(alias.to_owned()),
            bindings,
            optional: false,
            identity: None,
            domain: None,
            fact_value: Vec::new(),
            whole: None,
            part: None,
            stage: None,
            symbolic_population: None,
        }
    }

    pub fn binding(&self, key: &str) -> Option<&Binding> {
        self.bindings
            .iter()
            .find(|(bound, _)| bound == key)
            .map(|(_, binding)| binding)
    }

    /// The alias of rows of the select itself (not found by a lookup).
    pub fn alias(&self) -> Option<&str> {
        match &self.access {
            Access::Alias(alias) => Some(alias),
            Access::Found(_) => None,
        }
    }

    /// The column `name` of the rows.
    pub fn at(&self, name: &str, physical: PhysicalType, nullable: bool) -> Sql {
        let nullable = nullable || self.optional;
        match &self.access {
            Access::Alias(alias) => Sql::column(alias, name, physical, nullable),
            Access::Found(lookup) => Sql::found(lookup, name, physical),
        }
        .typed_nullable(physical, nullable)
    }

    /// A column of the rows that carries a composite value (laid out in
    /// typed columns by the relational lowering).
    pub fn logical(&self, name: &str) -> Sql {
        match &self.access {
            Access::Alias(alias) => Sql::logical_column(alias, name),
            Access::Found(lookup) => Sql::found(lookup, name, PhysicalType::Variant),
        }
    }

    /// The population key of the recovered facts of the rows, if any.
    pub fn recovered_key(&self) -> Option<String> {
        self.bindings
            .iter()
            .find(|(_, binding)| matches!(binding, Binding::Recovered { .. }))
            .map(|(key, _)| key.clone())
    }

    /// The fact value of rows whose facts are values (an image).
    pub fn value_binding(&self) -> Option<(PhysicalType, bool)> {
        self.bindings.iter().find_map(|(_, binding)| match binding {
            Binding::Value { physical, group } => Some((
                *physical,
                group.as_ref().is_some_and(|group| group.tagged()),
            )),
            _ => None,
        })
    }
}

impl Scope {
    pub fn new(rows: RowsId) -> Self {
        Self {
            rows,
            joins: Vec::new(),
            conditions: Vec::new(),
            read_conditions: Vec::new(),
        }
    }
}
