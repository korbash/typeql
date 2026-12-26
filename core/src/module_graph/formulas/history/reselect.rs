//! A public type name can move without replaying the Lua module that read
//! it. Rebuild the decoder from headers, never from target populations.
use super::*;
use crate::{
    history::{Contract, FieldSource},
    semantic_plan::{
        evaluation::ReadNames, identity::BuiltinKind, subject::cells, values::StaticType, Type,
    },
};

fn schema(cell: CellId, fetch: &mut dyn ReadCells) -> Result<Type> {
    let node = fetch.cell(&cell)?;
    let StaticType::Set(dtype) = &node.result.r#type else {
        return Err("family input must be a dimension".into());
    };
    Ok(dtype.clone())
}

impl Graph {
    pub(in crate::module_graph) fn family_checks(
        states: CellId,
        fetch: &mut dyn ReadCells,
    ) -> Result<CellFormula> {
        if matches!(fetch.cell(&states)?.result.r#type, StaticType::Error) {
            return Ok(recipe(Operation::FamilyChecks, [states]));
        }
        let d = logical::domain(states, fetch)?.ok_or("missing family decoder")?;
        let fields = d
            .branches
            .values()
            .flat_map(|branch| branch.values())
            .copied();
        let helpers = d.variants.values().copied().chain(fields);
        Ok(recipe(
            Operation::FamilyChecks,
            std::iter::once(states).chain(helpers),
        ))
    }

    pub(in crate::module_graph) fn select_family(
        formula: &CellFormula,
        names: &mut impl ReadNames,
        fetch: &mut dyn ReadCells,
    ) -> Result<CellFormula> {
        let inputs = cells(formula);
        match &formula.operation {
            Operation::Family { name, .. } => {
                let [key, revision] = inputs.as_slice() else {
                    return Err("missing family schemas".into());
                };
                // A failed name resolution is already an input error. Keep
                // the subscription intact for the next successful save.
                if matches!(fetch.cell(key)?.result.r#type, StaticType::Error)
                    || matches!(fetch.cell(revision)?.result.r#type, StaticType::Error)
                {
                    return Ok(formula.clone());
                }
                Ok(recipe(
                    Operation::Family {
                        name: name.clone(),
                        key: schema(*key, fetch)?,
                        revision: schema(*revision, fetch)?,
                    },
                    inputs,
                ))
            }
            Operation::FamilyChecks => Self::family_checks(inputs[0], fetch),
            Operation::FamilyHistory(contract) => {
                match Self::bind_family(formula, contract, &inputs, names, fetch) {
                    Err(error) if !error.invalidates_command() => {
                        // Keep the aliases and original fields so a missing
                        // target can repair without re-executing the reader.
                        let mut failed = formula.clone();
                        let count = contract
                            .fields
                            .iter()
                            .filter_map(|field| field.target)
                            .max()
                            .unwrap_or(0)
                            + 1;
                        let mut cells = 0;
                        failed.inputs.retain(|input| match input {
                            CellInput::Cell(_) => {
                                cells += 1;
                                cells <= count
                            }
                            CellInput::Name(_) => true,
                        });
                        failed.inputs.push(CellInput::Cell(complete(recipe(
                            Operation::Error(error.to_string()),
                            [],
                        ))?));
                        Ok(failed)
                    }
                    result => result,
                }
            }
            _ => Err("expected a family recipe".into()),
        }
    }

    fn bind_family(
        formula: &CellFormula,
        contract: &Contract,
        headers: &[CellId],
        names: &mut impl ReadNames,
        fetch: &mut dyn ReadCells,
    ) -> Result<CellFormula> {
        let own = headers[0];
        let mut d = logical::Domain::from_family(own, fetch)?;
        let mut aliases = contract.aliases(formula)?;
        let null = Type::builtin(BuiltinKind::Null);
        let initial = Contract::new(contract.versions.clone())?;
        let mut rebuilt = recipe(Operation::FamilyHistory(Box::new(initial)), [own]);
        for (index, mut field) in contract.fields.iter().cloned().enumerate() {
            crate::interrupt::charge(1)?;
            let alias = aliases.remove(&index);
            let target = if let Some((name, optional)) = &alias {
                let bindings = names.bindings(name)?;
                let [binding] = bindings.as_slice() else {
                    return Err(format!("missing family field type {name}").into());
                };
                let dtype = schema(binding.cell, fetch)?;
                let target = logical::link_target(binding.cell, fetch)?;
                if target.is_none()
                    && dtype
                        .without_null(&null)?
                        .nominal_roots()
                        .is_some_and(|roots| !roots.is_empty())
                {
                    return Err("family references must target objects of one family".into());
                }
                field.dtype = target
                    .as_ref()
                    .map_or_else(|| dtype.clone(), |t| t.id.clone());
                if *optional || !dtype.disjoint(&null)? {
                    field.dtype = field.dtype.union(&null)?;
                }
                target.map(|t| t.declaration)
            } else if let Some(slot) = field.target {
                let target = *headers.get(slot).ok_or("invalid family target slot")?;
                let key = logical::Domain::from_family(target, fetch)?.id;
                field.dtype = if field.dtype.disjoint(&null)? {
                    key
                } else {
                    key.union(&null)?
                };
                Some(target)
            } else {
                None
            };
            if let FieldSource::Key(path) = &field.source {
                let component =
                    d.id.project_roles(path, &null)?
                        .ok_or("missing stable key component")?;
                if component.is_unit_carrier()
                    || component.has_product_type()
                    || !component.subtype(&field.dtype)?
                {
                    return Err(format!(
                        "stable key component does not fit family field {}",
                        field.name
                    )
                    .into());
                }
            }
            let Operation::FamilyHistory(current) = &rebuilt.operation else {
                unreachable!()
            };
            rebuilt = (**current).clone().extend(&rebuilt, field, target, alias)?;
        }
        let Operation::FamilyHistory(selected) = &rebuilt.operation else {
            unreachable!()
        };
        selected.validate_deletion()?;
        d.install_contract(selected, &cells(&rebuilt), complete)?;
        Ok(rebuilt)
    }
}
