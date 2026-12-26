//! History is a recipe over declarations, not a catalog of observed rows.
//! All of the views below are reconstructed from immutable inputs. In particular
//! adding a branch replaces the recipe but never the nominal family of a key.
use crate::{
    operations::Method,
    semantic_plan::{
        identity::{BaseIdentity, NominalDeclKey},
        source::{self, ResolvedSource},
        subject::{cells, member_inputs},
        values::{StaticType, Value},
        Expr, Type,
    },
    storage::{
        cell_operation::{Argument, Component, Operation},
        CellFormula, CellId, CellInput, ReadCells,
    },
};
use std::collections::{BTreeMap, BTreeSet};

mod contract;
pub(crate) mod predicate;
pub(crate) use contract::{family_name, Contract, Field, FieldSource};
pub(crate) use contract::{family_label, link_target, state_root};

type Result<T> = std::result::Result<T, crate::CoreError>;
type Fields = BTreeMap<String, CellId>;

/// (Public metric, physical history role). Keep the storage protocol stable.
pub(crate) const BATCH_FIELDS: [(&str, &str); 4] = [
    ("batch_id", "id"),
    ("generation", "generation"),
    ("published_at", "published_at"),
    ("breaking", "breaking"),
];
/// `H.version` on the branch of states that fit no live branch, whatever
/// label their input row has.
pub(crate) const ERROR: i64 = -2;

/// The declared name of a branch.
pub(crate) fn branch_name(label: Option<i64>) -> String {
    match label {
        None => "deleted".into(),
        Some(ERROR) => "error".into(),
        Some(version) => version.to_string(),
    }
}

const STATE_FIELDS: [&str; 5] = ["id", "key", "revision", "version", "batch"];

