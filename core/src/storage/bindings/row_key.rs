//! Row keys of stored representations (semantics §5.4, architecture §3.10).
//!
//! A key is inferred from the exact represented set and the stored logical
//! expressions, never from column names: it is a list of roles of stored
//! metric cells mapped to their current physical columns. Renaming a column
//! changes only that mapping.
use super::*;
use crate::table_key::ProvedRole;
pub(crate) use crate::table_key::{KeyProof, RowKeyRule};
use crate::semantic_plan::{identity::BuiltinKind, product::projections_cover, values::Completed};
use crate::sets::Node;
use cell_operation::Member;

impl RowKeyRule {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::InjectiveMetric => "injective metric",
            Self::Projections => "key projections",
            Self::SingleRow => "single row",
            Self::Explicit => "explicit key",
            Self::Ordinal => "catalog ordinal",
            Self::BranchDiscriminator => "branch discriminator",
        }
    }
}

/// One column of a row key.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowKeyPart {
    /// The stored metric's name in the representation view: the column of
    /// the physical read.
    pub name: String,
    /// The physical column the role currently maps to.
    pub column: String,
    /// The stored logical metric cell.
    pub metric: CellId,
    /// The path of logical product roles this column holds. Empty for
    /// a scalar key or an explicit column.
    pub role: Vec<String>,
    /// The user-facing role name: a named tuple field, or the metric name.
    pub role_name: String,
    /// Result type of the stored metric.
    pub dtype: Type,
}

/// A tuple component omitted from storage because the population proves
/// its exact value. Recovering a fact across populations needs this part
/// of the key as well as the columns in the physical row.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct FixedRole {
    pub metric: CellId,
    pub role: String,
    literal: crate::semantic_plan::TypeId,
    // The fingerprint above already identifies the typed literal and
    // role. Keep the witness needed to reconstruct an omitted component.
    #[serde(skip)]
    pub index: usize,
    #[serde(skip)]
    pub value: crate::datum::Datum,
    #[serde(skip)]
    pub dtype: Type,
}

/// Fixed components in logical key order. Preserve the exact encoding of
/// one component in old receipt, read and data-test fingerprints.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(untagged)]
pub(crate) enum FixedRoles {
    One(FixedRole),
    Several(Vec<FixedRole>),
}

impl FixedRoles {
    fn from_ordered(mut roles: Vec<FixedRole>) -> Option<Self> {
        match roles.len() {
            0 => None,
            1 => roles.pop().map(Self::One),
            _ => Some(Self::Several(roles)),
        }
    }

    pub(crate) fn as_slice(&self) -> &[FixedRole] {
        match self {
            Self::One(role) => std::slice::from_ref(role),
            Self::Several(roles) => roles,
        }
    }
}

/// The row key of a stored representation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowKey {
    pub rule: RowKeyRule,
    /// NULL in the only key column makes the row absent, unless the column is
    /// a tuple role that admits null: such a tuple is still a value of the key.
    pub null_excludes_row: bool,
    /// Key columns. Empty for a single-row representation and for a catalog,
    /// whose key is the record number.
    pub parts: Vec<RowKeyPart>,
    pub fixed: Option<FixedRoles>,
    /// Declared metrics (`inverse = true`) an injective-metric key relies on.
    pub premises: Vec<CellId>,
}

impl RowKey {
    /// Older readers dropped NULL in any unreduced one-column key. Keep
    /// receipts and check results reusable only for unchanged populations.
    pub(crate) fn population_rule(&self) -> std::borrow::Cow<'static, str> {
        let rule = self.rule.name();
        if !self.null_excludes_row && self.parts.len() == 1 && self.fixed.is_none() {
            format!("{rule}: tuple role").into()
        } else {
            rule.into()
        }
    }

    pub(crate) fn validate_managed(&self) -> Result<()> {
        if self.parts.is_empty() && self.rule != RowKeyRule::SingleRow {
            return Err("only a single-row refresh target can have an empty row key".into());
        }
        Ok(())
    }
}

