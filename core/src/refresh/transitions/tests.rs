use super::*;
use crate::{
    refresh::{Address, Changes},
    semantic_plan::{
        evaluation::Evaluator,
        identity::{BaseIdentity, BuiltinKind, MetricDeclKey, NominalDeclKey},
        Type,
    },
    storage::{
        bindings::BindingCell,
        cell_operation::{Argument, Method, Operation, SetRecipe, TableKey},
        CellFormula, CellInput, CellName, NameMetadata,
    },
};

#[test]
fn every_three_state_graph_and_filter_agrees_with_walks() {
    // All 2^9 edge sets, all 2^3 predicates. A shortest path to another
    // vertex has at most two edges, so enumerate the paths independently.
    let names = ["a", "b", "c"];
    for edges in 0..512 {
        let edge = |i: usize, j: usize| edges & (1 << (i * 3 + j)) != 0;
        let mut graph = TransitionGraph::new();
        let mut pairs = Vec::new();
        for (i, start) in names.iter().enumerate() {
            let targets = graph.entry((*start).into()).or_default();
            for (j, end) in names.iter().enumerate() {
                if edge(i, j) {
                    targets.insert((*end).into());
                }
                if i == j || edge(i, j) || (0..3).any(|k| edge(i, k) && edge(k, j)) {
                    pairs.push((i, j));
                }
            }
        }
        let states = States::new(0, reachable(&graph).unwrap());
        for mask in 0..8 {
            let selected = |i: usize| mask & (1 << i) != 0;
            let outputs = names
                .iter()
                .enumerate()
                .map(|(i, name)| ((*name).into(), Datum::Boolean(selected(i))))
                .collect();
            let entry = pairs.iter().any(|&(i, j)| !selected(i) && selected(j));
            let exit = pairs.iter().any(|&(i, j)| selected(i) && !selected(j));
            assert_eq!(states.differs(&outputs, None), entry || exit);
            let mut rows = Membership::default();
            rows.filter(Scalar {
                known: Some(Known::Graph(states.clone(), std::sync::Arc::new(outputs))),
                ..Scalar::default()
            });
            assert_eq!((rows.added, rows.removed), (entry, exit), "{edges} {mask}");
        }
    }
}