pub(crate) fn structural_role(name: &str) -> bool {
    STATE_FIELDS.contains(&name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Branch(Option<i64>),
    History,
    Filtered,
    Identity,
    Known,
    Current,
}

#[derive(Clone, Debug)]
pub(crate) struct Domain {
    /// The exact set constructor, beneath descriptor and object aliases.
    pub cell: CellId,
    pub family: NominalDeclKey,
    pub kind: Kind,
    pub id: Type,
    pub revision: Type,
    pub fields: Fields,
    /// Only declared source properties, never arbitrary visible formulas.
    pub branches: BTreeMap<i64, Fields>,
    pub variants: BTreeMap<Option<i64>, CellId>,
    /// Ordered family decoder. Legacy histories use their input table's order.
    pub contract: Option<Contract>,
    /// Only a Known expression points back to its own states.
    pub(crate) own_history: Option<CellId>,
    pub state_key: Option<CellId>,
    pub(crate) declaration: CellId,
}

const HISTORY_NAMESPACE: &str = "@sdk";

// The SDK namespace cannot be used for user publications. Length-prefixing
// keeps file namespaces, punctuation and similar spellings unambiguous.
pub(crate) fn role(family: &NominalDeclKey, role: &str) -> NominalDeclKey {
    if role == "key" && family_label(family).is_some() {
        return NominalDeclKey {
            namespace: HISTORY_NAMESPACE.into(),
            name: family.name.replacen("State:", "Object:", 1),
        };
    }
    NominalDeclKey {
        namespace: HISTORY_NAMESPACE.into(),
        name: format!(
            "history:{role}:{}:{}{}",
            family.namespace.len(),
            family.namespace,
            family.name
        ),
    }
}

/// Recover the family only from the reserved nominal key carrier.
pub(crate) fn key_family(root: &NominalDeclKey) -> Option<NominalDeclKey> {
    if root.namespace == HISTORY_NAMESPACE && root.name.starts_with("Object:") {
        return Some(NominalDeclKey {
            namespace: HISTORY_NAMESPACE.into(),
            name: root.name.replacen("Object:", "State:", 1),
        });
    }
    family_of(root, "history:key:")
}

pub(crate) fn batch_family(root: &NominalDeclKey) -> Option<NominalDeclKey> {
    family_of(root, "history:batch:")
}

fn family_of(root: &NominalDeclKey, prefix: &str) -> Option<NominalDeclKey> {
    if root.namespace != HISTORY_NAMESPACE {
        return None;
    }
    let (length, rest) = root.name.strip_prefix(prefix)?.split_once(':')?;
    let (namespace, name) = rest.split_at_checked(length.parse().ok()?)?;
    Some(NominalDeclKey {
        namespace: namespace.into(),
        name: name.into(),
    })
}

/// History branch, key and current populations are nominal subsets in
/// the reserved history namespace. Their union can include Null or several
/// target populations. Batch is a separate structural type, not a subset.
pub(crate) fn reference_type(dtype: &Type) -> bool {
    use crate::sets::Node;
    match dtype {
        Type::Base(BaseIdentity::Declared(root)) if key_family(root).is_some() => true,
        Type::OpaqueSubset(subset) => {
            subset.declaration.namespace == HISTORY_NAMESPACE || reference_type(&subset.parent)
        },
        _ => match dtype.logical_node() {
            Some(Node::Union { parts } | Node::Intersection { parts }) => {
                parts.iter().any(reference_type)
            }
            Some(Node::Refinement { parent, .. }) => reference_type(parent),
            _ => false,
        },
    }
}

pub(crate) fn recipe(op: Operation, inputs: impl IntoIterator<Item = CellId>) -> CellFormula {
    CellFormula {
        operation: op,
        inputs: inputs.into_iter().map(CellInput::Cell).collect(),
    }
}

pub(crate) fn field(domain: CellId, name: &str) -> CellFormula {
    recipe(Operation::HistoryProjection(name.into()), [domain])
}

pub(crate) fn state_key(history: CellId) -> Result<CellFormula> {
    let roles = ["id", "revision"];
    let fields = roles
        .iter()
        .enumerate()
        .map(|(index, role)| Component {
            name: Some((*role).into()),
            value: Argument::Input(index),
        })
        .collect();
    Ok(recipe(
        Operation::Product {
            named: true,
            fields,
        },
        [field(history, "id").id()?, field(history, "revision").id()?],
    ))
}

/// The saved key metric is shared by the whole history and every slice.
/// Inspect its result directly: a key lookup need not revisit versions or
/// payload declarations, nor duplicate the product layout in SQL.
pub(crate) fn state_key_type(cell: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Type>> {
    let owner = unwrapped(cell, fetch)?;
    if !matches!(fetch.cell(&owner)?.formula.operation, Operation::History | Operation::FamilyHistory(_)) {
        return Ok(None);
    }
    let key = fetch.cell(&state_key(owner)?.id()?)?;
    match &key.result.r#type {
        StaticType::Metric(metric) => Ok(Some(metric.result.clone())),
        _ => Err("invalid history state key type".into()),
    }
}

/// The stable key belongs to a Known fact even before its first revision.
/// Restrict this proof to the structural field of the complete Known set.
pub(crate) fn is_known_key(metric: &CellId, fetch: &mut dyn ReadCells) -> Result<bool> {
    let field = fetch.cell(metric)?;
    if !matches!(&field.formula.operation, Operation::HistoryProjection(role) if role == "id") {
        return Ok(false);
    }
    let owner = unwrapped(input(&field.formula)?, fetch)?;
    Ok(matches!(
        fetch.cell(&owner)?.formula.operation,
        Operation::KnownKeys | Operation::ObjectType
    ))
}

/// `K.latest` is computed from the states themselves (semantics §4.4):
/// without a history of the key it is null, and a present value is an
/// accepted state. Reading it through a reference keeps that.
pub(crate) fn is_latest_state(cell: &CellId, fetch: &mut dyn ReadCells) -> Result<bool> {
    let cell = unwrapped(*cell, fetch)?;
    let node = fetch.cell(&cell)?;
    match &node.formula.operation {
        Operation::HistoryProjection(name) if name == "latest" => {
            Ok(domain(input(&node.formula)?, fetch)?.is_some_and(|d| d.kind == Kind::Known))
        }
        Operation::Member(member) if !member.projection => {
            match member_inputs(&node.formula, fetch)? {
                Some((_, field)) => is_latest_state(&field, fetch),
                None => Ok(false),
            }
        }
        _ => Ok(false),
    }
}

pub(crate) fn is_state_key(formula: &CellFormula, fetch: &mut dyn ReadCells) -> Result<bool> {
    let Some(CellInput::Cell(id)) = formula.inputs.first() else {
        return Ok(false);
    };
    let cell = fetch.cell(id)?;
    let Operation::HistoryProjection(name) = &cell.formula.operation else {
        return Ok(false);
    };
    if name != "id" {
        return Ok(false);
    }
    let history = input(&cell.formula)?;
    Ok(matches!(
        fetch.cell(&history)?.formula.operation,
        Operation::History | Operation::FamilyHistory(_) | Operation::HistoryBranch(_)
    ) && state_key(history)? == *formula)
}

fn input(formula: &CellFormula) -> Result<CellId> {
    match formula.inputs.first() {
        Some(CellInput::Cell(cell)) => Ok(*cell),
        _ => Err("history operation has no input".into()),
    }
}

pub(crate) fn unwrapped(mut cell: CellId, fetch: &mut dyn ReadCells) -> Result<CellId> {
    loop {
        let node = fetch.cell(&cell)?;
        if matches!(
            node.formula.operation,
            Operation::CheckFieldDestination { .. }
        ) && matches!(node.result.r#type, StaticType::Error)
        {
            return Ok(cell);
        }
        if !matches!(
            node.formula.operation,
            Operation::NamedValue { .. }
                | Operation::PreparedFields(_)
                | Operation::CheckFieldDestination { .. }
        ) {
            return Ok(cell);
        }
        let Some(CellInput::Cell(next)) = node.formula.inputs.first() else {
            return Ok(cell);
        };
        cell = *next;
    }
}

/// One property of a history family. A branch declares it, and the family
/// projects it onto its wider populations. Every such cell computes the same
/// value on a shared fact, so they are one function and never competing
/// definitions. A user formula over any of them is a new function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FamilyFunction {
    pub(crate) family: CellId,
    pub(crate) name: String,
    /// Namespace of the branch declarations of a payload property. Two
    /// namespaces declare two independent properties under one name. A
    /// structural role belongs to the family itself and has none.
    pub(crate) namespace: Option<String>,
    /// States and stable keys are different facts with different functions.
    pub(crate) states: bool,
}

/// Family functions of the candidates of one selection. Each history is
/// described once, however many of its projections are candidates.
#[derive(Default)]
pub(crate) struct FamilyFunctions {
    owners: BTreeMap<CellId, Option<Domain>>,
}

impl FamilyFunctions {
    /// Recognise the property by its operation and family declaration, never
    /// by the spelling of a visible name.
    pub(crate) fn of(
        &mut self,
        metric: CellId,
        fetch: &mut dyn ReadCells,
    ) -> Result<Option<FamilyFunction>> {
        let node = fetch.cell(&metric)?;
        let Some(CellInput::Cell(owner)) = node.formula.inputs.first() else {
            return Ok(None);
        };
        match &node.formula.operation {
            Operation::SourceField { key, .. } => {
                let branch = unwrapped(*owner, fetch)?;
                let branch = fetch.cell(&branch)?;
                let (Operation::HistoryBranch(Some(_)), Some(CellInput::Cell(family))) =
                    (&branch.formula.operation, branch.formula.inputs.first())
                else {
                    return Ok(None);
                };
                Ok(Some(FamilyFunction {
                    family: *family,
                    name: key.name.clone(),
                    namespace: Some(key.namespace.clone()),
                    states: true,
                }))
            }
            Operation::HistoryProjection(role) => {
                if !self.owners.contains_key(owner) {
                    let described = domain(*owner, fetch)?;
                    self.owners.insert(*owner, described);
                }
                let Some(domain) = &self.owners[owner] else {
                    return Ok(None);
                };
                let states =
                    matches!(domain.kind, Kind::History | Kind::Branch(_) | Kind::Filtered);
                let namespace = if structural_role(role) {
                    // A key population shares only the stable identity of
                    // its family: the other roles exist on states alone.
                    if !states && role != "id" {
                        return Ok(None);
                    }
                    None
                } else {
                    let declared = domain.branches.values().find_map(|fields| fields.get(role));
                    let Some(declared) = declared.filter(|_| states) else {
                        return Ok(None);
                    };
                    // One history never mixes namespaces under one name.
                    match &fetch.cell(declared)?.formula.operation {
                        Operation::SourceField { key, .. } => Some(key.namespace.clone()),
                        _ => return Ok(None),
                    }
                };
                Ok(Some(FamilyFunction {
                    family: domain.declaration,
                    name: role.clone(),
                    namespace,
                    states,
                }))
            }
            _ => Ok(None),
        }
    }
}

impl Domain {
    /// Unfiltered histories have the same states precisely for the same
    /// family declaration and the same complete set of branch declarations.
    /// Their payload is irrelevant when matching the target of an ID.
    pub(crate) fn same_states(&self, other: &Self) -> bool {
        self.cell == other.cell
            || self.kind == Kind::History
                && other.kind == Kind::History
                && self.declaration == other.declaration
                && self.contract == other.contract
                && self.variants == other.variants
    }

    pub(crate) fn key_type(&self) -> Type {
        // A key can have states on several branches, so their images are
        // overlapping subsets of one carrier. The carrier, and therefore
        // fact identity, is independent of every branch label.
        let carrier = Type::Base(BaseIdentity::Declared(role(&self.family, "key")));
        if let Some(contract) = &self.contract {
            return if contract.allows_waiting() {
                Type::subset(role(&self.family, "own"), carrier)
            } else {
                carrier
            };
        }
        let mut parts: Vec<_> = self
            .variants
            .keys()
            .map(|label| {
                let label = branch_name(*label);
                Type::subset(
                    role(&self.family, &format!("keys:{label}")),
                    carrier.clone(),
                )
            })
            .collect();
        match parts.len() {
            0 => carrier,
            1 => parts.pop().unwrap(),
            _ => {
                parts.sort_by_key(Type::identity);
                crate::sets::Node::Union { parts }.into()
            }
        }
    }

    /// Keys observed in a slice are a subset of the family's keys. Only
    /// membership depends on the state population, never the fact carrier.
    fn observed_keys(&self, keys: Type, fetch: &mut dyn ReadCells) -> Result<(Type, CellId)> {
        let states = crate::semantic_plan::domains::Domain::dimension_cell(&self.cell, fetch)?
            .ok_or("expected a set of history states")?;
        let exact = states.key()?;
        let keys = if states.population().dynamic(true) {
            Type::subset(role(&self.family, &format!("observed:{exact}")), keys)
        } else {
            keys
        };
        Ok((keys, exact))
    }

    pub(crate) fn current_type(&self, fetch: &mut dyn ReadCells) -> Result<Type> {
        let (keys, exact) = self.observed_keys(self.key_type(), fetch)?;
        Ok(Type::subset(
            role(&self.family, &format!("current:{exact}")),
            keys,
        ))
    }

    pub(crate) fn batch_type(&self) -> Type {
        Type::Base(BaseIdentity::Declared(role(&self.family, "batch")))
    }

    pub(crate) fn projection(&self, name: &str) -> CellFormula {
        let mut formula = field(self.cell, name);
        if name == "key" {
            formula.inputs.extend(self.state_key.map(CellInput::Cell));
        }
        if self.kind == Kind::Known && matches!(name, "latest" | "version") {
            formula.inputs.extend(self.own_history.map(CellInput::Cell));
        }
        formula
    }

    fn set_fields(&mut self, cell: CellId, kind: Kind) -> Result<()> {
        self.cell = cell;
        self.kind = kind;
        self.fields.clear();
        self.state_key = None;
        if kind == Kind::Current {
            // The last state of a current object is live.
            self.branches.retain(|label, _| *label > 0);
        }
        let mut names: BTreeSet<&str> = match kind {
            Kind::History | Kind::Branch(_) => {
                self.state_key = Some(state_key(cell)?.id()?);
                STATE_FIELDS.into_iter().collect()
            }
            Kind::Identity => ["id"].into_iter().collect(),
            Kind::Known if self.contract.is_some() => ["id", "latest", "version"].into_iter().collect(),
            Kind::Known => ["id", "latest"].into_iter().collect(),
            Kind::Current => ["id", "version"].into_iter().collect(),
            _ => return Ok(()),
        };
        if let (Kind::History, Some(contract)) = (kind, &self.contract) {
            names.extend(contract.fields.iter().map(|field| field.name.as_str()));
        }
        if !matches!(kind, Kind::Identity | Kind::Known) {
            names.extend(
                self.branches
                    .values()
                    .flat_map(|fields| fields.keys().map(String::as_str)),
            );
        }
        for name in names {
            let id = self.projection(name).id()?;
            self.fields.insert(name.into(), id);
        }
        Ok(())
    }

    pub(crate) fn from_family(declaration: CellId, fetch: &mut dyn ReadCells) -> Result<Self> {
        let node = fetch.cell(&declaration)?;
        if let Operation::Family { name, key, revision } = &node.formula.operation {
            return Ok(Self {
                cell: declaration,
                // A public type alias can point at the same schema under a
                // different spelling. Only N, I and R identify the carrier.
                family: state_root(name, recipe(node.formula.operation.clone(), []).id()?),
                kind: Kind::History,
                id: key.clone(),
                revision: revision.clone(),
                fields: BTreeMap::new(),
                branches: BTreeMap::new(),
                variants: BTreeMap::new(),
                contract: None,
                own_history: None,
                state_key: None,
                declaration,
            });
        }
        let Operation::HistoryFamily(family) = &node.formula.operation else {
            return Err("expected a declared history family".into());
        };
        let [CellInput::Cell(id), CellInput::Cell(revision)] = node.formula.inputs.as_slice()
        else {
            return Err("history requires id and revision".into());
        };
        let dtype = |input: &CellId, fetch: &mut dyn ReadCells| -> Result<Type> {
            match &fetch.cell(input)?.result.r#type {
                StaticType::Set(dtype) => Ok(dtype.clone()),
                _ => Err("history id and revision must be dimensions".into()),
            }
        };
        Ok(Self {
            cell: declaration,
            family: family.clone(),
            kind: Kind::History,
            id: dtype(id, fetch)?,
            revision: dtype(revision, fetch)?,
            fields: BTreeMap::new(),
            branches: BTreeMap::new(),
            variants: BTreeMap::new(),
            contract: None,
            own_history: None,
            state_key: None,
            declaration,
        })
    }

    pub(crate) fn from_history(
        cell: CellId,
        formula: &CellFormula,
        fetch: &mut dyn ReadCells,
    ) -> Result<Self> {
        let mut result = Self::from_family(input(formula)?, fetch)?;
        let mut owners = BTreeMap::new();
        for child in cells(formula).into_iter().skip(1) {
            let child = unwrapped(child, fetch)?;
            let item = fetch.cell(&child)?;
            match &item.formula.operation {
                Operation::HistoryBranch(label) => {
                    if input(&item.formula)? != result.declaration {
                        return Err("history cannot mix branches from different families".into());
                    }
                    if result.variants.insert(*label, child).is_some() {
                        return Err(
                            "history requires distinct versions and exactly one Deleted branch"
                                .into(),
                        );
                    }
                    if let Some(version) = label {
                        result.branches.insert(*version, BTreeMap::new());
                    }
                }
                Operation::SourceField { key, .. } => {
                    let owner = unwrapped(input(&item.formula)?, fetch)?;
                    let branch = fetch.cell(&owner)?;
                    let Operation::HistoryBranch(Some(label)) = &branch.formula.operation else {
                        return Err("history properties require a live branch".into());
                    };
                    if result.variants.get(&Some(*label)) != Some(&owner) {
                        return Err("history property belongs to another branch".into());
                    }
                    let fields = result.branches.get_mut(label).expect("checked branch");
                    if structural_role(&key.name)
                        || fields.insert(key.name.clone(), child).is_some()
                        || owners
                            .insert(key.name.clone(), key.namespace.clone())
                            .is_some_and(|ns| ns != key.namespace)
                    {
                        return Err(format!("ambiguous history property {}", key.name).into());
                    }
                }
                _ => return Err("invalid history branch or property".into()),
            }
        }
        if !result.variants.contains_key(&None) || result.branches.keys().all(|label| *label == ERROR) {
            return Err(
                "history requires one or more live branches and exactly one Deleted branch".into(),
            );
        }
        result.set_fields(cell, Kind::History)?;
        Ok(result)
    }
}

