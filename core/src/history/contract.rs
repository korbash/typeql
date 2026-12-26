//! Family input contracts. The order of attempts is semantic. Field order
//! and the order in which the caller constructed referenced families are not.
use super::*;
use crate::semantic_plan::identity::{BuiltinKind, MetricDeclKey};
use crate::storage::cell_operation::SetRecipe;
use crate::storage::{CellNameKey, ProjectName};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum FieldSource {
    Json(String),
    /// Path within the stable input key. An empty path selects a scalar key.
    Key(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Field {
    pub name: String,
    pub source: FieldSource,
    /// Declared input type, using the target key schema for direct links.
    pub dtype: Type,
    /// A declaration can apply to several distinct, nonzero version labels.
    pub versions: Vec<i64>,
    /// Direct family input slot. The family's own header is always slot zero.
    pub target: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Contract {
    pub versions: Vec<i64>,
    pub fields: Vec<Field>,
    /// One trailing Name input per entry. Each entry points at the
    /// canonical field position and records an explicit '| nil' wrapper.
    bindings: Vec<(usize, bool)>,
}

impl Contract {
    pub(crate) fn new(versions: Vec<i64>) -> Result<Self> {
        let mut seen = BTreeSet::new();
        let mut previous = 0;
        for &label in &versions {
            if !seen.insert(label) {
                return Err(format!("tq.family repeats version {label}").into());
            }
            let group = match label {
                -1 => 0,
                1.. => 1,
                ..=-2 => 2,
                0 => 3,
            };
            if group < previous {
                return Err(format!("tq.family version {label} is out of order: expected deletion, live formats, errors, then waiting").into());
            }
            previous = group;
        }
        if !versions.iter().any(|label| *label > 0) {
            return Err("tq.family requires at least one positive live version".into());
        }
        Ok(Self {
            versions,
            fields: vec![],
            bindings: vec![],
        })
    }

    pub(crate) fn allows_waiting(&self) -> bool {
        self.versions.last() == Some(&0)
    }

    pub(crate) fn candidates(&self) -> impl Iterator<Item = i64> + '_ {
        self.versions.iter().copied().filter(|label| *label != 0)
    }

    /// Test inclusion in the union of earlier document formats. Each
    /// product keeps requirements on different JSON keys correlated. Key
    /// projections have already been checked on the whole key schema.
    pub(crate) fn shadowed(&self) -> Result<Vec<i64>> {
        let mut earlier: Vec<BTreeMap<&str, &Field>> = Vec::new();
        let mut warnings = Vec::new();
        'version: for label in self.candidates() {
            let mut required = BTreeMap::<&str, &Field>::new();
            for field in self.fields.iter().filter(|f| f.versions.contains(&label)) {
                if let FieldSource::Json(name) = &field.source {
                    if let Some(other) = required.insert(name, field) {
                        // Two conversions from one JSON value need not
                        // intersect like their decoded semantic types.
                        if field.dtype != other.dtype || field.target != other.target {
                            continue 'version;
                        }
                    }
                }
            }
            let document = |fields: &BTreeMap<&str, &Field>| -> Result<Type> {
                let mut axes = required
                    .keys()
                    .enumerate()
                    .map(|(index, key)| {
                        let dtype = fields.get(key).map_or_else(Type::any, |f| f.dtype.clone());
                        (format!("field_{index}"), dtype)
                    })
                    .collect::<Vec<_>>();
                match axes.len() {
                    0 => Ok(Type::any()),
                    1 => Ok(axes.pop().unwrap().1),
                    _ => Type::named_product(&axes),
                }
            };
            let mut covered = Type::empty();
            'previous: for fields in &earlier {
                crate::interrupt::charge(1)?;
                for (key, field) in fields {
                    let Some(candidate) = required.get(key) else {
                        continue 'previous;
                    };
                    // A composite link can be an array as well as an
                    // object, even when its key has named roles. A regular
                    // named tuple with the same type accepts objects only.
                    if candidate.target.is_some()
                        && candidate.dtype.has_product_type()
                        && field.target.is_none()
                    {
                        continue 'previous;
                    }
                }
                covered = covered.union(&document(fields)?)?;
            }
            if !earlier.is_empty() && document(&required)?.subtype(&covered)? {
                warnings.push(label);
            }
            earlier.push(required);
        }
        Ok(warnings)
    }

    pub(crate) fn validate_deletion(&self) -> Result<()> {
        if self.versions.first() == Some(&-1)
            && !self.fields.iter().any(|field| {
                field.versions.contains(&-1)
                    && matches!(field.source, FieldSource::Json(_))
                    && field.target.is_none()
                    && field
                        .dtype
                        .single_literal()
                        .is_some_and(|(_, v)| !matches!(v, crate::datum::Datum::Null))
            })
        {
            return Err("tq.family version -1 requires a non-null singleton JSON marker".into());
        }
        Ok(())
    }
}

impl Contract {
    /// Once the field types and target headers are known, alias positions
    /// belong only to the builder, even when a reference was optional.
    pub(crate) fn clear_bindings(&mut self) {
        self.bindings.clear();
    }