impl KeyProof {
    pub(crate) fn of(key: &RowKey) -> Self {
        let parts = key.parts.iter();
        let fixed = key.fixed.iter().flat_map(FixedRoles::as_slice);
        Self {
            rule: key.rule.clone(),
            null_excludes_row: key.null_excludes_row,
            parts: parts
                .map(|part| (part.column.clone(), part.metric, part.role.clone(), part.role_name.clone()))
                .collect(),
            fixed: fixed
                .map(|role| ProvedRole {
                    metric: role.metric,
                    role: role.role.clone(),
                    literal: *role.literal.as_bytes(),
                    index: role.index,
                    value: role.value.clone(),
                    dtype: role.dtype.clone(),
                })
                .collect(),
            premises: key.premises.clone(),
        }
    }

    fn row_key(&self, fetch: &mut Fetch) -> Result<RowKey> {
        let mut parts = Vec::with_capacity(self.parts.len());
        for (column, metric, role, role_name) in &self.parts {
            let StaticType::Metric(dtype) = &fetch.cell(metric)?.result.r#type else {
                return Err(crate::CoreError::Internal("a row key column is not a metric".into()));
            };
            parts.push(RowKeyPart {
                name: column.clone(),
                column: column.clone(),
                metric: *metric,
                role: role.clone(),
                role_name: role_name.clone(),
                dtype: dtype.result.clone(),
            });
        }
        let fixed = self.fixed.iter().map(|proved| FixedRole {
            metric: proved.metric,
            role: proved.role.clone(),
            literal: crate::semantic_plan::TypeId::from_bytes(proved.literal),
            index: proved.index,
            value: proved.value.clone(),
            dtype: proved.dtype.clone(),
        });
        Ok(RowKey {
            rule: self.rule.clone(),
            null_excludes_row: self.null_excludes_row,
            parts,
            fixed: FixedRoles::from_ordered(fixed.collect()),
            premises: self.premises.clone(),
        })
    }
}

type Fetch<'a> = dyn crate::storage::ReadCells + 'a;

/// An explicit physical key does not change the cardinality of the domain.
pub(crate) fn unit_domain(dtype: &Type) -> Result<bool> {
    Ok(!dtype.is_empty()? && dtype.subtype(&Type::builtin(BuiltinKind::Unit))?)
}

/// Split the optional BaseKey subscription from a table's equation and
/// condition inputs, both when selecting its key again and when checking it.
pub(crate) fn representation_inputs(inputs: &[CellInput]) -> (&[CellInput], Option<CellId>) {
    use CellInput::{Cell, Name};
    use CellNameKey::Project;
    use ProjectName::BaseKey;
    match inputs {
        [rest @ .., Name(Project(BaseKey(_))), Cell(key)] => (rest, Some(*key)),
        [rest @ .., Name(Project(BaseKey(_)))] => (rest, None),
        _ => (inputs, None),
    }
}

/// The local key is Unit, but the root itself need not contain any fact.
/// Keep this separate from unit_domain and the required Unit total.
pub(crate) fn singleton_key(key: Option<CellId>, fetch: &mut Fetch) -> Result<bool> {
    let Some(key) = key else {
        return Ok(false);
    };
    match &fetch.cell(&key)?.result.r#type {
        StaticType::Metric(metric) => unit_domain(&metric.result),
        _ => Ok(false),
    }
}

/// A filter or image may have Unit as its upper bound without containing
/// the unit fact. Check coverage on the resolved population.
pub(crate) fn requires_unit(store: &Store, cell: &CellId) -> Result<bool> {
    let domain = store
        .cell_dimension_domain(cell)?
        .ok_or("missing single-row domain")?;
    let source = domain.population();
    Ok(source.is_unit()
        || (source.is_group() && source.observed_key().is_none())
        || domain.covers(&Domain::typed(Type::builtin(BuiltinKind::Unit)))?)
}