#[test]
fn incomplete_closure_is_not_evidence() {
    let graph: TransitionGraph = [
        ("pending".into(), BTreeSet::from(["paid".into()])),
        ("paid".into(), BTreeSet::new()),
    ]
    .into();
    let mut budget = 32;
    assert!(matches!(
        closure(&graph, &mut budget),
        Err(crate::CoreError::Limit(_))
    ));
}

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

    fn dimension(&mut self, name: &str) -> Result<CellId> {
        self.put(
            Operation::Dimension {
                declaration: NominalDeclKey {
                    namespace: "shop".into(),
                    name: name.into(),
                },
            },
            &[],
        )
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
        mutable: BTreeMap<String, Mutation>,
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
            storage: Storage::Table {
                database: "dwh".into(),
                table: name.into(),
                key: None,
            },
            unused: vec![],
            row_inverse: vec![],
            fill: Fill::Changes(Changes {
                input: Address {
                    database: "raw".into(),
                    table: name.into(),
                },
                mutable,
                allow_delete: false,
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
    let deal = m.dimension("Deal")?;
    let id = m.field(deal, "id", number)?;
    let version = m.field(deal, "version", number)?;
    let read = m.put(Operation::Member(Default::default()), &[deal, version])?;
    let condition = m.call(Method::Gt, &[read], Argument::Scalar(1.into()))?;
    let discount = m.field_when(deal, "discount", number, Some(condition))?;
    let property = m.put(Operation::Member(Default::default()), &[deal, discount])?;
    let user = m.dimension("User")?;
    let user_id = m.field(user, "id", number)?;
    let buyer = m.field_when(deal, "buyer", user, Some(condition))?;
    let encoded = m.put(Operation::Member(Default::default()), &[buyer, user_id])?;
    let mut deals = m.table(
        "DEALS",
        deal,
        &[
            ("ID", id),
            ("VERSION", version),
            ("DISCOUNT", discount),
            ("BUYER_ID", encoded),
        ],
        [("VERSION".into(), Mutation::Any)].into(),
    )?;
    let mut analysis = Analysis::new(&m.store, [(&deals, false)])?;
    for cell in [discount, property, encoded] {
        let proof = analysis.prove(cell, deal)?;
        assert!(proof.changed);
        assert!(proof
            .reasons
            .iter()
            .any(|reason| matches!(reason, Reason::Column { column, .. } if column == "VERSION")));
    }
    let Fill::Changes(contract) = &mut deals.fill else {
        unreachable!()
    };
    contract.mutable.clear();
    let mut immutable = Analysis::new(&m.store, [(&deals, false)])?;
    for cell in [property, encoded] {
        assert!(!immutable.prove(cell, deal)?.changed);
    }
    Ok(())
}

#[test]
fn resolved_filters_references_and_interval_assumptions() -> Result<()> {
    let mut m = Model::new()?;
    let ty = |kind| Operation::Set(SetRecipe::Base(BaseIdentity::Builtin(kind)));
    let string = m.put(ty(BuiltinKind::String), &[])?;
    let number = m.put(ty(BuiltinKind::Number), &[])?;
    let user = m.dimension("User")?;
    let user_id = m.field(user, "id", number)?;
    let country = m.field(user, "country", string)?;
    let deal = m.dimension("Deal")?;
    let id = m.field(deal, "id", number)?;
    let buyer = m.field(deal, "buyer", user)?;
    let amount = m.field(deal, "amount", number)?;
    let status = m.field(deal, "status", string)?;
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
    let users = m.table(
        "USERS",
        user,
        &[("ID", user_id), ("COUNTRY", country)],
        [("COUNTRY".into(), Mutation::Any)].into(),
    )?;
    let graph = [
        (
            "pending".into(),
            BTreeSet::from(["paid".into(), "cancelled".into()]),
        ),
        ("paid".into(), BTreeSet::from(["refunded".into()])),
        ("refunded".into(), BTreeSet::new()),
        ("cancelled".into(), BTreeSet::new()),
    ]
    .into();
    let mut deals = m.table(
        "DEALS",
        deal,
        &[
            ("ID", id),
            ("BUYER_ID", buyer_id),
            ("STATUS", status),
            ("AMOUNT", amount),
        ],
        [
            ("STATUS".into(), Mutation::Graph(graph)),
            ("AMOUNT".into(), Mutation::Any),
        ]
        .into(),
    )?;
    let normal =
        |table: &Representation| Analysis::new(&m.store, [(table, false), (&users, false)]);
    let local = LocalCells::new();
    let mut proof = normal(&deals)?.with_local(&local);
    for (set, exit) in [
        (paid_rows, true),
        (refunds, false),
        (closed, false),
        (closed_check, false),
        (positive_refunds, true),
    ] {
        let facts = proof.prove(set, set)?;
        assert_eq!(
            (facts.added, facts.removed, facts.changed),
            (true, exit, false),
            "{facts:?}"
        );
    }
    assert!(proof.prove(status, deal)?.changed);
    assert!(!proof.prove(status, refunds)?.changed);
    assert!(proof.prove(status, closed)?.changed);
    assert!(!proof.prove(ever_paid, closed)?.changed);
    assert!(proof.prove(amount, refunds)?.changed);
    assert!(!proof.prove(buyer, deal)?.changed);
    let country = proof.prove(buyer_country, deal)?;
    assert!(country.changed);
    assert!(country
        .reasons
        .iter()
        .any(|r| matches!(r, Reason::Column { column, .. } if column == "COUNTRY")));
    assert!(!proof.prove(buyers, buyers)?.removed);
    let count = proof.prove(count, buyers)?;
    let total = proof.prove(total, buyers)?;
    assert!(count.changed && total.changed);
    let reads_amount =
        |r: &Reason| matches!(r, Reason::Column { column, .. } if column == "AMOUNT");
    assert!(total.reasons.iter().any(reads_amount));
    assert!(!count.reasons.iter().any(reads_amount));
    let mut broken = Analysis::new(&m.store, [(&deals, true), (&users, false)])?;
    assert!(broken.prove(closed, closed)?.removed);
    assert!(broken.prove(buyer, deal)?.changed);
    // Both keys are Number. The reference stays fixed even though the
    // native representation of an individual key value can change.
    assert!(proof.prove(id, deal)?.changed);
    assert!(broken.prove(id, deal)?.changed);
    assert!(!broken.prove(user, user)?.removed);
    let mut alias = deals.clone();
    let Fill::Changes(contract) = &mut alias.fill else {
        unreachable!()
    };
    contract.input.database = "RAW".into();
    let mut repeated = Analysis::new(&m.store, [(&deals, false), (&alias, true)])?;
    assert!(repeated.prove(closed, closed)?.removed);
    assert!(!normal(&deals)?.prove(closed, closed)?.removed);
    let Fill::Changes(contract) = &mut deals.fill else {
        unreachable!()
    };
    contract.allow_delete = true;
    let mut deletions = normal(&deals)?;
    assert!(deletions.prove(closed, closed)?.removed);
    assert!(deletions.prove(buyer, deal)?.changed);
    let mut untrusted = Analysis::new(&m.store, [])?;
    assert!(untrusted.prove(closed, closed)?.removed);
    assert!(untrusted.prove(id, deal)?.changed);
    Ok(())
}
