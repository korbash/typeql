//! Resolve system ID projections into ordinary cell formulas. Saved editor
//! requests and construction use exactly the same rules; the former put
//! temporary formulas in their own overlay and never publish any bindings.

use super::{
    CellFormula, CellId, CellInput, Method, Operation, Result, Selection, StaticType, Type,
};
use crate::semantic_plan::{
    identity::{is_system_id, BuiltinKind, NominalDeclKey, ID_ROLE},
    values::Value,
};
use crate::storage::{
    cell_operation::{Argument, Member},
    ReadCells,
};

pub(crate) trait IdentityProjection: ReadCells + Sized {
    fn complete(&mut self, formula: CellFormula) -> Result<CellId>;
    /// `history` gives the key projection of each history family in `roots`.
    fn key_selection(
        &self,
        receiver: CellId,
        roots: &[NominalDeclKey],
        history: &std::collections::BTreeMap<NominalDeclKey, CellId>,
    ) -> Result<Selection>;

    fn result_type(&mut self, cell: CellId) -> Result<Type> {
        let result = &self.cell(&cell)?.result;
        match (&result.r#type, &result.value) {
            (StaticType::Metric(metric), _) => Ok(metric.result.clone()),
            (StaticType::Set(dtype), _) => Ok(dtype.clone()),
            (_, Value::Error(cause)) => Err(cause.clone().into()),
            _ => Err("expected a fact or a scalar metric".into()),
        }
    }

    fn projection(&mut self, cell: CellId, name: String) -> Result<CellId> {
        self.complete(CellFormula {
            operation: Operation::Member(Member {
                name: Some(name),
                projection: true,
                ..Default::default()
            }),
            inputs: vec![CellInput::Cell(cell)],
        })
    }

    fn identity_call(&mut self, method: Method, receiver: CellId) -> Result<CellId> {
        self.complete(CellFormula {
            operation: Operation::Call {
                method,
                arguments: vec![],
            },
            inputs: vec![CellInput::Cell(receiver)],
        })
    }

    fn apply_id_key(&mut self, receiver: CellId, key: CellId) -> Result<CellId> {
        let field = self.cell(&key)?;
        if field.formula.inputs.first() == Some(&CellInput::Cell(receiver)) {
            return Ok(key);
        }
        self.complete(CellFormula {
            operation: Operation::Member(Member {
                path: Some(Vec::new()),
                ..Default::default()
            }),
            inputs: vec![CellInput::Cell(receiver), CellInput::Cell(key)],
        })
    }

    /// Keep a one-column key on a reference identical to the composition
    /// that storage recovery uses. No serialization or tuple round-trip.
    fn key_position(&mut self, receiver: CellId, index: usize) -> Result<Option<CellId>> {
        let cell = self.cell(&receiver)?;
        if matches!(cell.result.value, Value::Error(_)) {
            // A key without a layout has no positions: the read keeps its error.
            return Ok(None);
        }
        if matches!(
            cell.formula.operation,
            Operation::Call {
                method: Method::KeyOrEmpty,
                ..
            }
        ) {
            return self.identity_part(receiver, &index.to_string());
        }
        if let Operation::Call {
            method: Method::KeyTuple,
            arguments,
        } = &cell.formula.operation
        {
            if index == 0
                || !arguments
                    .first()
                    .and_then(Argument::input)
                    .is_some_and(|len| index <= len)
            {
                return Ok(None);
            }
            if let Some(CellInput::Cell(id)) = cell.formula.inputs.get(index - 1) {
                let value = self.cell(id)?;
                if matches!(value.result.r#type, StaticType::Metric(_)) {
                    // Preserve the requested position across a change of the
                    // root layout. A normalized one-column read must not turn
                    // into the entire new key on a later save.
                    let mut raw = value.formula.clone();
                    if let Operation::Member(member) | Operation::PiecewiseMember(member) =
                        &mut raw.operation
                    {
                        if member.name.as_deref()
                            == Some(crate::semantic_plan::identity::BASE_KEY_FIELD)
                            && cell.formula.inputs.last() == raw.inputs.first()
                        {
                            member.name = Some("@key[1]".into());
                            return self.complete(raw).map(Some);
                        }
                    }
                    return Ok(Some(*id));
                }
            }
        }
        Ok(None)
    }

