//! Compile the ordered alternatives of docs/history-input.md. The family
//! contract owns the order. Only legacy histories use a supplier label.
use super::*;
use crate::{scalar::ScalarKind, model::PhysicalType, storage::bindings::Storage};

/// The notation of one field, as opposed to its logical type: a reference is
/// written as the key of its target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Wire {
    Value(Type),
    /// The value of a scalar key is its only component without an own role.
    /// Any other key is an object by the roles of the key or an array by its flat positions.
    Key(Vec<KeyLeaf>),
}

impl Wire {
    pub(crate) fn scalar_key(&self) -> Option<&Type> {
        match self {
            Self::Key(leaves) => match leaves.as_slice() {
                [leaf] if leaf.object.is_empty() => Some(&leaf.dtype),
                _ => None,
            },
            Self::Value(_) => None,
        }
    }
}

/// One component of a composite key. The revision of a referenced state
/// follows the components of its stable key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeyLeaf {
    /// Roles in the document.
    pub object: Path,
    /// Roles of the corresponding slot below the field.
    pub roles: Path,
    pub dtype: Type,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InputField {
    pub name: String,
    pub source: history::FieldSource,
    pub wire: Wire,
    /// The key may be absent or JSON null. A property with `when` is null
    /// wherever its condition does not hold.
    pub optional: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct InputBranch {
    pub label: i64,
    pub fields: Vec<InputField>,
}

/// The names of document keys belong to the declaration of the input itself.
pub(super) fn keys(rep: &Representation) -> Option<&DocumentFormat> {
    match (&rep.fill, &rep.storage) {
        (Fill::Changes(_), Storage::Table(table)) if rep.storage.direct_input() => {
            table.json.get(PARAMS_COLUMN)
        }
        _ => None,
    }
}

pub(super) fn fingerprint(
    branches: &[InputBranch],
    keys: Option<&DocumentFormat>,
    domain: &Domain,
) -> Result<String> {
    let mut formats = Vec::new();
    for branch in branches {
        let mut fields = Vec::new();
        for field in &branch.fields {
            let wire = match &field.wire {
                Wire::Value(dtype) => vec![(vec![], dtype.identity())],
                Wire::Key(leaves) => leaves
                    .iter()
                    .map(|leaf| (leaf.object.clone(), leaf.dtype.identity()))
                    .collect(),
            };
            fields.push((&field.name, field.optional, wire));
        }
        formats.push((branch.label, fields));
    }
    if let Some(contract) = &domain.contract {
        let sources = branches
            .iter()
            .flat_map(|branch| branch.fields.iter().map(|field| &field.source))
            .collect::<Vec<_>>();
        digest(&("family input", &contract.versions, formats, sources))
    } else {
        digest(&("history input", formats, keys))
    }
}

/// Every document format, including a family's optional deletion. Waiting
/// objects never have an input row.
pub(super) fn branches(
    domain: &Domain,
    order: &[CellId],
    fetch: &mut dyn ReadCells,
) -> Result<Vec<InputBranch>> {
    let mut formats = BTreeMap::new();
    for (&label, fields) in &domain.branches {
        let mut wires = Vec::new();
        for (name, &field) in fields {
            let mut wire = input_field(name, field, fetch)?;
            if domain.contract.is_some() {
                let source = &domain
                    .input_field(label, name)
                    .ok_or("missing family field source")?
                    .source;
                if matches!(source, history::FieldSource::Json(key) if !crate::semantics::identifier(key))
                {
                    return Err(format!("invalid JSON key for {name}").into());
                }
                wire.source = source.clone();
            }
            wires.push(wire);
        }
        formats.insert(label, wires);
    }
    let labels = if let Some(contract) = &domain.contract {
        if !order.is_empty() {
            return Err(
                "tq.family defines the format order with versions, remove with_inverse".into(),
            );
        }
        contract.candidates().collect()
    } else if order.is_empty() {
        prove_unambiguous(&formats)?;
        // Live labels are positive. Put the error branch last only to keep
        // the generated text stable, no row can fit two branches here.
        formats.keys().rev().copied().collect()
    } else {
        ordered(domain, order, fetch)?
    };
    labels
        .into_iter()
        .map(|label| {
            Ok(InputBranch {
                label,
                fields: formats
                    .remove(&label)
                    .ok_or("missing history input branch")?,
            })
        })
        .collect()
}

fn ordered(domain: &Domain, order: &[CellId], fetch: &mut dyn ReadCells) -> Result<Vec<i64>> {
    let mut labels = Vec::new();
    for branch in order {
        let cell = history::unwrapped(*branch, fetch)?;
        let label = domain
            .variants
            .iter()
            .find(|(_, variant)| **variant == cell)
            .map(|(label, _)| *label)
            .ok_or("with_inverse expects branches of this history")?;
        let Some(label) = label else {
            return Err(
                "with_inverse does not list S(\"deleted\"), it is recognized by version -1".into(),
            );
        };
        if labels.contains(&label) {
            return Err(format!("with_inverse repeats {}", constructor(label)).into());
        }
        labels.push(label);
    }
    if let Some(missing) = domain.branches.keys().find(|label| !labels.contains(label)) {
        return Err(format!("with_inverse does not list {}", constructor(*missing)).into());
    }
    Ok(labels)
}

fn constructor(label: i64) -> String {
    let name = history::branch_name(Some(label));
    if label == history::ERROR {
        format!("S({name:?})")
    } else {
        format!("S({name})")
    }
}

/// Live branches are told apart by their labels. The error branch accepts
/// every label, so only the documents can separate it from a live one.
fn prove_unambiguous(formats: &BTreeMap<i64, Vec<InputField>>) -> Result<()> {
    let Some(error) = formats.get(&history::ERROR) else {
        return Ok(());
    };
    for (&label, fields) in formats.range(1..) {
        let mut separated = false;
        for field in fields {
            if let Some(other) = error.iter().find(|other| other.name == field.name) {
                separated |= disjoint(field, other)?;
            }
        }
        if !separated {
            return Err(format!(
                "a row of the input can belong to both {} and {}: give their order with \
                 input:with_inverse{{...}}, or declare a common field with disjoint types",
                constructor(label),
                constructor(history::ERROR)
            )
            .into());
        }
    }
    Ok(())
}

fn disjoint(left: &InputField, right: &InputField) -> Result<bool> {
    if left.optional && right.optional {
        return Ok(false);
    }
    // Presence was compared above, only the notation of a value is left.
    match (scalar(&left.wire), scalar(&right.wire)) {
        (Some(left), Some(right)) => return disjoint_values(left, right),
        (None, None) => {}
        // A composite key is never written as one scalar.
        (Some(value), None) | (None, Some(value)) => return Ok(!value.has_product_type()),
    }
    match (&left.wire, &right.wire) {
        (Wire::Key(left), Wire::Key(right)) => {
            // The same document must have one of the two shapes on both sides.
            // Different sizes separate arrays, but not objects.
            let mut objects = false;
            for leaf in left {
                if let Some(other) = right.iter().find(|other| other.object == leaf.object) {
                    objects |= disjoint_values(&leaf.dtype, &other.dtype)?;
                }
            }
            let mut arrays = left.len() != right.len();
            for (leaf, other) in left.iter().zip(right) {
                arrays |= disjoint_values(&leaf.dtype, &other.dtype)?;
            }
            Ok(objects && arrays)
        }
        _ => Err(crate::CoreError::Internal("unexpected input notation".into())),
    }
}

fn scalar(wire: &Wire) -> Option<&Type> {
    match wire {
        Wire::Value(dtype) => Some(dtype),
        Wire::Key(_) => wire.scalar_key(),
    }
}

/// Compare values as they are written. Different types can share a notation:
/// every date is also a string.
fn disjoint_values(left: &Type, right: &Type) -> Result<bool> {
    let null = Type::builtin(BuiltinKind::Null);
    if !left.disjoint(&null)? && !right.disjoint(&null)? {
        return Ok(false);
    }
    let (left, right) = (left.without_null(&null)?, right.without_null(&null)?);
    match (left.has_product_type(), right.has_product_type()) {
        (true, true) => {
            let (Some(left), Some(right)) =
                (left.product_layout(&null)?, right.product_layout(&null)?)
            else {
                return Ok(false);
            };
            let positional = |fields: &[crate::sets::Component<Type>]| {
                fields.first().is_none_or(|field| field.name == "1")
            };
            if positional(&left) != positional(&right)
                || positional(&left) && left.len() != right.len()
            {
                return Ok(true);
            }
            for field in left.iter() {
                if let Some(other) = right.iter().find(|other| other.name == field.name) {
                    if disjoint_values(&field.dtype, &other.dtype)? {
                        return Ok(true);
                    }
                }
            }
            return Ok(false);
        }
        (false, false) => {}
        // A tuple is an object or an array, never a scalar.
        _ => return Ok(true),
    }
    let notation = |dtype: &Type| -> Result<_> {
        use PhysicalType::*;
        Ok(match PhysicalType::logical(dtype)? {
            Int | Decimal | Double => ("number", false),
            Text => ("string", false),
            Date => ("string", true),
            Time => ("string", true),
            Timestamp => ("string", true),
            Bool => ("boolean", false),
            Variant => ("document", true),
        })
    };
    let (a, b) = (notation(&left)?, notation(&right)?);
    if a.0 != b.0 {
        return Ok(true);
    }
    // A fixed spelling overlaps with strings. Two different spellings do not
    // overlap, and their types are disjoint as well.
    if a.1 != b.1 {
        return Ok(false);
    }
    left.disjoint(&right)
}

fn input_field(name: &str, field: CellId, fetch: &mut dyn ReadCells) -> Result<InputField> {
    let source = fetch.cell(&field)?;
    let StaticType::Metric(declared) = &source.result.r#type else {
        return Err("invalid history branch field".into());
    };
    let null = Type::builtin(BuiltinKind::Null);
    let optional = !declared.result.disjoint(&null)? || source.formula.source_when().is_some();
    let wire = match history::reference(field, fetch)? {
        Some(target) => reference(&target)?,
        None => Wire::Value(carrier(declared.result.without_null(&null)?)),
    };
    let checked = match &wire {
        Wire::Value(dtype) => validate_value(dtype),
        Wire::Key(leaves) => leaves.iter().try_for_each(|leaf| validate_value(&leaf.dtype)),
    };
    checked.map_err(|why| format!("history input field {name}: {why}"))?;
    Ok(InputField {
        name: name.into(),
        source: history::FieldSource::Json(name.into()),
        wire,
        optional,
    })
}