/// The metric under a selected member, a saved alias or a prepared or
/// published formula, which restricts its body to its domain.
fn underlying(metric: CellId, fetch: &mut Fetch) -> Result<(CellId, CellFormula)> {
    let mut metric = metric;
    loop {
        let (formula, value) = fetch.read(&metric)?;
        let Value::Metric(plan) = value.value else {
            return Ok((metric, formula));
        };
        if let (Operation::Formula { unique: false }, Some(CellInput::Cell(body))) =
            (&formula.operation, formula.inputs.get(1))
        {
            metric = *body;
            continue;
        }
        match (&formula.operation, plan.expression) {
            (Operation::NamedValue { .. }, Expr::Input(input))
            | (
                Operation::Member(_),
                Expr::Apply {
                    function: input, ..
                },
            ) => metric = input,
            _ => return Ok((metric, formula)),
        }
    }
}

/// The role path of the represented fact value that a stored metric holds.
/// A prepared projection of an image holds its role. A cube combines the
/// branch images with `case`: when every arm is the same projection of its
/// branch, the default is null, the role is never null and neither is the
/// result, every fact gets its own role value.
pub(crate) fn projection(
    domain: &Type,
    metric: &CellId,
    null: &Type,
    fetch: &mut Fetch,
) -> Result<Option<Vec<String>>> {
    let (selected, formula) = underlying(*metric, fetch)?;
    let (path, case) = match formula.operation {
        Operation::PreparedProjection(path) => (path, false),
        Operation::Member(Member {
            projection: true, ..
        }) => {
            let Some((_, path)) = crate::semantic_plan::subject::fact_projection(selected, fetch)? else {
                return Ok(None);
            };
            (path, false)
        }
        Operation::Case => {
            let values = formula
                .inputs
                .iter()
                .map(|input| match input {
                    CellInput::Cell(cell) => Some(*cell),
                    CellInput::Name(_) => None,
                })
                .collect::<Option<Vec<_>>>();
            let Some([_, arms @ .., default]) = values.as_deref() else {
                return Ok(None);
            };
            if arms.is_empty() || arms.len() % 2 != 0 {
                return Ok(None);
            }
            let (_, default) = fetch.read(default)?;
            let default_null = match &default.r#type {
                StaticType::Metric(dtype) => dtype.result.subtype(null)?,
                StaticType::Literal(dtype) => dtype.subtype(null)?,
                _ => false,
            };
            if !default_null {
                return Ok(None);
            }
            let mut path = None;
            for value in arms.iter().skip(1).step_by(2) {
                let (_, formula) = underlying(*value, fetch)?;
                let Operation::PreparedProjection(arm) = formula.operation else {
                    return Ok(None);
                };
                if path.get_or_insert_with(|| arm.clone()) != &arm {
                    return Ok(None);
                }
            }
            (path.expect("a case arm"), true)
        }
        _ => return Ok(None),
    };
    let (_, value) = fetch.read(metric)?;
    let Value::Metric(plan) = value.value else {
        return Ok(None);
    };
    let mut role = domain.clone();
    for name in &path {
        let Some(component) = role.role_projection(name, null)? else {
            return Ok(None);
        };
        role = component.dtype;
    }
    // A null where the role is never null would lose the role value; a
    // nullable role is accepted only from a projection itself.
    let total = !plan.properties.nullable || !role.disjoint(null)?;
    let exact = !case || (!plan.properties.nullable && role.disjoint(null)?);
    Ok((total && exact).then_some(path))
}

/// A total metric marked unique, through published aliases: a published
/// formula restricts its body to its declared domain, which keeps
/// injectivity (semantics §5.4.1, rule 3).
fn declared_unique(metric: &CellId, fetch: &mut Fetch) -> Result<bool> {
    let mut metric = *metric;
    loop {
        let (formula, value) = fetch.read(&metric)?;
        let Value::Metric(plan) = value.value else {
            return Ok(false);
        };
        if plan.properties.nullable {
            return Ok(false);
        }
        if plan.unique {
            return Ok(true);
        }
        metric = match (&formula.operation, formula.inputs.get(1), plan.expression) {
            (Operation::Formula { unique: false }, Some(CellInput::Cell(body)), _) => *body,
            (Operation::NamedValue { .. }, _, Expr::Input(input)) => input,
            _ => return Ok(false),
        };
    }
}

