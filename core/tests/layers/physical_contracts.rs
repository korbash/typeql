//! Contract checks may read completed cells and ask the same logical proofs
//! as expression evaluation. They cannot execute declarations or plan queries.
use super::{logical, under_any, violations, within};

// Enum variants imported by a glob are not module aliases. Register the
// physical ones so "use Operation::*" cannot hide a dependency in a pattern.
pub(super) fn variants(owner: &str) -> &'static [&'static str] {
    match owner {
        "storage::cell_operation::Operation" => &[
            "RowColumn",
            "ImplementationChoice",
            "ImplementationColumn",
            "ImplementationRead",
            "ImplementationRecovery",
            "ImplementationRepresentation",
            "ImplementationRole",
            "ImplementationSlot",
            "ImplementationWriter",
        ],
        "storage::ProjectName" => &["ArrivalOwner", "Writer"],
        _ => &[],
    }
}

pub(super) fn contract_variant(path: &str) -> bool {
    path.rsplit_once("::")
        .is_some_and(|(owner, variant)| variants(owner).contains(&variant))
}

pub(super) fn forbidden(module: &str, dependency: &str) -> bool {
    if logical(module) {
        return contract_variant(dependency)
            || under_any(
                dependency,
                &[
                    "cell_evaluation",
                    "storage::bindings",
                    "refresh",
                    "interrupt::choice_mode",
                ],
            );
    }
    within(module, "cell_evaluation")
        && (under_any(
            dependency,
            &[
                "context",
                "storage::Store",
                "storage::CURRENT_CELLS",
                "storage::CellReader",
                "storage::CellOverlay",
                "storage::LocalCells",
                "read_model",
                "recoverability",
                "module_graph",
                "sql",
                "statistics",
                "interrupt::choice_mode",
            ],
        ) || (within(module, "cell_evaluation::contracts")
            && under_any(
                dependency,
                &[
                    "semantic_plan::evaluation::Evaluator",
                    "semantic_plan::evaluation::evaluate_cell",
                    "cell_evaluation::evaluate",
                ],
            )))
}

#[test]
fn contracts_read_the_graph_without_a_reverse_dependency() {
    for source in [
        "use crate::storage::bindings::infer_row_key;",
        "use crate::storage::cell_operation::Operation as Op; fn f() { Op::RowColumn(name); }",
        "use crate::storage::cell_operation::Operation::ImplementationChoice;",
        "use crate::storage::cell_operation::Operation; fn f(v: Operation) { use Operation::*; match v { RowColumn(_) => (), _ => () } }",
        "use crate::storage::cell_operation::Operation::*; fn f(v: V) { match v { ImplementationChoice => (), _ => () } }",
        "use crate::storage::ProjectName::*; fn f(v: V) { if let ArrivalOwner(k) = v {} }",
        "use crate::storage::ProjectName::*; fn f() { Writer(key); }",
        "use crate::storage::ProjectName as P; fn f() { P::Writer(key); }",
        "use crate::refresh::{Fill as F, Mutation};",
        "fn f() { crate::cell_evaluation::evaluate(e, f, cells); }",
        "use crate::interrupt::choice_mode;",
    ] {
        for module in [
            "semantic_plan::evaluation",
            "semantic_plan::evaluation::selection",
            "semantic_plan::evaluation::declarations",
        ] {
            assert!(!violations(module, source).is_empty(), "{module}: {source}");
        }
    }

    let contracts = "cell_evaluation::contracts";
    for source in [
        "use crate::storage::Store as S;",
        "fn f() { crate::context::current().store.fetch(); }",
        "use crate::storage::CURRENT_CELLS;",
        "use crate::semantic_plan::evaluation::Evaluator as Logic;",
        "use crate::semantic_plan::evaluation::evaluate_cell as complete;",
        "fn f() { super::evaluate(e, f, cells); }",
        "use crate::sql::planner::Plans;",
        "use crate::statistics::StatisticsSnapshot;",
    ] {
        assert!(!violations(contracts, source).is_empty(), "{source}");
    }
    assert!(violations(
        contracts,
        "use crate::{storage::ReadCells, semantic_plan::evaluation::TypeEvidence};",
    )
    .is_empty());
}

// Each evaluator delegates or rejects what it does not own. Check their
// explicit arms together so a new Operation cannot fall through both.
#[test]
fn every_cell_operation_has_an_explicit_handler() {
    use std::{collections::BTreeSet, fs, path::Path};
    use syn::{visit::Visit, Expr, Item, Pat};

    #[derive(Default)]
    struct Handlers(BTreeSet<String>);
    impl Handlers {
        fn record(&mut self, pat: &Pat) {
            let path = match pat {
                Pat::Or(or) => return or.cases.iter().for_each(|p| self.record(p)),
                Pat::Ident(i) => {
                    self.0.insert(i.ident.to_string());
                    return;
                }
                Pat::TupleStruct(s) => &s.path,
                // NamedValue for a writer is only a special case. Count the
                // general handler, not a branch with a nested key pattern.
                Pat::Struct(s)
                    if s.fields
                        .iter()
                        .all(|f| matches!(&*f.pat, Pat::Ident(i) if i.subpat.is_none())) =>
                {
                    &s.path
                }
                Pat::Path(p) => &p.path,
                _ => return,
            };
            self.0
                .insert(path.segments.last().unwrap().ident.to_string());
        }
    }
    impl<'ast> Visit<'ast> for Handlers {
        fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
            if item.sig.ident == "evaluate" {
                self.visit_block(&item.block);
            }
        }

        fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
            if item.sig.ident == "evaluate_operation" {
                self.visit_block(&item.block);
            }
        }

        fn visit_expr_match(&mut self, expr: &'ast syn::ExprMatch) {
            let Expr::Reference(r) = &*expr.expr else {
                return;
            };
            let Expr::Field(f) = &*r.expr else { return };
            if matches!(&f.member, syn::Member::Named(name) if name == "operation") {
                for arm in expr.arms.iter().filter(|a| a.guard.is_none()) {
                    self.record(&arm.pat);
                }
            }
        }
    }
    let source = |file: &str| {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(file);
        syn::parse_file(&fs::read_to_string(file).unwrap()).unwrap()
    };
    let declared = source("storage/cells/operation.rs")
        .items
        .into_iter()
        .find_map(|item| {
            let Item::Enum(e) = item else { return None };
            (e.ident == "Operation").then(|| {
                e.variants
                    .into_iter()
                    .map(|v| v.ident.to_string())
                    .collect::<BTreeSet<_>>()
            })
        })
        .expect("cell Operation enum");
    let mut physical = Handlers::default();
    physical.visit_file(&source("cell_evaluation.rs"));
    let mut logical = Handlers::default();
    logical.visit_file(&source("semantic_plan/evaluation.rs"));
    assert_eq!(
        physical.0,
        variants("storage::cell_operation::Operation")
            .iter()
            .map(|name| name.to_string())
            .collect::<BTreeSet<_>>()
    );
    assert!(logical.0.is_disjoint(&physical.0));
    logical.0.extend(physical.0);
    assert_eq!(
        declared, logical.0,
        "missing or unexpected operation handler"
    );
}