/// Membership in a declared subset is checked on the decoded value.
fn carrier(dtype: Type) -> Type {
    match dtype {
        Type::OpaqueSubset(subset) => carrier(subset.parent.clone()),
        dtype => dtype,
    }
}

fn validate_value(dtype: &Type) -> Result<()> {
    if dtype.has_product_type() {
        return crate::scalar::validate_document_layout(dtype);
    }
    if dtype.is_empty()? || ScalarKind::logical(dtype)? == ScalarKind::Variant {
        return Err("expected one scalar type or a fixed tuple".into());
    }
    Ok(())
}

fn reference(target: &Domain) -> Result<Wire> {
    let null = Type::builtin(BuiltinKind::Null);
    let mut parts = Vec::new();
    for path in id_paths(target)? {
        let dtype = target
            .id
            .project_roles(&path[1..], &null)?
            .ok_or("missing key component of a history reference")?;
        parts.push((path[1..].to_vec(), path, carrier(dtype)));
    }
    if key_paths(target)?.len() > parts.len() {
        // A scalar key and the revision have the names of the input columns.
        for (object, ..) in &mut parts {
            if object.is_empty() {
                object.push("id".into());
            }
        }
        let revision = vec!["revision".to_owned()];
        parts.push((revision.clone(), revision, carrier(target.revision.clone())));
    }
    let mut names = BTreeSet::new();
    let mut leaves = Vec::new();
    for (object, roles, dtype) in parts {
        if !names.insert(object.clone()) {
            return Err(format!("ambiguous key component {}", object.join(".")).into());
        }
        leaves.push(KeyLeaf {
            object,
            roles,
            dtype,
        });
    }
    Ok(Wire::Key(leaves))
}

