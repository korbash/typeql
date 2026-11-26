//! Fact labels are lowered only for the output columns of a display request.
use super::*;
use crate::formula::{Branch, Operator};
use crate::model::StorageKind;
use crate::semantic_plan::{domains::Domain, identity::BuiltinKind};
use crate::sets::Node;
use crate::storage::bindings::columns;

const DISPLAY_TYPE_ERROR: &str = "display column requires a common SQL scalar type";

impl View<'_> {
    pub(super) fn display_value(
        &mut self,
        name: &str,
        column: &CellId,
        dtype: &Type,
        receiver: Option<&CellId>,
    ) -> Result<usize> {
        let carrier = self.cell(column)?;
        if let Some(receiver) = receiver {
            if let Some(domain) = self.physical.cell_dimension_domain(receiver)? {
                if let Some(setting) = self.physical.cell_display_value(&domain)? {
                    return self
                        .display_label(carrier, &setting.cell, Some(receiver))
                        .map(|(label, _)| label);
                }
            }
        }
        self.display_type(carrier, dtype)
            .map_err(|error| match error {
                crate::CoreError::Invalid(message) if message == DISPLAY_TYPE_ERROR => {
                    format!("display column {name} requires a common SQL scalar type").into()
                }
                error => error,
            })
    }

    fn display_type(&mut self, carrier: usize, dtype: &Type) -> Result<usize> {
        let dtype = dtype.without_null(&Type::builtin(BuiltinKind::Null))?;
        if dtype.is_empty()? {
            return Ok(carrier);
        }
        if let Some(setting) = self.physical.cell_display_value_for_type(&dtype)? {
            return self
                .display_label(carrier, &setting, None)
                .map(|(label, _)| label);
        }

        let unit = Type::builtin(BuiltinKind::Unit);
        if dtype.subtype(&unit)? {
            let (when, value) = self.unit_display(carrier)?;
            let null = self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Null {},
            })?;
            return self.display_case(
                vec![Branch {
                    when,
                    then_value: value,
                }],
                null,
            );
        }
        match dtype.set_node() {
            Some(Node::Union { parts }) => self.display_union(carrier, parts, &unit),
            _ if dtype.display_scalar_kind(self.day.as_ref())?.is_some() => Ok(carrier),
            _ if bindings::nominal_domain(&dtype)?.is_some() => {
                self.reference_kind(&dtype)?;
                Ok(carrier)
            }
            _ => Err(DISPLAY_TYPE_ERROR.into()),
        }
    }

    fn display_union(&mut self, carrier: usize, parts: &[Type], unit: &Type) -> Result<usize> {
        // A fact tag names its nominal root. Alternatives with the same root
        // use the display of their common ancestor.
        let mut roots = BTreeMap::new();
        let mut scalar = BTreeSet::new();
        let mut has_unit = false;
        for part in parts {
            if let Some(base) = bindings::nominal_domain(part)? {
                roots
                    .entry(base.key()?)
                    .or_insert_with(|| (base, Vec::new()))
                    .1
                    .push(part);
            } else if part.subtype(unit)? {
                has_unit = true;
            } else {
                scalar.insert(
                    part.display_scalar_kind(self.day.as_ref())?
                        .ok_or(DISPLAY_TYPE_ERROR)?,
                );
            }
        }
        if roots.is_empty() && !has_unit && scalar.len() == 1 {
            return Ok(carrier);
        }
        let mut kinds = scalar.clone();
        let mut branches = Vec::new();
        if has_unit {
            let (when, value) = self.unit_display(carrier)?;
            kinds.insert(StorageKind::String);
            branches.push((when, value, StorageKind::String));
        }
        for (name, (base, parts)) in roots {
            let root = Type::Base(base);
            let common = std::iter::successors(parts.first().copied(), |ty| ty.refinement_parent())
                .find(|ty| parts.iter().all(|part| part.ancestor(ty)))
                .unwrap_or(&root);
            let (value, kind) =
                if let Some(setting) = self.physical.cell_display_value_for_type(common)? {
                    self.display_label(carrier, &setting, None)?
                } else {
                    (
                        carrier,
                        self.reference_kind(common)?.ok_or(DISPLAY_TYPE_ERROR)?,
                    )
                };
            kinds.insert(kind);
            let key = self.exact_key(carrier)?;
            let domain = self.display_call("fact_base", key)?;
            let tag = self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal { value: name.into() },
            })?;
            let when = self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Compare {
                    operator: Operator::Equal,
                    left: domain,
                    right: tag,
                },
            })?;
            branches.push((when, value, kind));
        }
        let textual = kinds.len() > 1;
        let branches = branches
            .into_iter()
            .map(|(when, value, kind)| {
                let then_value = if textual {
                    self.display_text(value, kind)?
                } else {
                    value
                };
                Ok(Branch { when, then_value })
            })
            .collect::<Result<Vec<_>>>()?;
        let default = match (scalar.len(), scalar.first()) {
            (0, _) => self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Null {},
            })?,
            (1, Some(&kind)) if textual => self.display_text(carrier, kind)?,
            _ if textual => self.display_mixed_text(carrier, &scalar)?,
            _ => carrier,
        };
        let value = self.display_case(branches, default)?;
        match kinds.first().filter(|_| !textual) {
            Some(StorageKind::Date) => self.display_call("display_date", value),
            Some(StorageKind::String) if !scalar.is_empty() || has_unit => {
                self.display_call("to_varchar", value)
            }
            _ => Ok(value),
        }
    }

    fn display_case(&mut self, branches: Vec<Branch>, default: usize) -> Result<usize> {
        if branches.is_empty() {
            return Ok(default);
        }
        self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Case { branches, default },
        })
    }

    fn display_text(&mut self, carrier: usize, kind: StorageKind) -> Result<usize> {
        self.display_call(&format!("display_text_{kind}"), carrier)
    }

    fn display_mixed_text(
        &mut self,
        carrier: usize,
        kinds: &BTreeSet<StorageKind>,
    ) -> Result<usize> {
        let suffix = kinds
            .iter()
            .map(|kind| kind.as_str())
            .collect::<Vec<_>>()
            .join("_");
        self.display_call(&format!("display_scalar_text_{suffix}"), carrier)
    }

    fn display_call(&mut self, name: &str, argument: usize) -> Result<usize> {
        self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Call {
                name: name.into(),
                arguments: vec![argument],
            },
        })
    }

    fn unit_display(&mut self, carrier: usize) -> Result<(usize, usize)> {
        let key = self.exact_key(carrier)?;
        let when = self.display_call("is_unit_key", key)?;
        let value = self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Literal {
                value: "all".into(),
            },
        })?;
        Ok((when, value))
    }

    pub(super) fn reference_kind(&mut self, dtype: &Type) -> Result<Option<StorageKind>> {
        let key = dtype.hash()?;
        if let Some(&kind) = self.reference_kinds.get(&key) {
            return Ok(kind);
        }
        let kind = self.reference_kind_uncached(dtype)?;
        self.reference_kinds.insert(key, kind);
        Ok(kind)
    }

    fn reference_kind_uncached(&mut self, mut dtype: &Type) -> Result<Option<StorageKind>> {
        let store = self.physical;
        let day = self.day.clone();
        let contracts = self.recoveries()?;
        loop {
            let requested = Domain::typed(dtype.clone());
            let mut kind = None;
            for binding in contracts {
                let recovery = &binding.recovery;
                let Some(domain) = binding.domain.as_ref() else {
                    continue;
                };
                // A fact-valued recovery shows the key itself, not an identity.
                if !requested.equivalent(domain)? || recovery.is_fact_value() {
                    continue;
                }
                let selection = recovery.target_selection.cell(store)?;
                let (_, identity) = columns(store, &selection)?
                    .into_iter()
                    .find(|(name, _)| name == &recovery.identity)
                    .ok_or("selected binding has no identity metric")?;
                let value = store.cell_result_required(&identity)?;
                let StaticType::Metric(identity) = value.r#type else {
                    return Err("selected identity is not a metric".into());
                };
                // A selected identity may itself be a nominal fact. Its
                // encoded value is already carried by the reference.
                if bindings::nominal_domain(&identity.result)?.is_some() {
                    continue;
                }
                let scalar = identity
                    .result
                    .display_scalar_kind(day.as_ref())?
                    .ok_or(DISPLAY_TYPE_ERROR)?;
                require_common_kind(&mut kind, scalar)?;
            }
            if kind.is_some() {
                return Ok(kind);
            }
            let Some(parent) = dtype.refinement_parent() else {
                return Ok(None);
            };
            dtype = parent;
        }
    }

    fn display_label(
        &mut self,
        carrier: usize,
        setting: &CellId,
        receiver: Option<&CellId>,
    ) -> Result<(usize, StorageKind)> {
        let (formula, value) = self.load(setting)?;
        let (metric, dtype) = match (value.value, value.r#type) {
            (Value::Metric(metric), StaticType::Metric(dtype)) => (metric, dtype.result),
            (Value::Error(cause), _) => return Err(cause.into()),
            _ => return Err("invalid _value display formula".into()),
        };
        let label = if let Some(receiver) = receiver {
            self.apply(setting, receiver)?
        } else {
            let source = self.resolve_source(&metric.source, &formula)?;
            let mut input = &source;
            while let Source::Filter { input: parent, .. } = input {
                input = parent;
            }
            let pullback = Pullback {
                from: input.comparison_key()?,
                parent: carrier,
                source: model::Source::Unit,
                row: false,
            };
            self.substituted(pullback, |view| view.cell(setting))?
        };
        let unit = Type::builtin(BuiltinKind::Unit);
        let kinds = if dtype.disjoint(&unit)? {
            dtype
                .display_scalar_kinds(self.day.as_ref())?
                .ok_or(DISPLAY_TYPE_ERROR)?
        } else {
            BTreeSet::new()
        };
        let (label, kind) = match kinds.iter().copied().next() {
            // Unit labels read "all"; with other alternatives the label is text.
            _ if kinds.is_empty() => (self.display_type(label, &dtype)?, StorageKind::String),
            _ if kinds.len() > 1 => (self.display_mixed_text(label, &kinds)?, StorageKind::String),
            Some(StorageKind::Date) => {
                (self.display_call("display_date", label)?, StorageKind::Date)
            }
            Some(kind) => (label, kind),
            None => return Err(DISPLAY_TYPE_ERROR.into()),
        };
        // A null source value is an absent reference. A null label of an
        // existing fact stays in the output row as a null presentation.
        let when = self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::NullCheck { value: carrier },
        })?;
        let null = self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Null {},
        })?;
        let label = self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Case {
                branches: vec![Branch {
                    when,
                    then_value: null,
                }],
                default: label,
            },
        })?;
        Ok((label, kind))
    }
}

fn require_common_kind(current: &mut Option<StorageKind>, other: StorageKind) -> Result<()> {
    if current.is_some_and(|kind| kind != other) {
        return Err(DISPLAY_TYPE_ERROR.into());
    }
    *current = Some(other);
    Ok(())
}
