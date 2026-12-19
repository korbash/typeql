use super::*;
use crate::{
    refresh::{Address, Changes},
    semantic_plan::{
        evaluation::Evaluator,
        identity::{BaseIdentity, BuiltinKind, MetricDeclKey, NominalDeclKey},
        Type,
    },
    storage::{
        bindings::{BindingCell, Storage},
        cell_operation::{Argument, Method, Operation, SetRecipe, TableKey},
        CellFormula, CellInput, CellName, NameMetadata,
    },
};

struct Model {
    store: std::rc::Rc<Store>,
    evaluator: Evaluator,
}

impl Model {
    fn new() -> Result<Self> {
        use BuiltinKind::*;
        let mut types: crate::temporal::Types = [
            Number,
            String,
            Bool,
            Null,
            Unit,
            Time,
            TimeOfDay,
            Record,
            Duration,
            CalendarDuration,
        ]
        .into_iter()
        .map(|k| (k.name().into(), Type::builtin(k)))
        .collect();
        types.insert(
            "Integer".into(),
            Type::refined(types["Number"].clone(), crate::sets::Predicate::Integer),
        );
        Ok(Self {
            store: Store::memory()?,
            evaluator: Evaluator::new(&types)?,
        })
    }

    fn put(&mut self, operation: Operation, cells: &[CellId]) -> Result<CellId> {
        let formula = CellFormula {
            operation,
            inputs: cells.iter().copied().map(CellInput::Cell).collect(),
        };
        let completed = self.evaluator.evaluate(&formula, self.store.fetch())?;
        if let Value::Error(error) = &completed.value {
            panic!("{formula:?} failed: {error:?}")
        }
        let id = self.store.cell_put(&formula)?;
        self.store.cell_complete(&id, &completed)?;
        Ok(id)
    }

    fn family(&mut self, name: &str, number: CellId) -> Result<(CellId, CellId, CellId)> {
        let integer = self.put(
            Operation::Set(SetRecipe::Structural(Type::refined(
                Type::builtin(BuiltinKind::Number),
                crate::sets::Predicate::Integer,
            ))),
            &[],
        )?;
        let family = self.put(
            Operation::HistoryFamily(NominalDeclKey {
                namespace: "shop".into(),
                name: name.into(),
            }),
            &[integer, number],
        )?;
        let live = self.put(Operation::HistoryBranch(Some(1)), &[family])?;
        let deleted = self.put(Operation::HistoryBranch(None), &[family])?;
        Ok((family, live, deleted))
    }
    fn project(&mut self, domain: CellId, name: &str) -> Result<CellId> {
        self.put(Operation::HistoryProjection(name.into()), &[domain])
    }
    fn views(&mut self, fields: &[CellId]) -> Result<(CellId, CellId)> {
        let history = self.put(Operation::History, fields)?;
        let id = self.project(history, "id")?;
        let revision = self.project(history, "revision")?;
        let state = self.put(
            crate::history::state_key(history)?.operation,
            &[id, revision],
        )?;
        let key = self.put(
            Operation::HistoryProjection("key".into()),
            &[history, state],
        )?;
        let version = self.project(history, "version")?;
        let current = self.put(Operation::Current, &[history, key, revision, version, id])?;
        Ok((history, current))
    }
    fn field(&mut self, domain: CellId, name: &str, ty: CellId) -> Result<CellId> {
        self.field_when(domain, name, ty, None)
    }

    fn field_when(
        &mut self,
        domain: CellId,
        name: &str,
        ty: CellId,
        condition: Option<CellId>,
    ) -> Result<CellId> {
        let mut inputs = vec![domain, ty];
        inputs.extend(condition);
        self.put(
            Operation::SourceField {
                key: MetricDeclKey {
                    namespace: "shop".into(),
                    name: name.into(),
                    domain,
                },
                fixture_identity: false,
                unique: name == "id",
            },
            &inputs,
        )
    }

    fn call(&mut self, method: Method, cells: &[CellId], arg: Argument) -> Result<CellId> {
        self.put(
            Operation::Call {
                method,
                arguments: vec![arg],
            },
            cells,
        )
    }