/// Every renamed path must exist on some branch, and on each branch two
/// fields cannot read one key.
pub(super) fn validate_keys(
    branches: &[InputBranch],
    format: Option<&DocumentFormat>,
) -> Result<()> {
    let Some(DocumentFormat::Mapped(storage, names)) = format else {
        return match format {
            None => Ok(()),
            Some(_) => Err("changes json.params accepts only keys".into()),
        };
    };
    if storage.is_some() {
        return Err("changes json.params accepts only keys, the input format is fixed".into());
    }
    let mut known = BTreeSet::new();
    for branch in branches {
        let fields = branch
            .fields
            .iter()
            .map(|field| {
                let dtype = match &field.wire {
                    Wire::Value(dtype) => dtype.clone(),
                    // The roles of a target key are not fields of this history.
                    Wire::Key(_) => Type::builtin(BuiltinKind::String),
                };
                (field.name.clone(), dtype)
            })
            .collect::<Vec<_>>();
        if fields.is_empty() {
            continue;
        }
        let dtype = Type::named_product(&fields)?;
        let mut paths = BTreeSet::new();
        crate::scalar::document_paths(&dtype, &mut Vec::new(), &mut paths)?;
        let own = names
            .iter()
            .filter(|(path, _)| paths.contains(*path))
            .map(|(path, key)| (path.clone(), key.clone()))
            .collect::<BTreeMap<_, _>>();
        known.extend(own.keys().cloned());
        let own = (!own.is_empty()).then(|| DocumentFormat::Mapped(None, own));
        crate::scalar::validate_document_keys(&dtype, own.as_ref())
            .map_err(|why| format!("changes json.params: {why}"))?;
    }
    if let Some(unknown) = names.keys().find(|path| !known.contains(*path)) {
        return Err(format!("changes json.params: unknown field {unknown}").into());
    }
    Ok(())
}