    fn identity_part(&mut self, receiver: CellId, name: &str) -> Result<Option<CellId>> {
        if let Operation::Call {
            method: Method::KeyOrEmpty,
            ..
        } = &self.cell(&receiver)?.formula.operation
        {
            let raw = self.cell(&receiver)?;
            if let Some(CellInput::Cell(raw)) = raw.formula.inputs.first() {
                if self
                    .result_type(*raw)?
                    .role_projection(name, &Type::builtin(BuiltinKind::Null))?
                    .is_some()
                {
                    return self.projection(*raw, name.to_owned()).map(Some);
                }
            }
        }
        if !matches!(name, "key" | "type") {
            return Ok(None);
        }
        let null = Type::builtin(BuiltinKind::Null);
        let cell = self.cell(&receiver)?;
        let dtype = match &cell.result.r#type {
            StaticType::Metric(metric) => &metric.result,
            StaticType::Set(dtype) => dtype,
            _ => return Ok(None),
        };
        let Some(fields) = dtype.product_layout(&null)? else {
            return Ok(None);
        };
        if !is_system_id(&fields) {
            return Ok(None);
        }
        if name == "type" {
            return self.identity_call(Method::IdType, receiver).map(Some);
        }
        let optional_id = !dtype.disjoint(&null)?;
        let fact = self.id_fact(receiver)?;
        let value_type = fields[0].dtype.without_null(&null)?;
        let key = if let Some(raw) = self.raw_key(fact, &value_type)? {
            self.wrap_key(raw, fact)?
        } else {
            // Structural facts concatenate the primitive leaves of each role
            // in canonical order, including nested nominal and history keys.
            let mut leaves = Vec::new();
            self.key_leaves(fact, &value_type, &mut leaves)?;
            self.key_tuple(leaves, fact)?
        };
        if !optional_id {
            return Ok(Some(key));
        }
        // A missing ID and a present ID of null are distinct. Only the
        // latter has a (zero-length) key.
        self.complete(CellFormula {
            operation: Operation::Call {
                method: Method::KeyPick,
                arguments: vec![],
            },
            inputs: vec![CellInput::Cell(receiver), CellInput::Cell(key)],
        }).map(Some)
    }

    /// The fact whose system ID is `id`.
    fn id_fact(&mut self, id: CellId) -> Result<CellId> {
        let cell = self.cell(&id)?;
        match (&cell.formula.operation, cell.formula.inputs.first()) {
            (
                Operation::Call {
                    method: Method::Id, ..
                },
                Some(CellInput::Cell(fact)),
            ) => Ok(*fact),
            _ => self.projection(id, ID_ROLE.into()),
        }
    }

    /// A key that the declarations do not give to `fact`. Keys are built
    /// outside the evaluation of a cell, so a failure of the model would
    /// otherwise leave the read without a cell. The cause becomes the value
    /// of a key of the same fact: it is reported where the key is read, and
    /// a later save rebuilds the key from the fact like any other.
    fn unreadable_key(&mut self, cause: &crate::CoreError, fact: CellId) -> Result<CellId> {
        let cause = self.complete(CellFormula {
            operation: Operation::Error(cause.to_string()),
            inputs: vec![],
        })?;
        self.complete(CellFormula {
            operation: Operation::Call {
                method: Method::KeyTuple,
                arguments: vec![Argument::Input(1)],
            },
            inputs: vec![CellInput::Cell(cause), CellInput::Cell(fact)],
        })
    }

    fn raw_key(&mut self, fact: CellId, value_type: &Type) -> Result<Option<CellId>> {
        if let Some(roots) = value_type.nominal_roots() {
            if let Some(raw) = crate::history::history_key_metric(self, fact)? {
                return Ok(Some(raw));
            }
            let mut history = std::collections::BTreeMap::new();
            for (root, field) in crate::history::family_keys(fact, value_type, &roots, self)? {
                history.insert(root, self.complete(field)?);
            }
            let plan = self.key_selection(fact, &roots, &history)?;
            return self.complete(plan.formula).map(Some);
        }
        Ok(None)
    }

    /// The key tuple of a fact over its raw key. A raw key that is an error,
    /// or has no common flat layout, stays the only position of the tuple.
    /// The evaluation of the tuple reports it, and a change of the raw key
    /// rebuilds the tuple.
    fn wrap_key(&mut self, raw: CellId, fact: CellId) -> Result<CellId> {
        let dtype = match self.result_type(raw) {
            Ok(dtype) => dtype,
            Err(crate::CoreError::Invalid(_) | crate::CoreError::Semantic(_)) => {
                return self.key_tuple(vec![raw], fact);
            }
            Err(error) => return Err(error),
        };
        let null = Type::builtin(BuiltinKind::Null);
        if dtype.product_layout(&null)?.is_some() {
            if !dtype.disjoint(&null)? {
                return self.complete(CellFormula {
                    operation: Operation::Call {
                        method: Method::KeyOrEmpty,
                        arguments: vec![],
                    },
                    inputs: vec![CellInput::Cell(raw), CellInput::Cell(fact)],
                });
            }
            let mut formula = self.cell(&raw)?.formula.clone();
            if let Operation::Member(member) | Operation::PiecewiseMember(member) =
                &mut formula.operation
            {
                if member.name.as_deref() == Some(crate::semantic_plan::identity::BASE_KEY_FIELD) {
                    member.name = Some("@key.whole".into());
                    return self.complete(formula);
                }
            }
            return Ok(raw);
        }
        if dtype.without_null(&null)?.is_unit_carrier() {
            // Keep the declaration as an input even when it contributes no
            // column. A save can replace this singleton by a wider root.
            return self.complete(CellFormula {
                operation: Operation::Call {
                    method: Method::KeyTuple,
                    arguments: vec![Argument::Input(0)],
                },
                inputs: vec![CellInput::Cell(raw), CellInput::Cell(fact)],
            });
        }
        self.key_tuple(vec![raw], fact)
    }

    fn key_tuple(&mut self, leaves: Vec<CellId>, fact: CellId) -> Result<CellId> {
        // Build a packed suffix once for every position. An absent leaf
        // contributes no position. Equal suffixes are shared cells rather
        // than enumerating all subsets of the optional leaves.
        let null = Type::builtin(BuiltinKind::Null);
        let mut packed = std::collections::VecDeque::new();
        for leaf in leaves.into_iter().rev() {
            if packed.is_empty() || self.result_type(leaf)?.disjoint(&null)? {
                packed.push_front(leaf);
                continue;
            }
            let mut next = std::collections::VecDeque::new();
            for index in 0..=packed.len() {
                let present = if index == 0 { leaf } else { packed[index - 1] };
                let mut inputs = vec![CellInput::Cell(leaf), CellInput::Cell(present)];
                if let Some(absent) = packed.get(index) {
                    inputs.push(CellInput::Cell(*absent));
                }
                next.push_back(self.complete(CellFormula {
                    operation: Operation::Call {
                        method: Method::KeyPick,
                        arguments: vec![],
                    },
                    inputs,
                })?);
            }
            packed = next;
        }
        let count = packed.len();
        packed.push_back(fact);
        self.complete(CellFormula {
            operation: Operation::Call {
                method: Method::KeyTuple,
                arguments: vec![Argument::Input(count)],
            },
            inputs: packed.into_iter().map(CellInput::Cell).collect(),
        })
    }

    fn key_leaves(&mut self, value: CellId, dtype: &Type, leaves: &mut Vec<CellId>) -> Result<()> {
        let null = Type::builtin(BuiltinKind::Null);
        let clean = dtype.without_null(&null)?;
        if clean.is_empty()? || clean.is_unit_carrier() {
            return Ok(());
        }
        if let Some(fields) = dtype.product_layout(&null)? {
            for field in fields.iter() {
                let child = self.projection(value, field.name.clone())?;
                self.key_leaves(child, &field.dtype, leaves)?;
            }
        } else if let Some(key) = self.raw_key(value, &dtype.without_null(&null)?)? {
            let key_type = self.result_type(key)?;
            self.key_leaves(key, &key_type, leaves)?;
        } else {
            if clean.has_product_type()
                || clean.needs_fact_key()
                || !clean.disjoint(&Type::builtin(BuiltinKind::Unit))?
            {
                return Err(
                    "system key requires a common flat layout across the selected alternatives"
                        .into(),
                );
            }
            leaves.push(value);
        }
        Ok(())
    }
}