    pub(crate) fn aliases(
        &self,
        formula: &CellFormula,
    ) -> Result<BTreeMap<usize, (CellNameKey, bool)>> {
        let names = formula.inputs.iter().filter_map(|input| match input {
            CellInput::Name(name) => Some(name.clone()),
            CellInput::Cell(_) => None,
        });
        let aliases: BTreeMap<_, _> = self
            .bindings
            .iter()
            .zip(names)
            .map(|(&(index, optional), name)| (index, (name, optional)))
            .collect();
        if aliases.len() != self.bindings.len() {
            return Err("missing family field subscription".into());
        }
        Ok(aliases)
    }

    /// A new target can sort before an existing one. Assign all slots again
    /// before sorting fields by their canonical requirements.
    pub(crate) fn extend(
        mut self,
        previous: &CellFormula,
        mut field: Field,
        target: Option<CellId>,
        alias: Option<(CellNameKey, bool)>,
    ) -> Result<CellFormula> {
        let inputs = cells(previous);
        let mut aliases = self.aliases(previous)?;
        if let Some(alias) = alias {
            aliases.insert(self.fields.len(), alias);
        }
        let own = *inputs.first().ok_or("missing family header")?;
        if self.fields.iter().any(|prior| {
            prior.name == field.name && prior.versions.iter().any(|v| field.versions.contains(v))
        }) {
            return Err(format!("overlapping family declarations of {}", field.name).into());
        }
        let others: BTreeSet<_> = inputs
            .iter()
            .copied()
            .chain(target)
            .filter(|header| *header != own)
            .collect();
        let headers: Vec<_> = std::iter::once(own).chain(others).collect();
        let slot = |header| {
            headers
                .iter()
                .position(|&id| id == header)
                .ok_or("unknown family slot")
        };
        for item in &mut self.fields {
            if let Some(i) = item.target {
                item.target = Some(slot(*inputs.get(i).ok_or("invalid family slot")?)?);
            }
        }
        field.target = target.map(slot).transpose()?;
        self.fields.push(field);
        let mut ordered = self
            .fields
            .into_iter()
            .enumerate()
            .map(|(index, field)| {
                Ok((
                    crate::canonical::key(&field)?,
                    field,
                    aliases.remove(&index),
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        ordered.sort_by(|(a, x, _), (b, y, _)| (&x.name, a).cmp(&(&y.name, b)));
        self.fields = Vec::new();
        self.bindings.clear();
        let mut subscriptions = Vec::new();
        for (_, field, alias) in ordered {
            if let Some((key, optional)) = alias {
                self.bindings.push((self.fields.len(), optional));
                subscriptions.push(CellInput::Name(key));
            }
            self.fields.push(field);
        }
        let mut result = recipe(Operation::FamilyHistory(Box::new(self)), headers);
        result.inputs.extend(subscriptions);
        Ok(result)
    }
}

/// A computed lookup with the same static type does not establish a witness.
pub(crate) fn link_target(set: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Domain>> {
    let Some(mut targets) = set_targets(set, fetch)? else {
        return Ok(None);
    };
    if targets.len() != 1 {
        return Ok(None);
    }
    let target = targets.pop_first().unwrap().1;
    Ok((target.kind == Kind::Known
        && target.contract.is_some()
        && unfiltered(target.cell, fetch)? == target.cell)
        .then_some(target))
}

impl Domain {
    /// Derive the ordinary SDK source projections for table contracts. These
    /// helpers are downstream of Family. They are never History inputs.
    pub(crate) fn install_contract(
        &mut self,
        contract: &Contract,
        headers: &[CellId],
        mut finish: impl FnMut(CellFormula) -> Result<CellId>,
    ) -> Result<()> {
        let null = Type::builtin(BuiltinKind::Null);
        self.contract = Some(contract.clone());
        for version in contract.candidates() {
            crate::interrupt::check()?;
            let branch = finish(recipe(
                Operation::HistoryBranch(Some(version)),
                [self.declaration],
            ))?;
            self.variants.insert(Some(version), branch);
            let fields = self.branches.entry(version).or_default();
            let subset = Type::family_member(
                self.family.clone(),
                role(
                    &self.family,
                    &format!("branch:{}", branch_name(Some(version))),
                ),
                Type::Base(BaseIdentity::Declared(self.family.clone())),
            );
            let domain = crate::semantic_plan::domains::Domain::typed(subset).key()?;
            for field in contract
                .fields
                .iter()
                .filter(|f| f.versions.contains(&version))
            {
                let result = if let Some(slot) = field.target {
                    let header = *headers.get(slot).ok_or("invalid object header slot")?;
                    let object = finish(recipe(Operation::ObjectType, [header]))?;
                    if field.dtype.disjoint(&null)? {
                        object
                    } else {
                        let missing = crate::module_graph::type_cell_for(&null, &mut finish)?;
                        let union = SetRecipe::Node(crate::sets::Node::Union { parts: vec![0, 1] });
                        finish(recipe(Operation::Set(union), [object, missing]))?
                    }
                } else {
                    crate::module_graph::type_cell_for(&field.dtype, &mut finish)?
                };
                let key = MetricDeclKey {
                    name: field.name.clone(),
                    namespace: HISTORY_NAMESPACE.into(),
                    domain,
                };
                let declaration = finish(recipe(
                    Operation::SourceField {
                        key,
                        #[cfg(test)]
                        fixture_identity: false,
                        unique: false,
                    },
                    [branch, result],
                ))?;
                if fields.insert(field.name.clone(), declaration).is_some() {
                    return Err(format!("overlapping family declarations of {}", field.name).into());
                }
            }
        }
        Ok(())
    }

    pub(crate) fn input_field(&self, label: i64, name: &str) -> Option<&Field> {
        self.contract
            .as_ref()?
            .fields
            .iter()
            .find(|field| field.name == name && field.versions.contains(&label))
    }
}

/// State roots carry the immutable header address as well as a readable name.
pub(crate) fn state_root(name: &str, header: CellId) -> NominalDeclKey {
    NominalDeclKey {
        namespace: HISTORY_NAMESPACE.into(),
        name: format!("State:{header}:{name}"),
    }
}

pub(crate) fn family_label(family: &NominalDeclKey) -> Option<&str> {
    if family.namespace != HISTORY_NAMESPACE {
        return None;
    }
    Some(family.name.strip_prefix("State:")?.split_once(':')?.1)
}

pub(crate) fn family_name(family: &NominalDeclKey) -> CellNameKey {
    match family_label(family) {
        Some(label) => CellNameKey::Project(ProjectName::Family(label.into())),
        None => CellNameKey::object(&family.namespace, &family.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_keeps_author_order_and_skips_waiting() -> Result<()> {
        let decoder = Contract::new(vec![-1, 7, 2, -3, -2, 0])?;
        assert!(decoder.allows_waiting());
        assert_eq!(decoder.candidates().collect::<Vec<_>>(), [-1, 7, 2, -3, -2]);
        assert!(decoder.validate_deletion().is_err());
        for labels in [
            vec![],
            vec![0],
            vec![-1, -2],
            vec![1, 1],
            vec![1, -1],
            vec![0, 1],
            vec![-3, 1],
        ] {
            assert!(Contract::new(labels).is_err());
        }
        Ok(())
    }

    #[test]
    fn shadowing_uses_document_names_and_wire_type_inclusion() -> Result<()> {
        let mut decoder = Contract::new(vec![2, 1, -2, -3, 0])?;
        for (label, dtype) in [
            (2, Type::builtin(BuiltinKind::String)),
            (1, Type::builtin(BuiltinKind::Number)),
            (-2, Type::builtin(BuiltinKind::String)),
        ] {
            decoder.fields.push(Field {
                name: format!("field_{label}"),
                source: FieldSource::Json("value".into()),
                dtype,
                versions: vec![label],
                target: None,
            });
        }
        assert_eq!(decoder.shadowed()?, [-2]);
        Ok(())
    }

    #[test]
    fn coverage_combines_formats_without_losing_field_correlations() -> Result<()> {
        let boolean = Type::builtin(BuiltinKind::Bool);
        let yes = boolean.literal(&crate::datum::Datum::Boolean(true))?;
        let no = boolean.literal(&crate::datum::Datum::Boolean(false))?;
        let mut decoder = Contract::new(vec![3, 2, 1])?;
        for (label, dtype) in [(3, yes.clone()), (2, no.clone()), (1, boolean.clone())] {
            decoder.fields.push(Field {
                name: "flag".into(),
                source: FieldSource::Json("flag".into()),
                dtype,
                versions: vec![label],
                target: None,
            });
        }
        assert_eq!(decoder.shadowed()?, [1]);
        for (label, dtype) in [(3, yes), (2, no), (1, boolean)] {
            decoder.fields.push(Field {
                name: "other".into(),
                source: FieldSource::Json("other".into()),
                dtype,
                versions: vec![label],
                target: None,
            });
        }
        // The two diagonal rectangles miss both mixed pairs.
        assert!(decoder.shadowed()?.is_empty());
        Ok(())
    }

    #[test]
    fn named_tuple_does_not_cover_array_form_of_a_composite_link() -> Result<()> {
        let number = Type::builtin(BuiltinKind::Number);
        let pair = Type::named_product(&[("x".into(), number.clone()), ("y".into(), number)])?;
        let mut decoder = Contract::new(vec![2, 1])?;
        for (label, target) in [(2, None), (1, Some(0))] {
            decoder.fields.push(Field {
                name: "actor".into(),
                source: FieldSource::Json("actor".into()),
                dtype: pair.clone(),
                versions: vec![label],
                target,
            });
        }
        assert!(decoder.shadowed()?.is_empty());
        Ok(())
    }

    #[test]
    fn family_key_uses_full_name_and_tracks_schema_changes() {
        let left = state_root("catalog.Entry", CellId::fixture("a"));
        let right = state_root("catalog.Entry", CellId::fixture("b"));
        assert_ne!(left, right);
        assert_eq!(family_name(&left), family_name(&right));
        assert_eq!(family_label(&left), Some("catalog.Entry"));
    }
}