/// Named fields of a product type or of the products of a union.
fn named_fields(dtype: &Type) -> Vec<crate::sets::Component<Type>> {
    match dtype.logical_node() {
        Some(Node::Product { fields, .. }) => fields.clone(),
        Some(Node::Union { parts }) => parts
            .iter()
            .map(named_fields)
            .find(|fields| !fields.is_empty())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn is_product(dtype: &Type, null: &Type) -> Result<bool> {
    Ok(dtype.has_product_type() && !dtype.subtype(null)?)
}

/// Infers the row key of a representation of `domain` storing `members`.
/// `table` is `None` for a finite catalog.
pub(crate) fn infer_row_key(
    table: Option<&str>,
    domain_cell: &CellId,
    domain: &Completed,
    singleton: bool,
    members: &[(String, CellId)],
    explicit: Option<&[String]>,
    fetch: &mut Fetch,
) -> Result<RowKey> {
    let Some(table) = table else {
        return Ok(RowKey {
            rule: RowKeyRule::Ordinal,
            null_excludes_row: false,
            parts: vec![],
            fixed: None,
            premises: vec![],
        });
    };
    let physical = members
        .iter()
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    let part = |index: usize,
                role: Vec<String>,
                role_name: Option<String>,
                fetch: &mut Fetch|
     -> Result<RowKeyPart> {
        let (name, metric) = &members[index];
        let (_, value) = fetch.read(metric)?;
        let StaticType::Metric(dtype) = value.r#type else {
            return Err("stored column must represent a metric".into());
        };
        Ok(RowKeyPart {
            name: name.clone(),
            column: physical[index].clone(),
            metric: *metric,
            role,
            role_name: role_name.unwrap_or_else(|| name.clone()),
            dtype: dtype.result,
        })
    };
    let StaticType::Set(dtype) = &domain.r#type else {
        return Err(match &domain.value {
            Value::Error(cause) => cause.clone().into(),
            _ => "materialized_as expects a dimension".into(),
        });
    };
    if explicit.is_none_or(|key| key.is_empty()) && (singleton || unit_domain(dtype)?) {
        return Ok(RowKey {
            rule: RowKeyRule::SingleRow,
            null_excludes_row: false,
            parts: vec![],
            fixed: None,
            premises: vec![],
        });
    }
    // History.id alone repeats at every revision. Its image and current
    // view instead identify facts by all components of the original ID.
    // A user key may permute these roles or select another direct copy.
    if let Some(history) = super::history::materialized_domain(*domain_cell, fetch)? {
        if let Some(key) = history_key(&history, domain_cell, members, explicit, &part, fetch)? {
            return Ok(key);
        }
    }
    let null = Type::builtin(BuiltinKind::Null);
    if let Some(explicit) = explicit {
        let mut parts = Vec::new();
        for column in explicit {
            let index = physical
                .iter()
                .position(|name| name == column)
                .ok_or_else(|| {
                    format!("row key column {column} is not a stored column of table {table}")
                })?;
            parts.push(part(index, vec![], None, fetch)?);
        }
        // The user promises uniqueness, not that a complete tuple encoded
        // in its single role should lose the fact with a NULL role. A role
        // whose type has no null cannot be NULL on a row of a fact.
        let null_excludes_row = if let [key] = parts.as_slice() {
            let selected = [(key.name.clone(), key.metric)];
            let projected = dtype.has_product_type()
                && fact_projections(dtype, &selected, fetch)?
                    .is_some_and(|paths| paths.iter().any(|(_, path)| !path.is_empty()));
            !null.subtype(&key.dtype)?
                || !projected
                    && tuple_key(domain_cell, &selected, &|_, _, _, _| Ok(key.clone()), fetch)?
                        .is_none()
        } else {
            false
        };
        return Ok(RowKey {
            rule: RowKeyRule::Explicit,
            null_excludes_row,
            parts,
            fixed: None,
            premises: vec![],
        });
    }
    // A stored total injective metric (declared or derived by rule 3 of
    // semantics §5.4.1) identifies each fact by one column.
    // A declared inverse, its restriction or a published alias of one is
    // marked unique by the evaluator; the invertibility rules add derived ones.
    for (index, (_, metric)) in members.iter().enumerate() {
        let unique = declared_unique(metric, fetch)?;
        let proof = crate::invertibility::invertibility(metric, fetch)?;
        if unique || proof.is_some() {
            return Ok(RowKey {
                rule: RowKeyRule::InjectiveMetric,
                null_excludes_row: true,
                parts: vec![part(index, vec![], None, fetch)?],
                fixed: None,
                premises: proof
                    .map(|proof| proof.premises.into_iter().collect())
                    .unwrap_or_default(),
            });
        }
    }
    if let Some(key) = tuple_key(domain_cell, members, &part, fetch)? {
        return Ok(key);
    }
    let name = dtype.subject_name()?;
    if let Some(key) = branch_key(table, dtype, members, &part, fetch)? {
        return Ok(key);
    }
    if !is_product(dtype, &null)? {
        return Err(format!(
            "ключ строки {table} не выведен: не сохранена ни одна тотальная инъективная метрика {name}; сохраните её или укажите key"
        )
        .into());
    }
    // The facts of an image, a grouping or a cube are values of their `by`
    // key: the stored projections of every role determine the fact.
    let fields = named_fields(dtype);
    if let Some(projections) = fact_projections(dtype, members, fetch)? {
        let mut parts = Vec::new();
        for (index, path) in projections {
            let role_name = match path.as_slice() {
                [role] => Some(role.clone()),
                _ => None,
            };
            parts.push(part(index, path, role_name, fetch)?);
        }
        return Ok(RowKey {
            rule: RowKeyRule::Projections,
            null_excludes_row: false,
            parts,
            fixed: None,
            premises: vec![],
        });
    }
    let mut paths = BTreeSet::new();
    for (_, metric) in members {
        if let Some(path) = projection(dtype, metric, &null, fetch)? {
            paths.insert(path);
        }
    }
    let mut missing = Vec::new();
    for field in &fields {
        let mut path = vec![field.name.clone()];
        if !projections_cover(&field.dtype, &mut path, &paths, &null)? {
            missing.push(field.name.clone());
        }
    }
    Err(format!(
        "ключ строки {table} не выведен: не сохранены роли ключа {} множества {name}; сохраните их или укажите key",
        missing.join(", ")
    )
    .into())
}

