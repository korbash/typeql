//! Two consumers of the same operations. A transition reads the previous
//! operation (if any), an endpoint reads the initial state and the last
//! operation. Snapshot omissions are explicit absent endpoints in both.
use super::*;

impl Schema<'_> {
    fn lag(&self, value: Sql, ascending: bool) -> Sql {
        let partition = self.keys().map(|f| f.read("d")).collect::<Vec<_>>();
        let order = Sql::native(
            NativeOp::Order {
                ascending,
                nulls_last: true,
            },
            [col("d", "seq", P::Int)],
        );
        Sql::native(
            NativeOp::Window {
                name: Some(Window::Lag),
                arguments: 1,
                partition: partition.len(),
                running: false,
            },
            [value].into_iter().chain(partition).chain([order]),
        )
    }

    fn ordered(&self, purpose: Purpose) -> Query {
        let seq = col("d", "seq", P::Int);
        let op = col("d", "op", P::Text);
        let mut projection = vec![seq.clone().aliased("seq"), op.clone().aliased("op")];
        projection.extend(self.fields.iter().map(|f| f.read("d").aliased(&f.slot)));
        match purpose {
            Purpose::Transitions => {
                // After format validation _op is never null. A null lag
                // therefore means first operation, unlike a lagged delete.
                projection.push(self.lag(op, true).aliased("prior_op"));
                projection.extend(
                    self.fields
                        .iter()
                        .map(|f| self.lag(f.read("d"), true).aliased(&f.previous())),
                );
            }
            Purpose::Endpoints => {
                projection.push(self.lag(seq, false).aliased("next_seq"));
            }
        }
        read("delivery", "d", projection).query()
    }

    pub(super) fn pairs(
        &self,
        kind: BatchKind,
        purpose: Purpose,
        layout: Option<&Previous<'_>>,
    ) -> Vec<(String, Query)> {
        let delta = kind == BatchKind::Delta;
        let mut ctes = vec![("baseline".into(), self.baseline(layout))];
        let events = if delta {
            ctes.push(("ordered".into(), self.ordered(purpose)));
            "ordered"
        } else {
            "delivery"
        };
        let prior =
            (delta && purpose == Purpose::Transitions).then(|| col("e", "prior_op", P::Text));
        let baseline = exists(col("s", "witness", P::Int));
        let was = match &prior {
            Some(op) => choose(
                missing(op.clone()),
                baseline,
                equal(op.clone(), Sql::text("update")),
            ),
            None => baseline,
        };
        let mut projection = vec![
            col("e", "seq", P::Int).aliased("seq"),
            was.aliased("was"),
            equal(col("e", "op", P::Text), Sql::text("update")).aliased("present"),
        ];
        for field in self.paired(layout) {
            let previous = match &prior {
                Some(op) => choose(
                    missing(op.clone()),
                    field.read("s"),
                    col("e", &field.previous(), field.carrier),
                ),
                None => field.read("s"),
            };
            projection.push(previous.aliased(&field.previous()));
            projection.push(field.read("e").aliased(&field.slot));
        }
        let mut pairs = read(events, "e", projection);
        pairs.joins.push(self.lookup("e", "baseline", "s", layout));
        let query = if delta {
            if purpose == Purpose::Endpoints {
                pairs
                    .clauses
                    .push(Clause::Where(vec![missing(col("e", "next_seq", P::Int))]));
            }
            pairs.query()
        } else {
            // The disjoint second branch emits only unmatched baseline rows.
            // A confirmed empty snapshot consequently deletes the whole state.
            let mut absent = vec![
                typed_null(P::Int).aliased("seq"),
                Sql::bool(true).aliased("was"),
                Sql::bool(false).aliased("present"),
            ];
            for field in self.paired(layout) {
                absent.push(field.read("s").aliased(&field.previous()));
                absent.push(typed_null(field.carrier).aliased(&field.slot));
            }
            let mut removed = read("baseline", "s", absent);
            removed
                .joins
                .push(self.lookup("s", "delivery", "e", layout));
            removed
                .clauses
                .push(Clause::Where(vec![missing(col("e", "witness", P::Int))]));
            Query::union(vec![pairs.query(), removed.query()], true)
        };
        ctes.push(("pairs".into(), query));
        ctes
    }

    pub(super) fn difference(&self) -> Query {
        let values = self.fields.iter().map(|f| {
            (
                f.name.to_owned(),
                col("p", &f.previous(), f.carrier),
                f.read("p"),
                false,
            )
        });
        let (projection, predicate) = patch(
            col("p", "was", P::Bool),
            col("p", "present", P::Bool),
            values,
            false,
        );
        let mut select = read("pairs", "p", projection);
        select.clauses.push(Clause::Where(vec![predicate]));
        select.query()
    }
}