    fn table(
        &mut self,
        name: &str,
        domain: CellId,
        columns: &[(&str, CellId)],
    ) -> Result<Representation> {
        let selection = self.put(
            Operation::Composition(columns.iter().map(|(name, _)| (*name).into()).collect()),
            &columns.iter().map(|(_, id)| *id).collect::<Vec<_>>(),
        )?;
        let bind = |slot: &str, cell| -> Result<BindingCell> {
            let key = BindingCell::named(name, slot);
            self.store.cell_put_name(
                &key.0,
                &CellName {
                    cell,
                    source: None,
                    metadata: NameMetadata::fixture("shop", None, None),
                },
            )?;
            Ok(key)
        };
        Ok(Representation {
            name: format!("dwh.{name}"),
            domain: bind("domain", domain)?,
            selection: bind("selection", selection)?,
            row: None,
            slots: None,
            optional: false,
            max_lag: None,
            scope: Default::default(),
            storage: Storage::Table(crate::storage::bindings::TableStorage {
                database: "dwh".into(),
                table: name.into(),
                key: None,
                json: Default::default(),
            }),
            unused: vec![],
            row_inverse: vec![],
            fill: Fill::Changes(Changes {
                view: false,
                input: Address {
                    database: "raw".into(),
                    table: name.into(),
                },

                on_schema_change: Default::default(),
            }),
        })
    }
}