fn history_key(
    history: &crate::history::Domain,
    domain: &CellId,
    members: &[(String, CellId)],
    explicit: Option<&[String]>,
    part: &dyn Fn(usize, Vec<String>, Option<String>, &mut Fetch) -> Result<RowKeyPart>,
    fetch: &mut Fetch,
) -> Result<Option<RowKey>> {
    use super::history::{key_paths, projections, same_carrier, selected_copy};
    use crate::semantic_plan::evaluation::Evaluator;
    let paths = key_paths(history)?;
    if paths.is_empty() {
        if explicit.is_some_and(|key| !key.is_empty()) {
            return Err("a history population with an empty ID uses the empty row key".into());
        }
        return Ok(Some(RowKey {
            rule: RowKeyRule::SingleRow,
            null_excludes_row: false,
            parts: vec![],
            fixed: None,
            premises: vec![],
        }));
    }
    let whole_id = paths.len() == 1 && paths[0] == ["id"];
    let columns = projections(history, members, false, fetch)?;
    if matches!(
        history.kind,
        crate::history::Kind::History | crate::history::Kind::Branch(_)
    ) && explicit.is_some_and(|key| {
        key.len() != paths.len()
            || paths.iter().any(|path| match path.as_slice() {
                [reserved] => !key.contains(reserved),
                _ => !columns
                    .get(path)
                    .is_some_and(|copies| selected_copy(copies, members, Some(key)).is_some()),
            })
    }) {
        return Err("history row key requires all ID components and revision".into());
    }
    let mut parts = Vec::new();
    let mut missing = BTreeMap::new();
    for (index, path) in paths.into_iter().enumerate() {
        if let Some(column) = columns
            .get(&path)
            .and_then(|copies| selected_copy(copies, members, explicit))
        {
            let role = path.join(".");
            parts.push(part(column, path, Some(role), fetch)?);
        } else {
            missing.insert(path, index);
        }
    }
    if parts.is_empty() || explicit.is_some_and(|key| key.len() != parts.len()) {
        return Ok(None);
    }
    // Collect exact literal premises once along the whole chain. Filters
    // need not occur in the same order as the roles of the logical ID.
    let mut fixed = Vec::with_capacity(missing.len());
    let mut slice = *domain;
    while !missing.is_empty() {
        let Some((parent, test)) = Evaluator::filter_test(slice, fetch)? else {
            let formula = fetch.cell(&slice)?.formula.clone();
            let Some((parent, _)) = crate::semantic_plan::subject::filter_inputs(formula, fetch)? else {
                return Ok(None);
            };
            slice = parent;
            continue;
        };
        slice = parent;
        let Some(Node::Literal { value, .. }) = test.bound.logical_node() else {
            continue;
        };
        let Some((owner, path)) = crate::history::projection(test.subject, fetch)? else {
            continue;
        };
        if !same_carrier(history, &owner) {
            continue;
        }
        let Some(index) = missing.remove(&path) else {
            continue;
        };
        let metric = test.subject;
        fixed.push(FixedRole {
            metric,
            role: path.join("."),
            index,
            literal: test.bound.identity(),
            value: value.clone(),
            dtype: test.entire,
        });
    }
    fixed.sort_by_key(|role| role.index);
    Ok(Some(RowKey {
        rule: RowKeyRule::InjectiveMetric,
        null_excludes_row: whole_id,
        parts,
        fixed: FixedRoles::from_ordered(fixed),
        premises: vec![],
    }))
}