/// Follow a selected history field. Checking the operation, not the spelling
/// of the user-facing read, preserves qualification and renamed imports.
fn selected(cell: CellId, fetch: &mut dyn ReadCells) -> Result<Option<(CellId, String)>> {
    let id = unwrapped(cell, fetch)?;
    let node = fetch.cell(&id)?;
    let Operation::HistoryProjection(name) = &node.formula.operation else {
        return Ok(None);
    };
    Ok(Some((input(&node.formula)?, name.clone())))
}

/// Resolve a built-in history projection and its actual receiver. A field
/// merely called "key" or "batch" in another namespace grants no proof.
pub(crate) fn structural_input(
    value: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<Option<(CellId, CellId, String)>> {
    let value = unwrapped(value, fetch)?;
    let node = fetch.cell(&value)?;
    let (receiver, field) = match &node.formula.operation {
        Operation::Member(member) if !member.projection => {
            let Some((receiver, field)) = member_inputs(&node.formula, fetch)? else {
                return Ok(None);
            };
            (receiver, field)
        }
        Operation::HistoryProjection(_) => (input(&node.formula)?, value),
        _ => return Ok(None),
    };
    Ok(selected(field, fetch)?.map(|(owner, name)| (receiver, owner, name)))
}

/// Follow the value operand of an ordered selection through publication and
/// application. Its grouping key and ordering metrics can refer to unrelated
/// histories. This is a key layout, never a new primary witness.
fn first_result_domain(mut value: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Domain>> {
    if !matches!(&fetch.cell(&value)?.result.r#type, StaticType::Metric(m) if reference_type(&m.result)) {
        return Ok(None);
    }
    loop {
        crate::interrupt::charge(1)?;
        let cell = fetch.cell(&value)?;
        let Value::Metric(plan) = &cell.result.value else {
            return Ok(None);
        };
        value = match &plan.expression {
            Expr::Input(input) | Expr::Apply { function: input, .. } => *input,
            Expr::Node(node) => {
                let crate::formula::ExpressionKind::First {
                    metric: Expr::Input(metric), ..
                } = &node.kind else {
                    return Ok(None);
                };
                if let Some(target) = reference_domain(*metric, fetch)? {
                    return Ok(Some(target));
                }
                if let Some(target) = reference(*metric, fetch)? {
                    return Ok(Some(target));
                }
                *metric
            }
            _ => return Ok(None),
        };
    }
}

/// The components of the flat key a reference stores, in key order. Any other
/// value is its own only component.
pub(crate) fn reference_leaves<
    T: crate::semantic_plan::evaluation::identity::IdentityProjection,
>(
    context: &mut T,
    value: CellId,
) -> Result<Vec<CellId>> {
    let Some(target) = keyed_reference(value, context)? else {
        return Ok(vec![value]);
    };
    let owner = unfiltered(target.cell, context)?;
    let mut project = |role| {
        let key = context.complete(field(owner, role))?;
        context.apply_id_key(value, key)
    };
    let id = project("id")?;
    let revision = if matches!(target.kind, Kind::Current | Kind::Identity | Kind::Known) {
        None
    } else {
        Some(project("revision")?)
    };
    let mut parts = Vec::new();
    if !target.id.is_unit_carrier() {
        context.key_leaves(id, &target.id, &mut parts)?;
    }
    parts.extend(revision);
    Ok(parts)
}

/// The two components of the key of the delivery of a state.
pub(crate) fn batch_leaves<
    T: crate::semantic_plan::evaluation::identity::IdentityProjection,
>(
    context: &mut T,
    batch: CellId,
    declaration: CellId,
) -> Result<Vec<CellId>> {
    let owner = context.complete(recipe(Operation::HistoryBatch, [declaration]))?;
    ["generation", "id"]
        .into_iter()
        .map(|role| {
            let key = context.complete(field(owner, role))?;
            context.apply_id_key(batch, key)
        })
        .collect()
}

/// The target whose key a reference carries.
fn keyed_reference(value: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Domain>> {
    match reference_targets(value, fetch)? {
        Some(targets) => common_key(targets, fetch),
        None => Ok(None),
    }
}

/// How a set of keys of one family is enumerated.
struct KeySet {
    /// Known keys include those of the image, and these the live ones.
    width: u8,
    /// Whether every state of `states` takes part, not a selection of them.
    complete: bool,
    states: Domain,
}

impl KeySet {
    fn of(target: &Domain, owner: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Self>> {
        let width = match target.kind {
            Kind::Known => 2,
            Kind::Identity => 1,
            Kind::Current => 0,
            _ => return Ok(None),
        };
        let Some(source) = source_history(owner, fetch)? else {
            return Ok(None);
        };
        let complete = source.kind == Kind::History;
        let whole = unfiltered(source.cell, fetch)?;
        Ok(domain(whole, fetch)?.map(|states| Self { width, complete, states }))
    }

    /// A selection of states has fewer keys, but the last of its states can
    /// be live while the object is deleted. The live keys of a selection are
    /// therefore covered only by a wider set.
    fn covers(&self, other: &Self) -> bool {
        let same = other.complete || other.width > 0;
        self.complete
            && self.states.same_states(&other.states)
            && (self.width > other.width || self.width == other.width && same)
    }
}

/// The target whose key projection is defined on every one of `targets`.
/// Branches may promise different sets of one history (a live profile in one
/// format, any known key in another). A projection is null outside its own
/// set, so without a proof that one set covers the others there is no answer.
fn common_key(targets: BTreeMap<CellId, Domain>, fetch: &mut dyn ReadCells) -> Result<Option<Domain>> {
    // Filters stay on the receiver: a projection belongs to the set beneath.
    let mut owners = BTreeMap::new();
    for target in targets.into_values() {
        let owner = unfiltered(target.cell, fetch)?;
        if target.cell == owner || !owners.contains_key(&owner) {
            owners.insert(owner, target);
        }
    }
    if owners.len() < 2 {
        return Ok(owners.into_values().next());
    }
    let mut sets = Vec::new();
    for (owner, target) in owners {
        let Some(keys) = KeySet::of(&target, owner, fetch)? else {
            return Ok(None);
        };
        sets.push((keys, target));
    }
    let widest = (0..sets.len())
        .max_by_key(|&index| (sets[index].0.complete, sets[index].0.width))
        .expect("at least two sets");
    let (keys, target) = sets.swap_remove(widest);
    Ok(sets.iter().all(|(other, _)| keys.covers(other)).then_some(target))
}

/// The history sets joined by a dimension, beneath its filters. A computed
/// reference `metric:inverse(value)` finds a fact of the set that the metric
/// reads, the first receiver of its path.
fn joined_domain(value: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Domain>> {
    let value = unwrapped(value, fetch)?;
    let mut set = value;
    loop {
        crate::interrupt::charge(1)?;
        let cell = fetch.cell(&set)?;
        if matches!(cell.result.r#type, StaticType::Set(_)) {
            break;
        }
        set = match &cell.formula.operation {
            _ if set != value => match input(&cell.formula) {
                Ok(next) => next,
                Err(_) => return Ok(None),
            },
            Operation::Call { method: Method::Inverse, .. } => input(&cell.formula)?,
            Operation::Member(member) if !member.projection => {
                let Some((_, field)) = member_inputs(&cell.formula, fetch)? else {
                    return Ok(None);
                };
                return joined_domain(field, fetch);
            }
            Operation::Formula { .. } => match cell.formula.inputs.get(1) {
                Some(CellInput::Cell(body)) => return joined_domain(*body, fetch),
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
    }
    match set_targets(unfiltered(set, fetch)?, fetch)? {
        Some(targets) => common_key(targets, fetch),
        None => Ok(None),
    }
}

/// The stable key projections that read the keys of the history families
/// among the nominal roots of `value`. A union of several families, or of a
/// family with ordinary dimensions, has no single target set, so its key is
/// read by branches: each family contributes the projection of one of its
/// key sets found beneath the value. Every key set of a family reads the
/// same stable key. Known covers the whole carrier of the keys, and any
/// other set must itself cover the facts of its family among the values.
pub(crate) fn family_keys(
    value: CellId,
    dtype: &Type,
    roots: &[NominalDeclKey],
    fetch: &mut dyn ReadCells,
) -> Result<BTreeMap<NominalDeclKey, CellFormula>> {
    let mut wanted = BTreeMap::new();
    for root in roots {
        if let Some(family) = key_family(root) {
            let carrier = Type::Base(BaseIdentity::Declared(root.clone()));
            wanted.insert(family, (root, dtype.intersection(&carrier)?, None::<(CellId, bool)>));
        }
    }
    let mut pending = if wanted.is_empty() { vec![] } else { vec![value] };
    let mut seen = BTreeSet::new();
    let mut missing = wanted.len();
    while let Some(next) = pending.pop().filter(|_| missing > 0) {
        if !seen.insert(next) {
            continue;
        }
        crate::interrupt::charge(1)?;
        let cell = fetch.cell(&next)?;
        // A family decoder carries headers but never target populations.
        // The layout of a link survives an image or case through its header.
        if matches!(cell.formula.operation, Operation::Family { .. }) {
            let header = Domain::from_family(next, fetch)?;
            if let Some((_, _, owner)) = wanted.get_mut(&header.family) {
                if owner.is_none_or(|(_, known)| !known) {
                    let object = recipe(Operation::ObjectType, [next]).id()?;
                    *owner = Some((object, true));
                    missing -= 1;
                }
            }
        }
        if matches!(
            cell.formula.operation,
            Operation::KnownKeys | Operation::ObjectType | Operation::Current | Operation::Image
        ) {
            if let (Some(d), StaticType::Set(set)) = (domain(next, fetch)?, &cell.result.r#type) {
                if let Some((_, part, owner)) = wanted.get_mut(&d.family) {
                    let known = d.kind == Kind::Known;
                    if owner.is_none_or(|(_, known)| !known) && (known || part.subtype(set)?) {
                        missing -= usize::from(known);
                        *owner = Some((d.cell, known));
                    }
                }
            }
        }
        pending.extend(cells(&cell.formula));
    }
    Ok(wanted
        .into_values()
        .filter_map(|(root, _, owner)| Some((root.clone(), field(owner?.0, "id"))))
        .collect())
}

/// Lower a history's flat key to its existing structural metrics. Never look
/// up a current row just to recover the key already carried by a state.
/// The caller wraps scalar or empty keys in their canonical tuple layout.
pub(crate) fn history_key_metric<
    T: crate::semantic_plan::evaluation::identity::IdentityProjection,
>(
    context: &mut T,
    value: CellId,
) -> Result<Option<CellId>> {
    if let Some((receiver, owner, role)) = structural_input(value, context)? {
        if role == "key" {
            let key = context.complete(field(owner, "id"))?;
            return context.apply_id_key(receiver, key).map(Some);
        }
        if role == "batch" {
            let d = domain(owner, context)?.ok_or("missing history batch owner")?;
            let parts = batch_leaves(context, value, d.declaration)?;
            return context.key_tuple(parts, value).map(Some);
        }
    }
    let target = if let Some(target) = reference_domain(value, context)? {
        target
    } else if let Some(target) = keyed_reference(value, context)? {
        target
    } else if let Some(target) = joined_domain(value, context)? {
        target
    } else if let Some(target) = first_result_domain(value, context)? {
        target
    } else {
        // An image of references or an inverse still carries the family's
        // key. Reuse its declaration for layout only, never for membership.
        let dtype = context.result_type(value)?;
        let Some(root) = dtype.without_null(&Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null))?
            .nominal_root().and_then(key_family) else { return Ok(None) };
        let mut pending = vec![value];
        let mut seen = BTreeSet::new();
        loop {
            let Some(next) = pending.pop() else { return Ok(None) };
            if !seen.insert(next) { continue; }
            crate::interrupt::charge(1)?;
            let cell = context.cell(&next)?;
            if matches!(cell.formula.operation, Operation::Family { .. }) {
                if Domain::from_family(next, context)?.family == root {
                    let object = context.complete(recipe(Operation::ObjectType, [next]))?;
                    let key = context.complete(field(object, "id"))?;
                    return context.apply_id_key(value, key).map(Some);
                }
            }
            if matches!(cell.formula.operation, Operation::KnownKeys | Operation::ObjectType) {
                if let Some(d) = domain(next, context)?.filter(|d| d.family == root) {
                    break d;
                }
            }
            pending.extend(cells(&cell.formula));
        }
    };
    // Keep filters and optional references on the receiver. The structural
    // projections belong to the declaration underneath the filter.
    let owner = unfiltered(target.cell, context)?;
    let mut project = |role| {
        let key = context.complete(field(owner, role))?;
        context.apply_id_key(value, key)
    };
    if matches!(target.kind, Kind::Current | Kind::Identity | Kind::Known) {
        return project("id").map(Some);
    }
    let revision = project("revision")?;
    if target.id.is_unit_carrier() {
        return Ok(Some(revision));
    }
    let stable = project("id")?;
    let mut parts = Vec::new();
    context.key_leaves(stable, &target.id, &mut parts)?;
    parts.push(revision);
    context.key_tuple(parts, value).map(Some)
}

fn image_history(key: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Domain>> {
    let Some((source, _, name)) = structural_input(key, fetch)? else {
        return Ok(None);
    };
    if name != "key" || !matches!(fetch.cell(&source)?.result.value, Value::Set { .. }) {
        return Ok(None);
    }
    Ok(domain(source, fetch)?.filter(|d| matches!(d.kind, Kind::History | Kind::Filtered)))
}

/// A direct, total projection of the history key enumerates exactly the
/// observed keys, including deleted ones. A partial application of another
/// branch's projection cannot supply this proof.
pub(crate) fn key_image_type(key: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Type>> {
    let Some(d) = image_history(key, fetch)? else {
        return Ok(None);
    };
    let keys = d.key_type();
    if !matches!(&fetch.cell(&key)?.result.r#type, StaticType::Metric(m) if m.result == keys) {
        return Ok(None);
    }
    if d.kind == Kind::Filtered {
        return Ok(Some(d.observed_keys(keys, fetch)?.0));
    }
    Ok(Some(keys))
}

/// Only the exact key image enumerates its declared population. An ordinary
/// image (even another metric of the same type) is still a dynamic domain.
pub(crate) fn total_key_image(
    dtype: &Type,
    source: &ResolvedSource,
    fetch: &mut dyn ReadCells,
) -> Result<bool> {
    let source::Kind::Image {
        key: Expr::Input(key),
        ..
    } = source.kind()
    else {
        return Ok(false);
    };
    if !reference_type(dtype) {
        return Ok(false);
    }
    Ok(key_image_type(*key, fetch)?.as_ref() == Some(dtype))
}

/// The image of every key of a history, including deleted objects.
pub(crate) fn complete_key_image(source: &ResolvedSource, fetch: &mut dyn ReadCells) -> Result<bool> {
    let source::Kind::Image { key: Expr::Input(key), .. } = source.kind() else {
        return Ok(false);
    };
    Ok(image_history(*key, fetch)?.is_some_and(|domain| domain.kind == Kind::History))
}

pub(crate) fn source_history(cell: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Domain>> {
    let cell = unwrapped(cell, fetch)?;
    let node = fetch.cell(&cell)?;
    match node.formula.operation {
        Operation::Current | Operation::KnownKeys => domain(input(&node.formula)?, fetch),
        Operation::Image => image_history(input(&node.formula)?, fetch),
        Operation::Call {
            method: Method::Filter,
            ..
        } => source_history(input(&node.formula)?, fetch),
        _ => Ok(None),
    }
}

/// Known has one distinguished input (the family's own History) followed
/// by the distinct direct witness sources in canonical CellId order. Census
/// changes are watched even when there are no external references yet.
pub(crate) fn known(
    states: CellId,
    names: &mut impl crate::semantic_plan::evaluation::ReadNames,
    fetch: &mut dyn ReadCells,
) -> Result<CellFormula> {
    use crate::storage::{CellNameKey, ProjectName};
    let history = unwrapped(states, fetch)?;
    let own = fetch.cell(&history)?;
    if !matches!(own.formula.operation, Operation::FamilyHistory(_)) {
        return Ok(recipe(Operation::KnownKeys, [states]));
    }
    let header = input(&own.formula)?;
    let all = CellNameKey::Project(ProjectName::Families);
    let mut witnesses = BTreeSet::new();
    for binding in names.bindings(&all)? {
        crate::interrupt::charge(1)?;
        let candidate = unwrapped(binding.cell, fetch)?;
        let node = fetch.cell(&candidate)?;
        let Operation::FamilyHistory(contract) = &node.formula.operation else { continue };
        if input(&node.formula)? == header {
            continue;
        }
        if contract.fields.iter().any(|field| {
            !field.versions.is_empty() && field.target.is_some_and(|slot|
                node.formula.inputs.get(slot) == Some(&CellInput::Cell(header)))
        }) {
            witnesses.insert(candidate);
        }
    }
    let mut known = recipe(Operation::KnownKeys, std::iter::once(history).chain(witnesses));
    known.inputs.push(CellInput::Name(all));
    Ok(known)
}

/// Keep the receiver even if its provider has not executed. The ordinary
/// substitution wave fills in the structural fields once the name resolves.
pub(crate) fn current(receiver: CellId, fetch: &mut dyn ReadCells) -> Result<CellFormula> {
    let mut inputs = vec![receiver];
    if matches!(fetch.cell(&receiver)?.result.r#type, StaticType::Set(_)) {
        if let Some(d) =
            domain(receiver, fetch)?.filter(|d| matches!(d.kind, Kind::History | Kind::Filtered))
        {
            inputs.extend(["key", "revision", "version", "id"].map(|role| d.fields[role]));
        }
    }
    Ok(recipe(Operation::Current, inputs))
}

pub(crate) fn domain(cell: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Domain>> {
    let cell = unwrapped(cell, fetch)?;
    let node = fetch.cell(&cell)?;
    let formula = &node.formula;
    let domain = match formula.operation {
        Operation::FamilyHistory(ref contract) => {
            let mut d = Domain::from_family(input(formula)?, fetch)?;
            d.install_contract(contract, &cells(formula), |formula| formula.id())?;
            d.set_fields(cell, Kind::History)?;
            d
        }
        Operation::ObjectType => {
            let mut d = Domain::from_family(input(formula)?, fetch)?;
            d.set_fields(cell, Kind::Known)?;
            d
        }
        Operation::History => Domain::from_history(cell, formula, fetch)?,
        Operation::HistoryBranch(label) => {
            let mut d = Domain::from_family(input(formula)?, fetch)?;
            d.set_fields(cell, Kind::Branch(label))?;
            d.variants.insert(label, cell);
            d
        }
        Operation::Call {
            method: Method::Filter,
            ..
        } => {
            let Some(mut d) = domain(input(formula)?, fetch)? else {
                return Ok(None);
            };
            if !matches!(d.kind, Kind::History | Kind::Filtered) {
                return Ok(None);
            }
            d.kind = Kind::Filtered;
            d.cell = cell;
            d
        }
        Operation::Image => {
            let Some(mut d) = image_history(input(formula)?, fetch)? else {
                return Ok(None);
            };
            d.set_fields(cell, Kind::Identity)?;
            d
        }
        Operation::KnownKeys => {
            let Some(mut d) = domain(input(formula)?, fetch)? else {
                return Ok(None);
            };
            d.own_history = d.contract.is_some().then_some(d.cell);
            d.set_fields(cell, Kind::Known)?;
            d
        }
        Operation::Current => {
            let Some(mut d) = domain(input(formula)?, fetch)? else {
                return Ok(None);
            };
            d.set_fields(cell, Kind::Current)?;
            d
        }
        _ => return Ok(None),
    };
    Ok(Some(domain))
}

pub(crate) fn unfiltered(cell: CellId, fetch: &mut dyn ReadCells) -> Result<CellId> {
    let mut candidate = cell;
    loop {
        let node = fetch.cell(&candidate)?;
        if !matches!(
            node.formula.operation,
            Operation::Call {
                method: Method::Filter,
                ..
            }
        ) {
            break;
        }
        candidate = unwrapped(input(&node.formula)?, fetch)?;
    }
    Ok(candidate)
}

/// A filter over keys applies after the image or current operation. Preserve
/// that population separately from the input used for the last-state lookup.
pub(crate) fn reference_domain(cell: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Domain>> {
    let cell = unwrapped(cell, fetch)?;
    let candidate = unfiltered(cell, fetch)?;
    let Some(mut target) = domain(candidate, fetch)? else {
        return Ok(None);
    };
    if candidate != cell {
        if !matches!(target.kind, Kind::Identity | Kind::Current | Kind::Known) {
            return domain(cell, fetch);
        }
        target.cell = cell;
    }
    Ok(Some(target))
}

/// Target declared by a branch property or by the branches of a prepared
/// projection. Nullable declarations retain the same nominal target.
pub(crate) fn reference(cell: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Domain>> {
    let Some(targets) = reference_targets(cell, fetch)? else { return Ok(None) };
    Ok(if targets.len() == 1 { targets.into_values().next() } else { None })
}

/// The history sets joined by a set expression. `None` when some part is
/// neither such a set nor `nil`.
fn set_targets(set: CellId, fetch: &mut dyn ReadCells) -> Result<Option<BTreeMap<CellId, Domain>>> {
    let mut todo = vec![set];
    let mut seen = BTreeSet::new();
    let mut targets = BTreeMap::new();
    while let Some(item) = todo.pop() {
        let item = unwrapped(item, fetch)?;
        if !seen.insert(item) {
            continue;
        }
        let candidate = fetch.cell(&item)?;
        if matches!(
            candidate.formula.operation,
            Operation::SetExpression {
                operator: crate::lua_boundary::SetOperator::PublicUnion,
                ..
            } | Operation::OneOf
                | Operation::Set(crate::storage::cell_operation::SetRecipe::Node(
                    crate::sets::Node::Union { .. }
                ))
        ) {
            todo.extend(cells(&candidate.formula));
        } else if let Some(found) = reference_domain(item, fetch)? {
            targets.insert(found.cell, found);
        } else if !matches!(&candidate.result.r#type, StaticType::Set(t) if *t == Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null))
        {
            return Ok(None);
        }
    }
    Ok(Some(targets))
}

pub(crate) fn reference_targets(cell: CellId, fetch: &mut dyn ReadCells) -> Result<Option<BTreeMap<CellId, Domain>>> {
    let cell = unwrapped(cell, fetch)?;
    let node = fetch.cell(&cell)?;
    match &node.formula.operation {
        Operation::SourceField { .. } => {
            let Some(returns) = node.formula.source_declared_type() else {
                return Ok(None);
            };
            set_targets(returns, fetch)
        }
        Operation::HistoryProjection(name) => {
            let Some(d) = domain(input(&node.formula)?, fetch)? else {
                return Ok(None);
            };
            if d.kind == Kind::Known && name == "latest" {
                return Ok(source_history(d.cell, fetch)?.map(|h| BTreeMap::from([(h.cell, h)])));
            }
            let mut targets = BTreeMap::new();
            for field in d.branches.values().filter_map(|fields| fields.get(name)) {
                let Some(next) = reference_targets(*field, fetch)? else {
                    return Ok(None);
                };
                targets.extend(next);
            }
            Ok(Some(targets))
        }
        Operation::Member(member) if !member.projection => {
            let Some((_, field)) = member_inputs(&node.formula, fetch)? else {
                return Ok(None);
            };
            reference_targets(field, fetch)
        }
        // A published formula is its body on the declaration domain.
        Operation::Formula { .. } => match node.formula.inputs.get(1) {
            Some(CellInput::Cell(body)) => reference_targets(*body, fetch),
            _ => Ok(None),
        },
        // A union reads the field of each branch.
        Operation::PiecewiseMember(member) if !member.projection => {
            let inputs = crate::semantic_plan::subject::member_cells(&node.formula, fetch)?;
            let mut targets = BTreeMap::new();
            for field in inputs.into_iter().skip(1) {
                let Some(next) = reference_targets(field, fetch)? else {
                    return Ok(None);
                };
                targets.extend(next);
            }
            Ok((!targets.is_empty()).then_some(targets))
        }
        _ => Ok(None),
    }
}

impl Domain {
    /// A declared reference to these sets is given by its key alone: Known
    /// needs no profile, and a declared key image promises one. Neither needs
    /// a row of the target to be decoded.
    fn carries_key(&self) -> bool {
        matches!(self.kind, Kind::Known | Kind::Identity)
    }
}

/// A secondary reader can recover a declared reference to such a set from its
/// own family's key. This does not make the reader a source of evidence. A raw
/// number, an inverse and a current or filtered population do not qualify.
pub(crate) fn declared_known_key(field: CellId, key: CellId, fetch: &mut dyn ReadCells) -> Result<bool> {
    let field = unwrapped(field, fetch)?;
    if !matches!(fetch.cell(&field)?.formula.operation, Operation::SourceField { .. }) {
        return Ok(false);
    }
    let Some((owner, path)) = projection(key, fetch)? else { return Ok(false) };
    if !owner.carries_key() || path != ["id"] {
        return Ok(false);
    }
    let Some(target) = keyed_reference(field, fetch)? else { return Ok(false) };
    Ok(target.kind == owner.kind && target.family == owner.family
        && target.cell == unfiltered(target.cell, fetch)?)
}

/// A primary reference is stored by its key.
pub(crate) fn witness(field: CellId, key: CellId, fetch: &mut dyn ReadCells) -> Result<bool> {
    let Some((owner, path)) = projection(key, fetch)? else { return Ok(false) };
    if !owner.carries_key() || path != ["id"] {
        return Ok(false);
    }
    let Some((source, field_path)) = projection(field, fetch)? else { return Ok(false) };
    if field_path.len() != 1 || !source.branches.values().any(|b| b.contains_key(&field_path[0])) {
        return Ok(false);
    }
    Ok(keyed_reference(field, fetch)?.is_some_and(|target|
        target.kind == owner.kind && target.family == owner.family))
}

/// The key of a discriminated primary link is witnessed only on its
/// selected arm. A membership test by itself never establishes identity.
pub(crate) fn witnessed_arm(
    field: CellId,
    set: CellId,
    key: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<bool> {
    let Some((owner, path)) = projection(key, fetch)? else { return Ok(false) };
    if path != ["id"] || owner.kind != Kind::Known {
        return Ok(false);
    }
    let Some(domain) = domain(set, fetch)? else { return Ok(false) };
    if domain.kind != Kind::Known || owner.family != domain.family {
        return Ok(false);
    }
    let Some((source, path)) = projection(field, fetch)? else { return Ok(false) };
    let [role] = path.as_slice() else { return Ok(false) };
    if source.kind != Kind::History || structural_role(role) {
        return Ok(false);
    }
    let Some(targets) = reference_targets(field, fetch)? else { return Ok(false) };
    let mut found = false;
    for target in targets.into_values() {
        if target.kind != Kind::Known || target.cell != unfiltered(target.cell, fetch)? {
            return Ok(false);
        }
        found |= target.family == owner.family;
    }
    Ok(found)
}

/// A projection shared by branches need not have one exact target set.
fn shared_key(receiver: CellId, owner: CellId, fetch: &mut dyn ReadCells) -> Result<bool> {
    let Some(target) = domain(owner, fetch)?.filter(Domain::carries_key) else {
        return Ok(false);
    };
    let StaticType::Metric(metric) = &fetch.cell(&receiver)?.result.r#type else {
        return Ok(false);
    };
    let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
    let value = metric.result.without_null(&null)?;
    if !reference_type(&value) {
        return Ok(false);
    }
    if target.kind == Kind::Known {
        // Known holds every object of the family, whichever set a branch
        // promises. Its type is the bare carrier of the keys.
        let carrier = Type::Base(BaseIdentity::Declared(role(&target.family, "key")));
        return Ok(value.subtype(&carrier)?);
    }
    Ok(value.subtype(&target.key_type())?
        && total_key_image(&target.key_type(), &source::for_cell(&owner, fetch)?, fetch)?)
}

/// Preserve the owner of the first role, including across nested references.
/// Arbitrary same-name formulas cannot stand in for declared ID projections.
pub(crate) fn projection(
    cell: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<Option<(Domain, Vec<String>)>> {
    let cell = unwrapped(cell, fetch)?;
    let node = fetch.cell(&cell)?;
    match &node.formula.operation {
        Operation::HistoryProjection(name) => {
            let owner = input(&node.formula)?;
            Ok(domain(owner, fetch)?.map(|d| (d, vec![name.clone()])))
        }
        Operation::Member(member) if member.projection => {
            let Some((d, mut path)) = projection(input(&node.formula)?, fetch)? else {
                return Ok(None);
            };
            let Some(name) = &member.name else {
                return Ok(None);
            };
            path.push(name.clone());
            Ok(Some((d, path)))
        }
        Operation::Member(_) => {
            let Some((receiver, field)) = member_inputs(&node.formula, fetch)? else {
                return Ok(None);
            };
            let Some((owner, name)) = selected(field, fetch)? else {
                return Ok(None);
            };
            if matches!(fetch.cell(&receiver)?.result.value, Value::Set { .. }) {
                return Ok(domain(owner, fetch)?.map(|d| (d, vec![name])));
            }
            let Some((d, mut path)) = projection(receiver, fetch)? else {
                return Ok(None);
            };
            if path == ["batch"] {
                let batch = fetch.cell(&owner)?;
                if !matches!(batch.formula.operation, Operation::HistoryBatch)
                    || input(&batch.formula)? != d.declaration
                {
                    return Ok(None);
                }
            } else if path == ["key"] {
                if !domain(owner, fetch)?.is_some_and(|target| {
                    target.kind == Kind::Identity && target.family == d.family
                }) {
                    return Ok(None);
                }
            } else if !(name == "id" && path.len() == 1 && shared_key(receiver, owner, fetch)?) {
                let Some(target) = reference(receiver, fetch)? else {
                    return Ok(None);
                };
                if target.cell != owner {
                    use crate::semantic_plan::domains::Domain as Population;
                    let Some(declared) = domain(owner, fetch)? else {
                        return Ok(None);
                    };
                    let Some(projection) = Population::dimension_cell(&owner, fetch)? else {
                        return Ok(None);
                    };
                    let Some(population) = Population::dimension_cell(&target.cell, fetch)? else {
                        return Ok(None);
                    };
                    if declared.family != target.family || !projection.covers(&population)? {
                        return Ok(None);
                    }
                }
            }
            path.push(name);
            Ok(Some((d, path)))
        }
        _ => Ok(None),
    }
}
