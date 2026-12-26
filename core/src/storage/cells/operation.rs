//! Immutable, typed recipes for the cell graph. References remain in Formula.inputs.
use super::NameKey;
pub(crate) use crate::datum::Datum;
use crate::{
    formula::Operator,
    lua_boundary::{CallableKey, SetOperator},
    scope::FileScope,
    semantic_plan::{
        evaluation::SelectionCondition,
        identity::{BaseIdentity, MetricDeclKey, NominalDeclKey},
        Type,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", content = "literals", rename_all = "kebab-case")]
pub(crate) enum Operation {
    Set(SetRecipe),
    SetExpression {
        operator: SetOperator,
        fields: Vec<String>,
    },
    Dimension {
        declaration: NominalDeclKey,
    },
    SourceField {
        key: MetricDeclKey,
        #[cfg(test)]
        #[serde(default)]
        fixture_identity: bool,
        unique: bool,
    },
    Formula {
        unique: bool,
    },
    /// `row.COL` (`t:row`): the value of physical column `COL` of the row of a
    /// table storing the input set, of the declared type (input 1). Only an
    /// implementation input: derivation replaces it by the read column.
    RowColumn(String),
    LiftLiteral,
    Unit,
    Literal(Datum),
    TypedLiteral {
        value: Datum,
        singleton: bool,
        duration: bool,
    },
    Member(Member),
    /// One name selected on several disjoint domains. After the receiver,
    /// each cell before the optional scope is a branch of the same function.
    PiecewiseMember(Member),
    Interface(Interface),
    NamedValue {
        key: NameKey,
        condition: Option<SelectionCondition>,
    },
    MetricFamily {
        key: NameKey,
        groups: Option<BTreeMap<String, Vec<NameKey>>>,
    },
    Namespace(String),
    CodeExport(CallableKey),
    Composition(Vec<String>),
    Scope(FileScope),
    /// Metric names listed by one view that `consumer` (`tq.use` or
    /// `include`) reads: `unknown` holds (option, name) pairs that name no
    /// metric of the namespace at selection.
    ImportOptions {
        consumer: String,
        import: crate::scope::Import,
        unknown: Vec<(String, String)>,
    },
    Binary {
        operator: Operator,
        operands: [Option<Datum>; 2],
    },
    Unary(Operator),
    Call {
        method: Method,
        arguments: Vec<Argument>,
    },
    Case,
    /// A value read on a branch where the subsequent predicates matched.
    Refine(Vec<bool>),
    OneOf,
    Product {
        named: bool,
        fields: Vec<Component>,
    },
    Defined,
    Image,
    PreparedProjection(Vec<String>),
    PreparedFields(Vec<String>),
    Witness,
    ImplementationRead(String),
    /// Check the writer for a physical address. For changes, an outer
    /// claim checks that writer against the arrival owner of the fact root.
    ImplementationWriter(String),
    /// A published table (reverse-sources.md «Таблица»): the object of its
    /// `(namespace, name)` key and the only record of its physical contract.
    /// Its inputs are the composition of the column formulas, the stored
    /// dimension, the row types, the slot expressions, then each explicit
    /// row condition, followed for a single nominal root by its BaseKey name
    /// and the selected metric when available. `binding` is the key of the
    /// contract and of its input names, `storage` the physical table or the
    /// finite catalog, `scope` the view of the declaring file and `name` the
    /// `namespace.name` of the table object.
    ImplementationRepresentation {
        binding: String,
        storage: crate::storage::bindings::Storage,
        scope: FileScope,
        name: String,
        /// Columns marked `tq.unused`: no expression reads them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        unused: Vec<String>,
        /// A fact may have no row (`optional = true`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        optional: bool,
        /// Maximum end-to-end lag in seconds. A change invalidates storage proofs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_lag: Option<u64>,
        /// Checked along with the equations before claiming a writer name.
        #[serde(default, skip_serializing_if = "crate::refresh::Fill::unmanaged")]
        fill: crate::refresh::Fill,
    },
    ImplementationColumn(String),
    /// Scalar role of a directly stored product on a physical row, before
    /// its predicate. Inputs are the read, the column and the widened type.
    ImplementationRole {
        column: String,
        roles: Vec<String>,
        carrier: crate::model::PhysicalType,
    },
    /// The value of a slot (semantics §5.3) on the read: the expression of
    /// its equation over the read columns (input 2), typed by its formula
    /// (the logical type never depends on the physical one).
    ImplementationSlot(String),
    /// Alternative physical recipes for one value on the same row.
    /// All inputs are cells. Only a consumer can specialize the choice.
    ImplementationChoice,
    /// Rule 4 proved the key's scalar type from a stored branch discriminator.
    DiscriminatedInverse,
    ImplementationRecovery {
        binding: String,
        recovery: Box<crate::storage::bindings::Recovery>,
    },
    Error(String),
    /// Validate an unpublished root (no inputs) or subset (one parent).
    /// This check has no nominal declaration key.
    CheckDimensionParent,
    /// Validate a root constructor's local key, including unpublished roots.
    BaseKeyType,
    /// An unnamed scalar image may acquire an implicit ID once its input
    /// resolves. A publication without a field destination must then fail.
    CheckFieldDestination {
        explicit: Option<Vec<String>>,
    },
    /// One declaration key, with the type of the raw ID and revision as inputs.
    HistoryFamily(NominalDeclKey),
    /// A declaration has no population. Its identity includes both schemas.
    Family {
        name: String,
        key: Type,
        revision: Type,
    },
    /// Own header, distinct target headers by CellId, then public aliases.
    FamilyHistory(Box<crate::history::Contract>),
    /// The decoder and its derived declarations for storage validation.
    FamilyChecks,
    /// The type of a direct link depends only on the target family header.
    ObjectType,
    /// A subset of the family's states. None is the system Deleted branch.
    HistoryBranch(Option<i64>),
    /// Inputs: family, branches in label order, their declared properties,
    /// and one Name subscription per branch's exact declaration domain.
    History,
    /// The batch registry of one family.
    HistoryBatch,
    /// A logical field of a history, key image, current set or batch.
    HistoryProjection(String),
    /// Exact state population, key, revision, version and raw ID.
    Current,
    /// Known stable keys of a family. Only enumeration reads incoming evidence.
    KnownKeys,
    KnownReference,
    #[cfg(test)]
    Fixture(crate::storage::test_support::FixtureOperation),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum SetRecipe {
    Base(BaseIdentity),
    Subset(NominalDeclKey),
    Node(crate::sets::Node<usize>),
    Structural(Type),
    /// A subset of the input that is disjoint from the family's other members.
    FamilyMember {
        family: NominalDeclKey,
        declaration: NominalDeclKey,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct AccessScope {
    pub key: NameKey,
    pub qualified: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Member {
    pub name: Option<String>,
    pub scope: Option<AccessScope>,
    pub condition: Option<SelectionCondition>,
    pub projection: bool,
    pub path: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Interface {
    pub name: Option<String>,
    pub scope: AccessScope,
    pub condition: Option<SelectionCondition>,
    pub members: Vec<String>,
    pub paths: Vec<Vec<String>>,
}

impl Interface {
    pub(crate) fn new(scope: AccessScope) -> Self {
        Self {
            name: None,
            scope,
            condition: None,
            members: vec![],
            paths: vec![],
        }
    }
}

impl Operation {
    pub(crate) fn is_lookup(&self) -> bool {
        matches!(
            self,
            Self::Member(_)
                | Self::PiecewiseMember(_)
                | Self::Interface(_)
                | Self::NamedValue { .. }
        )
    }

    pub(crate) fn condition(&self) -> Option<&SelectionCondition> {
        match self {
            Self::Member(member) | Self::PiecewiseMember(member) => member.condition.as_ref(),
            Self::Interface(interface) => interface.condition.as_ref(),
            Self::NamedValue { condition, .. } => condition.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn set_condition(&mut self, value: Option<SelectionCondition>) {
        match self {
            Self::Member(member) | Self::PiecewiseMember(member) => member.condition = value,
            Self::Interface(interface) => interface.condition = value,
            Self::NamedValue { condition, .. } => *condition = value,
            _ => unreachable!("selection condition on non-selection operation"),
        }
    }

    pub(crate) fn is_projection(&self) -> bool {
        matches!(
            self,
            Self::Member(Member {
                projection: true,
                ..
            })
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Argument {
    Input(usize),
    Dimension(usize),
    Scalar(Datum),
    Table(#[serde(with = "argument_table")] BTreeMap<TableKey, Argument>),
}
impl Argument {
    pub(crate) const NULL: Self = Self::Scalar(Datum::Null);

    pub(crate) fn input(&self) -> Option<usize> {
        match self {
            Self::Input(index) => Some(*index),
            _ => None,
        }
    }

    pub(crate) fn scalar(&self) -> Option<&Datum> {
        match self {
            Self::Scalar(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn value(&self) -> Option<&Datum> {
        self.scalar()
    }

    /// A scalar literal; diagnostics name what was given instead.
    pub(crate) fn literal(&self) -> Result<&Datum, crate::CoreError> {
        let given = match self {
            Self::Scalar(value) => return Ok(value),
            Self::Input(_) => "metric",
            Self::Dimension(_) => "dimension",
            Self::Table(_) => "table",
        };
        Err(format!("unsupported TypeQL literal type {given}").into())
    }

    pub(crate) fn table(&self) -> Option<&BTreeMap<TableKey, Self>> {
        match self {
            Self::Table(entries) => Some(entries),
            _ => None,
        }
    }

    pub(crate) fn option(&self, key: &str) -> Option<&Self> {
        self.table()?.get(&TableKey::Name(key.into()))
    }

    pub(crate) fn validate_option_names(
        &self,
        accepted: &[&str],
        context: &str,
    ) -> Result<(), crate::CoreError> {
        if let Some(table) = self.table() {
            crate::semantics::option_names(table.keys(), accepted, context)?;
        }
        Ok(())
    }

    pub(crate) fn is_null(&self) -> bool {
        matches!(self, Self::Scalar(Datum::Null))
    }
}

// JSON object keys cannot carry typed table keys. Store and inspect ordered entries.
mod argument_table {
    use super::*;

    pub(super) fn serialize<S: serde::Serializer>(
        table: &BTreeMap<TableKey, Argument>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(table)
    }

    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<TableKey, Argument>, D::Error> {
        Vec::<(TableKey, Argument)>::deserialize(deserializer)
            .map(|entries| entries.into_iter().collect())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum TableKey {
    Index(usize),
    Name(String),
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Component {
    pub name: Option<String>,
    pub value: Argument,
}

pub(crate) use crate::operations::Method;

pub(crate) fn prepared_fields(
    formula: &super::Formula,
) -> Option<(&super::CellId, impl Iterator<Item = (&str, &super::CellId)>)> {
    let Operation::PreparedFields(names) = &formula.operation else {
        return None;
    };
    let super::Input::Cell(domain) = formula.inputs.first()? else {
        return None;
    };
    let fields = names
        .iter()
        .zip(formula.inputs.iter().skip(1))
        .filter_map(|(name, input)| match input {
            super::Input::Cell(cell) => Some((name.as_str(), cell)),
            super::Input::Name(_) => None,
        });
    Some((domain, fields))
}

/// A saved return may wrap a local descriptor with a Name reference. A published
/// object already points to its underlying dimension and has no local fields.
pub(crate) fn prepared_descriptor(
    mut formula: super::Formula,
    mut fetch: impl FnMut(&super::CellId) -> Result<super::Formula, crate::CoreError>,
) -> Result<Option<(super::CellId, Vec<(String, super::CellId)>)>, crate::CoreError> {
    while matches!(formula.operation, Operation::NamedValue { .. }) {
        let Some(super::Input::Cell(selected)) = formula.inputs.first() else {
            return Ok(None);
        };
        formula = fetch(selected)?;
    }
    let value = prepared_fields(&formula).map(|(domain, fields)| {
        (
            *domain,
            fields
                .map(|(name, cell)| (name.to_owned(), *cell))
                .collect(),
        )
    });
    Ok(value)
}

/// One field of a local dimension, declared on the exact `domain`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct LocalField {
    pub domain: super::CellId,
    pub name: String,
    pub cell: super::CellId,
}

/// The fields a name read finds on a local dimension besides the visible
/// metrics: its own prepared fields, or, on a bare `one_of` or history, the
/// fields of its local branches, each on its own domain. A published object has no local
/// fields: its metrics are visible by the ordinary rule.
pub(crate) fn local_fields(
    formula: super::Formula,
    mut fetch: impl FnMut(&super::CellId) -> Result<super::Formula, crate::CoreError>,
) -> Result<Vec<LocalField>, crate::CoreError> {
    let mut fields = std::collections::BTreeSet::new();
    let mut pending = vec![formula];
    'dimensions: while let Some(mut formula) = pending.pop() {
        crate::interrupt::check()?;
        while let Operation::NamedValue { key, .. } = &formula.operation {
            if matches!(key, NameKey::Object { .. }) {
                continue 'dimensions;
            }
            let Some(super::Input::Cell(selected)) = formula.inputs.first() else {
                continue 'dimensions;
            };
            formula = fetch(selected)?;
        }
        if let Some((domain, own)) = prepared_fields(&formula) {
            fields.extend(own.map(|(name, cell)| LocalField {
                domain: *domain,
                name: name.to_owned(),
                cell: *cell,
            }));
            continue;
        }
        if matches!(formula.operation, Operation::History) {
            // The family is followed by one input for each branch, as many as
            // the schema subscriptions. A local branch is kept with the
            // formulas prepared on it; the projections of declared properties
            // are the history's own.
            let branches = formula
                .inputs
                .iter()
                .filter(|input| matches!(input, super::Input::Name(_)))
                .count();
            for input in formula.inputs.iter().skip(1).take(branches) {
                let super::Input::Cell(branch) = input else {
                    continue;
                };
                let branch = fetch(branch)?;
                let Some((domain, own)) = prepared_fields(&branch) else {
                    continue;
                };
                for (name, cell) in own {
                    if !matches!(fetch(cell)?.operation, Operation::HistoryProjection(_)) {
                        fields.insert(LocalField {
                            domain: *domain,
                            name: name.to_owned(),
                            cell: *cell,
                        });
                    }
                }
            }
            continue;
        }
        if matches!(formula.operation, Operation::OneOf) {
            for input in &formula.inputs {
                if let super::Input::Cell(branch) = input {
                    pending.push(fetch(branch)?);
                }
            }
        }
    }
    Ok(fields.into_iter().collect())
}