/// A total injective tuple-valued metric of the stored set whose roles are
/// stored component by component (rule 2 with the injective metric), or
/// fixed by the literal filter of a stored part (rule 7). A tuple with a
/// null component is still a value of the key.
fn tuple_key(
    domain: &CellId,
    members: &[(String, CellId)],
    part: &dyn Fn(usize, Vec<String>, Option<String>, &mut Fetch) -> Result<RowKeyPart>,
    fetch: &mut Fetch,
) -> Result<Option<RowKey>> {
    use crate::semantic_plan::subject::term;
    let mut groups: BTreeMap<CellId, BTreeMap<String, usize>> = BTreeMap::new();
    for (index, (_, metric)) in members.iter().enumerate() {
        if let Some((parent, Some(role))) = term(metric, fetch)?.direct_slot() {
            groups
                .entry(parent)
                .or_default()
                .entry(role)
                .or_insert(index);
        }
    }
    if groups.is_empty() {
        return Ok(None);
    }
    let test = crate::semantic_plan::evaluation::Evaluator::filter_test(*domain, fetch)?;
    let fixed = match test.as_ref().and_then(|(_, test)| {
        let Node::Literal { value, .. } = test.bound.logical_node()? else {
            return None;
        };
        Some((test, value))
    }) {
        Some((test, value)) => term(&test.subject, fetch)?
            .direct_slot()
            .and_then(|(metric, role)| Some((metric, role?, test.bound.identity(), value))),
        None => None,
    };
    let null = Type::builtin(BuiltinKind::Null);
    for (parent, roles) in groups {
        let Some(proof) = crate::invertibility::invertibility(&parent, fetch)? else {
            continue;
        };
        let StaticType::Metric(dtype) = fetch.read(&parent)?.1.r#type else {
            continue;
        };
        let fields = named_fields(&dtype.result.without_null(&null)?);
        if fields.is_empty() {
            continue;
        }
        let fixed = fixed.as_ref().and_then(|(metric, role, literal, value)| {
            if *metric != parent || roles.contains_key(role) {
                return None;
            }
            let index = fields.iter().position(|field| field.name == *role)?;
            Some(FixedRole {
                metric: *metric,
                role: role.clone(),
                literal: *literal,
                index,
                value: (*value).clone(),
                dtype: fields[index].dtype.clone(),
            })
        });
        let covered = fields.iter().all(|field| {
            roles.contains_key(&field.name)
                || fixed.as_ref().is_some_and(|part| part.role == field.name)
        });
        if !covered {
            continue;
        }
        let mut parts = Vec::new();
        for field in &fields {
            if let Some(index) = roles.get(&field.name) {
                parts.push(part(*index, vec![], Some(field.name.clone()), fetch)?);
            }
        }
        return Ok(Some(RowKey {
            rule: RowKeyRule::InjectiveMetric,
            null_excludes_row: false,
            parts,
            fixed: fixed.map(FixedRoles::One),
            premises: proof.premises.into_iter().collect(),
        }));
    }
    Ok(None)
}