#[test]
fn a_fixed_slot_still_depends_on_each_condition_argument() -> Result<()> {
    let mut m = Model::new()?;
    let number = m.put(
        Operation::Set(SetRecipe::Base(BaseIdentity::Builtin(BuiltinKind::Number))),
        &[],
    )?;
    let (u, live, deleted) = m.family("User", number)?;
    let (_, user) = m.views(&[u, live, deleted])?;
    let user_id = m.project(user, "id")?;
    let (d, live, deleted) = m.family("Deal", number)?;
    let stage = m.field(live, "stage", number)?;
    let read = m.put(Operation::Member(Default::default()), &[live, stage])?;
    let condition = m.call(Method::Gt, &[read], Argument::Scalar(1.into()))?;
    let discount = m.field_when(live, "discount", number, Some(condition))?;
    let buyer = m.field_when(live, "buyer", user, Some(condition))?;
    let (deal, current) = m.views(&[d, live, deleted, stage, discount, buyer])?;
    let mut columns = vec![];
    let mut pairs = vec![];
    for domain in [deal, current] {
        let discount = m.project(domain, "discount")?;
        let property = m.put(Operation::Member(Default::default()), &[domain, discount])?;
        let buyer = m.project(domain, "buyer")?;
        let encoded = m.put(Operation::Member(Default::default()), &[buyer, user_id])?;
        let stage = m.project(domain, "stage")?;
        let version = m.project(domain, "version")?;
        for cell in [discount, property, encoded] {
            assert_eq!(
                crate::refresh::states::condition_inputs(cell, &mut m.store.fetch())?,
                BTreeSet::from([stage, version])
            );
            pairs.push((cell, domain));
        }
        if domain == deal {
            columns.extend([
                ("STAGE", stage),
                ("VERSION", version),
                ("DISCOUNT", discount),
                ("BUYER_ID", encoded),
            ]);
        }
    }
    let deals = m.table("DEALS", deal, &columns)?;
    let mut analysis = Analysis::for_profile(&m.store, [(&deals, false)], SchemaProfile::Sqlite)?;
    for (cell, domain) in pairs {
        assert_eq!(analysis.prove(cell, domain)?.changed, domain == current);
    }
    Ok(())
}
#[test]
fn resolved_filters_references_and_interval_assumptions() -> Result<()> {
    let mut m = Model::new()?;
    let ty = |kind| Operation::Set(SetRecipe::Base(BaseIdentity::Builtin(kind)));
    let string = m.put(ty(BuiltinKind::String), &[])?;
    let number = m.put(ty(BuiltinKind::Number), &[])?;
    let (u, v, del) = m.family("User", number)?;
    let country = m.field(v, "country", string)?;
    let (users_history, user) = m.views(&[u, v, del, country])?;
    let user_id = m.project(user, "id")?;
    let country = m.project(user, "country")?;
    let (d, v, del) = m.family("Deal", number)?;
    let buyer = m.field(v, "buyer", user)?;
    let amount = m.field(v, "amount", number)?;
    let status = m.field(v, "status", string)?;
    let (deal, current) = m.views(&[d, v, del, buyer, amount, status])?;
    let id = m.project(deal, "id")?;
    let buyer = m.project(deal, "buyer")?;
    let amount = m.project(deal, "amount")?;
    let status = m.project(deal, "status")?;
    let member = Operation::Member(Default::default());
    let buyer_id = m.put(member.clone(), &[buyer, user_id])?;
    let buyer_country = m.put(member.clone(), &[buyer, country])?;
    let read = m.put(member.clone(), &[deal, status])?;
    let paid = m.call(Method::Eq, &[read], Argument::Scalar("paid".into()))?;
    let refunded = m.call(Method::Eq, &[read], Argument::Scalar("refunded".into()))?;
    let ever_paid = m.call(Method::Or, &[paid, refunded], Argument::Input(1))?;
    let membership = m.put(
        Operation::Call {
            method: Method::Is,
            arguments: vec![
                Argument::Scalar("paid".into()),
                Argument::Scalar("refunded".into()),
            ],
        },
        &[read],
    )?;
    let positive = m.call(Method::Gt, &[amount], Argument::Scalar(0.into()))?;
    let both = m.call(Method::And, &[refunded, positive], Argument::Input(1))?;
    let mut filter = |predicate| m.call(Method::Filter, &[deal, predicate], Argument::Input(1));
    let paid_rows = filter(paid)?;
    let refunds = filter(refunded)?;
    let closed = filter(ever_paid)?;
    let closed_check = filter(membership)?;
    let positive_refunds = filter(both)?;
    let key = m.put(member.clone(), &[closed, buyer_id])?;
    let buyers = m.put(Operation::Image, &[key])?;
    let by = Argument::Table([(TableKey::Name("by".into()), Argument::Input(1))].into());
    let price = m.put(member, &[closed, amount])?;
    let total = m.call(Method::Sum, &[price, key], by.clone())?;
    let count = m.call(Method::Count, &[closed, key], by)?;

    let country_field = m.project(users_history, "country")?;
    let users = m.table("USERS", users_history, &[("COUNTRY", country_field)])?;
    let deals = m.table(
        "DEALS",
        deal,
        &[
            ("ID", id),
            ("BUYER_ID", buyer_id),
            ("STATUS", status),
            ("AMOUNT", amount),
        ],
    )?;
    let current_status = m.project(current, "status")?;
    let current_buyer = m.project(current, "buyer")?;
    let current_paid = m.call(
        Method::Eq,
        &[current_status],
        Argument::Scalar("paid".into()),
    )?;
    let current_rows = m.call(Method::Filter, &[current, current_paid], Argument::Input(1))?;
    let mut alias = deals.clone();
    alias.name = "dwh.ALIAS".into();
    let Fill::Changes(contract) = &mut alias.fill else {
        unreachable!()
    };
    contract.input.database = "RAW".into();
    for breaking in [false, true] {
        let local = LocalCells::new();
        let mut proof = Analysis::for_profile(
            &m.store,
            [(&deals, breaking), (&users, false), (&alias, !breaking)],
            SchemaProfile::Sqlite,
        )?
        .with_local(&local);
        for set in [
            deal,
            paid_rows,
            refunds,
            closed,
            closed_check,
            positive_refunds,
            buyers,
        ] {
            let facts = proof.prove(set, set)?;
            assert_eq!(
                (facts.added, facts.removed, facts.changed),
                (true, false, false),
                "{facts:?}"
            );
        }
        for (metric, on) in [
            (status, deal),
            (status, refunds),
            (status, closed),
            (ever_paid, closed),
            (amount, refunds),
            (buyer_id, deal),
            (id, deal),
        ] {
            let fact = proof.prove(metric, on)?;
            assert!(!fact.changed, "{fact:?}");
        }
        assert!(proof.prove(buyer_country, deal)?.changed);
        for set in [user, current, current_rows] {
            let facts = proof.prove(set, set)?;
            assert!(facts.added && facts.removed);
        }
        for field in [current_status, current_buyer] {
            assert!(proof.prove(field, current)?.changed);
        }
        let count = proof.prove(count, buyers)?;
        let total = proof.prove(total, buyers)?;
        assert!(count.changed && total.changed);
        let reads_amount =
            |r: &Reason| matches!(r, Reason::Column { column, .. } if column == "AMOUNT");
        assert!(total.reasons.iter().any(reads_amount));
        assert!(!count.reasons.iter().any(reads_amount));
    }
    Ok(())
}
