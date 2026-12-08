//! Resolve presentation in the request file's scope, before planning SQL.
use super::{file_scope_key, Result};
use crate::dimensions::Ranking;
use crate::semantic_plan::{
    evaluation::Evaluator,
    identity::{BaseIdentity, BuiltinKind},
    values::{Completed, StaticType},
    Type,
};
use crate::sets::Node;
use crate::storage::{
    cell_operation::{AccessScope, Interface, Operation, SetRecipe},
    CellFormula, CellId, CellInput, CellOverlay, GraphCell, Store,
};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(crate) struct DisplayFormula {
    pub(crate) cell: CellId,
    pub(crate) result: Type,
    pub(crate) explicit: bool,
}

#[derive(Default)]
pub(crate) struct DisplayFormulas {
    pub(crate) row: Option<DisplayFormula>,
    by_type: HashMap<Type, DisplayFormula>,
}

impl DisplayFormulas {
    pub(crate) fn for_type(&self, dtype: &Type) -> Option<&DisplayFormula> {
        self.by_type.get(dtype)
    }

    /// The display formulas of types, read on facts of those types.
    pub(crate) fn by_type(&self) -> impl Iterator<Item = &DisplayFormula> {
        self.by_type.values()
    }

    pub(crate) fn prepare(
        store: &Store,
        root: &CellId,
        columns: &[(String, Option<(CellFormula, Completed)>)],
        path: Option<&str>,
    ) -> Result<Self> {
        Type::with_proof_memo(|| {
            let mut formulas = Self::default();
            let mut resolver = Resolver {
                store,
                has_settings: store.has_display_values(),
                evaluator: crate::module_graph::cell_evaluator()?,
                scope: AccessScope {
                    key: file_scope_key(store, path),
                    qualified: false,
                },
                visiting: HashSet::new(),
                visited: HashSet::new(),
            };
            for (name, column) in columns {
                let dtype = match column {
                    Some((_, value)) => match &value.r#type {
                        StaticType::Metric(metric) => metric.result.clone(),
                        _ => {
                            return Err(crate::CoreError::Internal(
                                "display column is not a metric".into(),
                            ))
                        }
                    },
                    None => {
                        let domain = store
                            .cell_dimension_domain(root)?
                            .ok_or("missing display domain")?;
                        if let Some(setting) = store.cell_display_value(&domain)? {
                            let Some(formula) = resolver.read(setting.cell, true)? else {
                                return Err(cannot_display(name));
                            };
                            resolver.prepare_type(&formula.result, name, &mut formulas)?;
                            formulas.row = Some(formula);
                            continue;
                        }
                        match store.require_result(root)?.r#type {
                            StaticType::Set(dtype) => dtype,
                            _ => {
                                return Err(crate::CoreError::Internal(
                                    "display population is not a set".into(),
                                ))
                            }
                        }
                    }
                };
                resolver.prepare_type(&dtype, name, &mut formulas)?;
            }
            Ok(formulas)
        })
    }
}

fn cannot_display(column: &str) -> crate::CoreError {
    format!("display column {column} requires a common SQL scalar type").into()
}

struct Resolver<'a> {
    store: &'a Store,
    has_settings: bool,
    evaluator: Evaluator,
    scope: AccessScope,
    visiting: HashSet<Type>,
    visited: HashSet<Type>,
}

impl Resolver<'_> {
    fn prepare_type(
        &mut self,
        dtype: &Type,
        column: &str,
        formulas: &mut DisplayFormulas,
    ) -> Result<()> {
        // Without explicit settings, scalar-only types need no formula.
        // In particular a CASE over many scalar literals needs no name lookup.
        if !self.has_settings && !super::reference_type(dtype) {
            return Ok(());
        }
        let null = Type::builtin(BuiltinKind::Null);
        let dtype = dtype.without_null(&null)?;
        if self.visited.contains(&dtype) || dtype.is_empty()? {
            return Ok(());
        }
        if !self.visiting.insert(dtype.clone()) {
            return Err(cannot_display(column));
        }
        let roots = dtype.nominal_roots().filter(|roots| roots.len() == 1);
        let setting = self.store.cell_display_value_for_type(&dtype)?;
        let setting = match (&roots, dtype.logical_node(), setting) {
            (Some(roots), Some(Node::Union { parts }), None) => {
                let root = Type::Base(BaseIdentity::Declared(roots[0].clone()));
                let common = std::iter::successors(parts.first(), |part| part.refinement_parent())
                    .find(|common| parts.iter().all(|part| part.ancestor(common)))
                    .unwrap_or(&root);
                self.store.cell_display_value_for_type(common)?
            }
            (_, _, setting) => setting,
        };
        if let Some(cell) = setting {
            self.prepare_formula(cell, &dtype, true, column, formulas)?;
        } else if let Some(roots) = roots {
            let cell = self.select_id(&dtype)?.ok_or_else(|| {
                let name = &roots[0].name;
                crate::CoreError::from(format!(
                    "display column {column} requires a common SQL scalar type (no unique visible id for {name}, set _value)"
                ))
            })?;
            self.prepare_formula(cell, &dtype, false, column, formulas)?;
        } else if let Some(Node::Union { parts }) = dtype.logical_node() {
            for part in parts {
                self.prepare_type(part, column, formulas)?;
            }
        } else if let Some(fields) = dtype.product_layout(&null)? {
            for field in fields.iter() {
                self.prepare_type(&field.dtype, column, formulas)?;
            }
        }
        self.visiting.remove(&dtype);
        self.visited.insert(dtype);
        Ok(())
    }

    fn prepare_formula(
        &mut self,
        cell: CellId,
        dtype: &Type,
        explicit: bool,
        column: &str,
        formulas: &mut DisplayFormulas,
    ) -> Result<()> {
        let formula = self
            .read(cell, explicit)?
            .ok_or_else(|| cannot_display(column))?;
        self.prepare_type(&formula.result, column, formulas)?;
        formulas.by_type.insert(dtype.clone(), formula);
        Ok(())
    }

    fn read(&self, cell: CellId, explicit: bool) -> Result<Option<DisplayFormula>> {
        let StaticType::Metric(metric) = self.store.require_result(&cell)?.r#type else {
            return Ok(None);
        };
        Ok(Some(DisplayFormula {
            cell,
            result: metric.result,
            explicit,
        }))
    }

    fn select_id(&mut self, dtype: &Type) -> Result<Option<CellId>> {
        // A reference carries a logical result type, without a population
        // expression or a namespace view of its own.
        let receiver = CellFormula {
            operation: Operation::Set(SetRecipe::Structural(dtype.clone())),
            inputs: vec![],
        };
        let cell = receiver.id()?;
        let completed = self.evaluator.evaluate(&receiver, self.store.fetch())?;
        let local = BTreeMap::from([(cell, GraphCell::new(receiver, completed))]);
        let mut interface = Interface::new(self.scope.clone());
        interface.name = Some("id".into());
        let lookup = CellFormula {
            operation: Operation::Interface(interface),
            inputs: vec![CellInput::Cell(cell)],
        };
        let selected = self.evaluator.select_decision(
            &lookup,
            |key| self.store.cell_selector_bindings(key),
            CellOverlay {
                store: self.store,
                local: &local,
            },
        )?;
        match selected.response {
            Ranking::Lookup(best) if selected.formula.operation.condition().is_none() => {
                Ok(match best.as_slice() {
                    [candidate] => Some(selected.candidates[candidate.id - 1].1),
                    _ => None,
                })
            }
            _ => Ok(None),
        }
    }
}