/// The row key of a union of bases (semantics §5.4): a common key whose
/// restriction to every branch is a total injective metric of that branch,
/// with stored `fact:is(Branch)` discriminators for every branch but one.
/// Equal IDs of different branches stay different rows.
fn branch_key(
    table: &str,
    dtype: &Type,
    members: &[(String, CellId)],
    part: &dyn Fn(usize, Vec<String>, Option<String>, &mut Fetch) -> Result<RowKeyPart>,
    fetch: &mut Fetch,
) -> Result<Option<RowKey>> {
    use crate::recoverability::{bases, branch_keys};
    use crate::semantic_plan::subject::{term, Term};
    let Some(bases) = bases(dtype)? else {
        return Ok(None);
    };
    if bases.len() < 2 {
        return Ok(None);
    }
    let mut common = None;
    'members: for (index, (_, metric)) in members.iter().enumerate() {
        let Some(cases) = branch_keys(metric, fetch)? else {
            continue;
        };
        if cases.len() != bases.len() {
            continue;
        }
        let mut premises = Vec::new();
        for (_, key) in &cases {
            match crate::invertibility::invertibility(key, fetch)? {
                Some(proof) => premises.extend(proof.premises),
                None => continue 'members,
            }
        }
        common = Some((index, cases, premises));
        break;
    }
    let union = dtype.presentation()?;
    let missing = || -> crate::CoreError {
        format!(
            "ключ строки {table} не выведен: {union} имеют пересекающиеся ID; нужен различитель ветви или key"
        )
        .into()
    };
    let Some((index, cases, premises)) = common else {
        return Err(missing());
    };
    let mut discriminators = Vec::new();
    let mut undiscriminated = 0;
    for (set, _) in &cases {
        let mut found = None;
        'columns: for (position, (_, metric)) in members.iter().enumerate() {
            // A stored `fact:is(Branch)` or a rule-6 `case` column (T2).
            let stored_term = term(metric, fetch)?;
            for (value, stored) in crate::recoverability::discriminated(&stored_term, fetch)? {
                let fact = match value {
                    Term::Leaf(cell) => matches!(fetch.read(&cell)?.1.value, Value::Set { .. }),
                    _ => false,
                };
                if fact && stored == *set {
                    found = Some(position);
                    break 'columns;
                }
            }
        }
        match found {
            Some(position) if discriminators.contains(&position) => {}
            Some(position) => discriminators.push(position),
            None => undiscriminated += 1,
        }
    }
    if undiscriminated > 1 {
        return Err(missing());
    }
    let mut parts = Vec::new();
    for position in discriminators {
        parts.push(part(position, vec![], None, fetch)?);
    }
    parts.push(part(index, vec![], None, fetch)?);
    Ok(Some(RowKey {
        rule: RowKeyRule::BranchDiscriminator,
        null_excludes_row: false,
        parts,
        fixed: None,
        premises,
    }))
}

/// The stored projections that determine every fact of an image, a
/// grouping or a cube, whose fact is the value of its `by` key: a minimal
/// covering set as (member index, role path), in role order. A scalar image
/// is covered by its identity projection (the empty path).
pub(crate) fn fact_projections(
    dtype: &Type,
    members: &[(String, CellId)],
    fetch: &mut Fetch,
) -> Result<Option<Vec<(usize, Vec<String>)>>> {
    fact_projections_on(dtype, members, None, fetch)
}

