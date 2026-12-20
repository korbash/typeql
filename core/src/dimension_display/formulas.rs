//! Resolve explicit presentation formulas before planning SQL. Default
//! presentation is a projection of the value itself, independent of imports.
use super::Result;
use crate::semantic_plan::{
    identity::{BaseIdentity, BuiltinKind},
    values::StaticType,
    Type,
};
use crate::sets::Node;
use crate::storage::{CellId, CellOverlay, LocalCells, ReadCells, Store};
use std::collections::{HashMap, HashSet};

pub(crate) struct DisplayFormula {
    pub(crate) cell: CellId,
    pub(crate) result: Type,
}

#[derive(Default)]
pub(crate) struct DisplayFormulas {
    pub(crate) row: Option<DisplayFormula>,
    by_type: HashMap<Type, DisplayFormula>,
}

impl DisplayFormulas {
    pub(crate) fn bindings(&self) -> impl Iterator<Item = (&Type, &DisplayFormula)> {
        self.by_type.iter()
    }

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
        columns: &[(String, Option<CellId>)],
        local: &LocalCells,
    ) -> Result<Self> {
        let mut formulas = Self::default();
        if !store.has_display_values() {
            return Ok(formulas);
        }
        let mut resolver = Resolver {
            store,
            local,
            visiting: HashSet::new(),
            visited: HashSet::new(),
        };
        for (name, column) in columns {
            let dtype = match column {
                Some(id) => match &resolver.fetch().cell(id)?.result.r#type {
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
                        let Some(formula) = resolver.read(setting.cell)? else {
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
    }
}

fn cannot_display(column: &str) -> crate::CoreError {
    format!("display column {column} requires a common SQL scalar type").into()
}

struct Resolver<'a> {
    store: &'a Store,
    local: &'a LocalCells,
    visiting: HashSet<Type>,
    visited: HashSet<Type>,
}

impl Resolver<'_> {
    fn fetch(&self) -> CellOverlay<'_> {
        CellOverlay { store: self.store, local: self.local }
    }

    fn prepare_type(
        &mut self,
        dtype: &Type,
        column: &str,
        formulas: &mut DisplayFormulas,
    ) -> Result<()> {
        let null = Type::builtin(BuiltinKind::Null);
        let dtype = dtype.without_null(&null)?;
        // The system ID presents the fact's own constructor and payload.
        // Traversing its operand as an ordinary tuple field would require
        // a visible user label (and could introduce joins just to read it).
        if matches!(dtype.logical_node(), Some(Node::Product { fields })
            if crate::semantic_plan::identity::is_system_id(fields))
        {
            return Ok(());
        }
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
            let formula = self.read(cell)?.ok_or_else(|| cannot_display(column))?;
            self.prepare_type(&formula.result, column, formulas)?;
            formulas.by_type.insert(dtype.clone(), formula);
        } else if let (None, Some(Node::Union { parts })) = (roots, dtype.logical_node()) {
            // A union on one nominal root already has its common display
            // or carried key. Only heterogeneous unions dispatch by arm.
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

    fn read(&self, cell: CellId) -> Result<Option<DisplayFormula>> {
        let selected = self.fetch().cell(&cell)?;
        let StaticType::Metric(metric) = &selected.result.r#type else {
            return Ok(None);
        };
        Ok(Some(DisplayFormula {
            cell,
            result: metric.result.clone(),
        }))
    }
}