/// A recovery view can also contain metrics applicable to only some of
/// its facts. A projection identifies a target only if it covers the whole
/// target. In particular, two scalar images can share a type without
/// enumerating the same values.
pub(crate) fn fact_projections_on(
    dtype: &Type,
    members: &[(String, CellId)],
    target: Option<&crate::semantic_plan::domains::Domain>,
    fetch: &mut Fetch,
) -> Result<Option<Vec<(usize, Vec<String>)>>> {
    use crate::semantic_plan::domains::Domain;
    let null = Type::builtin(BuiltinKind::Null);
    let mut stored = BTreeMap::<Vec<String>, usize>::new();
    for (index, (_, metric)) in members.iter().enumerate() {
        if let Some(path) = projection(dtype, metric, &null, fetch)? {
            if let Some(target) = target {
                let Some(domain) = Domain::metric_cell(metric, fetch)? else {
                    continue;
                };
                if !domain.covers(target)? {
                    continue;
                }
            }
            stored.entry(path).or_insert(index);
        }
    }
    let mut paths = stored.keys().cloned().collect::<BTreeSet<_>>();
    if !projections_cover(dtype, &mut vec![], &paths, &null)? {
        return Ok(None);
    }
    for path in stored.keys() {
        let mut needed = paths.clone();
        needed.remove(path);
        if projections_cover(dtype, &mut vec![], &needed, &null)? {
            paths = needed;
        }
    }
    Ok(Some(
        stored
            .into_iter()
            .filter(|(path, _)| paths.contains(path))
            .map(|(path, index)| (index, path))
            .collect(),
    ))
}

impl Store {
    pub(crate) fn singleton_root(&self, dtype: &Type) -> Result<bool> {
        match dtype.nominal_roots().as_deref() {
            Some([root]) => singleton_key(self.cell_base_key(root)?, &mut self.fetch()),
            _ => Ok(false),
        }
    }

    /// The row key of a current representation binding (`None` for a
    /// recovery), as proved when the table was published.
    pub(crate) fn row_key(&self, binding: &str) -> Result<Option<RowKey>> {
        self.observe_read(|reads| reads.binding(binding));
        let address = CellNameKey::Project(ProjectName::Binding(binding.into()));
        let Some(name) = self.cell_stored_name(&address)? else {
            return Err("selected physical source no longer exists".into());
        };
        let Some((cell, table)) = self.contract_cell(&name.cell)? else {
            return Ok(None);
        };
        if !matches!(table.formula.operation, Operation::ImplementationRepresentation { .. }) {
            return Ok(None);
        }
        match &table.result.value {
            Value::Table(proof) => proof.row_key(&mut self.fetch()).map(Some),
            Value::Error(cause) => Err(cause.clone().into()),
            _ => Err(crate::CoreError::Internal(format!("table {cell} has no row key"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract_fingerprint::{data_test_v1, refresh_v1};

    #[test]
    fn every_fixed_role_affects_fingerprints_and_legacy_encoding_is_stable() -> Result<()> {
        let role = |index: usize, name: &str, value: &str| -> Result<FixedRole> {
            let dtype = Type::builtin(BuiltinKind::String);
            let value = Datum::String(value.into());
            Ok(FixedRole {
                metric: CellId::fixture("id"),
                index,
                role: name.into(),
                literal: dtype.literal(&value)?.identity(),
                value,
                dtype,
            })
        };
        let tenant = role(1, "id.tenant", "A")?;
        let single = FixedRoles::from_ordered(vec![tenant.clone()]).unwrap();
        assert_eq!(refresh_v1(&tenant)?, refresh_v1(&single)?);
        assert_eq!(data_test_v1(&tenant)?, data_test_v1(&single)?);
        let pair = |zone: &str| -> Result<FixedRoles> {
            Ok(FixedRoles::from_ordered(vec![tenant.clone(), role(2, "id.zone", zone)?]).unwrap())
        };
        let east = pair("east")?;
        let west = pair("west")?;
        assert_ne!(refresh_v1(&east)?, refresh_v1(&west)?);
        assert_ne!(data_test_v1(&east)?, data_test_v1(&west)?);
        assert_ne!(east, west);
        Ok(())
    }
}
