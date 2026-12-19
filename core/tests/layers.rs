//! Check production dependencies, not spelling in comments, diagnostics or tests.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use syn::visit::{self, Visit};

#[path = "layers/application.rs"]
mod application;

#[path = "layers/query_context.rs"]
mod query_context;

#[path = "layers/physical_contracts.rs"]
mod physical_contracts;

#[path = "layers/encoding.rs"]
mod encoding;

fn production(attrs: &[syn::Attribute]) -> bool {
    !attrs.iter().any(|a| {
        a.path().is_ident("test")
            || (a.path().is_ident("cfg")
                && a.meta
                    .require_list()
                    .is_ok_and(|m| m.tokens.to_string() == "test"))
    })
}

type Import = (Vec<String>, Option<String>);
fn imports(tree: &syn::UseTree, mut prefix: Vec<String>, output: &mut Vec<Import>) {
    match tree {
        syn::UseTree::Path(p) => {
            prefix.push(p.ident.to_string());
            imports(&p.tree, prefix, output);
        }
        syn::UseTree::Group(g) => {
            for item in &g.items {
                imports(item, prefix.clone(), output);
            }
        }
        syn::UseTree::Name(n) => {
            if n.ident != "self" {
                prefix.push(n.ident.to_string());
            }
            let alias = prefix.last().cloned();
            output.push((prefix, alias));
        }
        syn::UseTree::Rename(n) => {
            if n.ident != "self" {
                prefix.push(n.ident.to_string());
            }
            output.push((prefix, Some(n.rename.to_string())));
        }
        syn::UseTree::Glob(_) => output.push((prefix, None)),
    }
}

// Track explicit imports and paths in the syntax tree. This does not expand macros
// or infer receiver types. Method checks below target the planner's selection API.
// Store canonical crate-relative paths, including the module that introduced an alias.
// A block inherits its enclosing aliases but cannot change a sibling block's bindings.
type Aliases = BTreeMap<String, String>;
fn resolve(module: &str, path: &[String], aliases: &Aliases) -> String {
    let mut result = module.to_owned();
    for segment in path {
        match segment.as_str() {
            "crate" => result.clear(),
            "self" => (),
            "super" => result.truncate(result.rfind("::").unwrap_or(0)),
            name => {
                if !result.is_empty() {
                    result.push_str("::");
                }
                result.push_str(name.trim_start_matches("r#"));
                if let Some(target) = aliases.get(&result) {
                    result = target.clone();
                }
            }
        }
    }
    result
}

fn within(path: &str, parent: &str) -> bool {
    path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|tail| tail.starts_with("::"))
}

fn under_any(path: &str, parents: &[&str]) -> bool {
    parents.iter().any(|p| within(path, p))
}

fn logical(module: &str) -> bool {
    under_any(
        module,
        &[
            "semantic_plan",
            "scalar",
            "dimensions",
            "operations",
            "model",
            "formula",
            "sets",
            "semantics",
        ],
    )
}

fn catalog(module: &str) -> bool {
    under_any(
        module,
        &[
            "storage",
            "module_graph::bindings",
            "module_graph::automatic",
            "module_graph::derivation",
            "recoverability",
        ],
    )
}

// The entry point orchestrates attempts. Search, recovery groups, covers and late
// choices belong to the decision owner. Reuse and test compilation wrap planning.
fn translation(module: &str) -> bool {
    module.strip_prefix("sql::planner::").is_some_and(|child| {
        !under_any(
            child,
            &[
                "context",
                "search",
                "recoveries",
                "materializations",
                "realization",
                "reuse",
                "data_tests",
            ],
        )
    })
}

fn forbidden(module: &str, dependency: &str) -> bool {
    if under_any(
        module,
        &[
            "read_model",
            "dimension_display",
            "storage",
            "semantic_plan::evaluation",
            "data_tests",
            "refresh::plan",
            "sql::planner",
            "sql::data_tests",
            "sql::refresh_impact",
        ],
    ) && under_any(
        dependency,
        &[
            "Engine",
            "context",
            "storage::CURRENT_CELLS",
            "module_graph::Graph",
            "module_graph::cell_evaluator",
        ],
    ) {
        return true;
    }
    if within(module, "sql::relation::cost") && within(dependency, "storage::Store") {
        return true;
    }
    if physical_contracts::forbidden(module, dependency) {
        return true;
    }
    if encoding::forbidden(module, dependency) {
        return true;
    }
    if under_any(module, &["model", "formula"])
        && under_any(
            dependency,
            &["context", "catalog", "arena", "storage", "explorer", "sql"],
        )
        || within(module, "sets")
            && under_any(
                dependency,
                &[
                    "context",
                    "catalog",
                    "dimensions",
                    "semantics",
                    "explorer",
                    "sql",
                ],
            )
        || under_any(module, &["semantic_plan::types", "semantics"])
            && under_any(
                dependency,
                &[
                    "context",
                    "catalog",
                    "dimensions",
                    "explorer",
                    "module_graph",
                    "read_model",
                    "sql",
                ],
            )
    {
        return true;
    }
    if logical(module) {
        // Inverse declarations and image projections may use invertibility proofs.
        return under_any(dependency, &["sql", "recoverability", "statistics"])
            || (under_any(
                module,
                &[
                    "semantic_plan::subject",
                    "semantic_plan::evaluation::case",
                    "semantic_plan::evaluation::premises",
                    "semantic_plan::evaluation::application",
                    "scalar",
                ],
            ) && under_any(dependency, &["invertibility", "storage::bindings"]));
    }
    if catalog(module) {
        // The engine owns reusable plans. Storage only records the catalog reads.
        return within(dependency, "sql::planner")
            || (within(module, "storage") && within(dependency, "statistics"))
            || under_any(
                dependency,
                &["statistics::search", "interrupt::choice_mode"],
            );
    }
    translation(module)
        && under_any(
            dependency,
            &[
                "sql::planner::search",
                "recoverability::application_paths",
                "storage::Store::recipe_alternatives",
                "sql::planner::Store::recipe_alternatives",
                "sql::planner::context::Attempt::choose_component_recipe",
                "sql::planner::Attempt::choose_component_recipe",
                "sql::planner::context::Attempt::choose_recipe",
                "sql::planner::Attempt::choose_recipe",
                "sql::planner::context::ChoiceKey",
                "sql::planner::context::Attempt::choose",
                "sql::planner::context::Attempt::choose_for",
                "sql::planner::context::Alternatives",
                "sql::planner::recoveries::QueryRecoveries",
                "sql::planner::QueryRecoveries",
                "sql::planner::materializations::suppliers",
                "sql::planner::materializations::covers",
                "sql::planner::materializations::decide",
                "sql::planner::materializations::decide_all",
                "sql::planner::materializations::Decision::source",
                "interrupt::choice_mode",
                "statistics::search",
            ],
        )
}

#[derive(Default)]
struct Layers {
    application_file: Option<PathBuf>,
    module: String,
    aliases: Aliases,
    violations: BTreeSet<String>,
}

impl Layers {
    fn check(&mut self, path: &[String]) {
        let target = resolve(&self.module, path, &self.aliases);
        let denied = if self.application_file.is_some() {
            within(&target, "cli")
        } else {
            forbidden(&self.module, &target)
        };
        if denied {
            self.violations
                .insert(format!("{} -> {target}", self.module));
        }
    }

    fn bind<'a>(&mut self, items: impl Iterator<Item = &'a syn::Item>) {
        let mut uses = vec![];
        for item in items {
            if let syn::Item::Use(u) = item {
                if production(&u.attrs) {
                    imports(&u.tree, vec![], &mut uses);
                }
            }
        }
        // Rust allows forward references and renamed imports of other aliases.
        for _ in 0..=uses.len() {
            let mut changed = false;
            for (path, alias) in &uses {
                let target = resolve(&self.module, path, &self.aliases);
                if let Some(alias) = alias {
                    let name = format!("{}::{}", self.module, alias.trim_start_matches("r#"));
                    if self.aliases.get(&name) != Some(&target) {
                        self.aliases.insert(name, target);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for (path, alias) in uses {
            self.check(&path);
            if alias.is_none() {
                let module = resolve(&self.module, &path, &self.aliases);
                for variant in physical_contracts::variants(&module) {
                    self.aliases
                        .entry(format!("{}::{variant}", self.module))
                        .or_insert_with(|| format!("{module}::{variant}"));
                }
                let visible = self
                    .aliases
                    .iter()
                    .filter_map(|(name, target)| {
                        let (owner, item) = name.rsplit_once("::")?;
                        (owner == module)
                            .then(|| (format!("{}::{item}", self.module), target.clone()))
                    })
                    .collect::<Vec<_>>();
                for (name, target) in visible {
                    self.aliases.entry(name).or_insert(target);
                }
            }
        }
    }

    fn items(&mut self, items: &[syn::Item]) {
        // A child using super::* can refer to a sibling module without a qualifier.
        for item in items {
            if let syn::Item::Mod(m) = item {
                if production(&m.attrs) {
                    let name = format!("{}::{}", self.module, m.ident);
                    self.aliases.insert(name.clone(), name);
                }
            }
        }
        self.bind(items.iter());
        for item in items {
            self.visit_item(item);
        }
    }

    fn load(&mut self) {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join(self.module.replace("::", "/"));
        let mut file = base.with_extension("rs");
        if !file.exists() {
            file = base.join("mod.rs");
        }
        self.load_file(&file);
    }

    fn load_file(&mut self, file: &Path) {
        let source = fs::read_to_string(file)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", file.display()));
        let parsed = syn::parse_file(&source).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        self.items(&parsed.items);
    }
}

impl<'ast> Visit<'ast> for Layers {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        let attrs = match item {
            syn::Item::Mod(v) => &v.attrs,
            syn::Item::Fn(v) => &v.attrs,
            syn::Item::Use(v) => &v.attrs,
            syn::Item::Impl(v) => &v.attrs,
            syn::Item::Const(v) => &v.attrs,
            syn::Item::Static(v) => &v.attrs,
            syn::Item::Struct(v) => &v.attrs,
            syn::Item::Enum(v) => &v.attrs,
            syn::Item::Trait(v) => &v.attrs,
            syn::Item::Type(v) => &v.attrs,
            _ => {
                visit::visit_item(self, item);
                return;
            }
        };
        if production(attrs) {
            visit::visit_item(self, item);
        }
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if production(&item.attrs) {
            visit::visit_impl_item_fn(self, item);
        }
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        let parent = self.module.len();
        self.module.push_str(&format!("::{}", item.ident));
        if let Some((_, items)) = &item.content {
            self.items(items);
        } else if let Some(file) = &self.application_file {
            self.application_module(application::child(file, item));
        } else {
            self.load();
        }
        self.module.truncate(parent);
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        if !block
            .stmts
            .iter()
            .any(|stmt| matches!(stmt, syn::Stmt::Item(syn::Item::Use(_))))
        {
            visit::visit_block(self, block);
            return;
        }
        let original = self.aliases.clone();
        self.bind(block.stmts.iter().filter_map(|s| match s {
            syn::Stmt::Item(item) => Some(item),
            _ => None,
        }));
        visit::visit_block(self, block);
        self.aliases = original;
    }

    // A unit variant in a match arm can be parsed as a bare identifier.
    fn visit_pat_ident(&mut self, pattern: &'ast syn::PatIdent) {
        let local = format!("{}::{}", self.module, pattern.ident);
        if self
            .aliases
            .get(&local)
            .is_some_and(|path| physical_contracts::contract_variant(path))
        {
            self.check(&[pattern.ident.to_string()]);
        }
        visit::visit_pat_ident(self, pattern);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.check(
            &path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>(),
        );
        visit::visit_path(self, path);
    }

    fn visit_expr_path(&mut self, expr: &'ast syn::ExprPath) {
        // In <Alias<'_>>::method the receiver and the method are separate
        // paths. Rejoin them for inherent calls, preserving import resolution.
        if let Some(qself) = &expr.qself {
            if let syn::Type::Path(ty) = &*qself.ty {
                if qself.position == 0 && ty.qself.is_none() {
                    let path = ty
                        .path
                        .segments
                        .iter()
                        .chain(&expr.path.segments)
                        .map(|s| s.ident.to_string())
                        .collect::<Vec<_>>();
                    self.check(&path);
                }
            }
        }
        visit::visit_expr_path(self, expr);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let method = call.method.to_string();
        let method = method.trim_start_matches("r#");
        // Scalar CASE construction is unrelated to choosing physical suppliers.
        let case = matches!(
            self.module.as_str(),
            "sql::planner::layout" | "sql::planner::values"
        ) && matches!(&*call.receiver, syn::Expr::Path(p) if p.path.is_ident("self"))
            && call.args.len() == 3;
        if (catalog(&self.module) || translation(&self.module))
            && (matches!(
                method,
                "choose_recipe"
                    | "choose_component_recipe"
                    | "choose_for"
                    | "decide_all"
                    | "supplier"
                    | "search"
            ) || (method == "choose" && !case)
                || (translation(&self.module)
                    && (matches!(method, "selected_recovery" | "recipe_alternatives")
                        || (method == "source" && call.args.len() == 2))))
        {
            self.violations
                .insert(format!("{} -> .{method}()", self.module));
        }
        visit::visit_expr_method_call(self, call);
    }
}

// Negative examples exercise the same visitors and rules as the production scan.
fn violations(module: &str, source: &str) -> BTreeSet<String> {
    let mut layers = Layers {
        module: module.into(),
        ..Default::default()
    };
    layers.items(&syn::parse_file(source).unwrap().items);
    layers.violations
}

#[test]
fn layer_check_handles_grouping_aliases_relative_imports_and_test_scopes() {
    let found = violations(
        "model",
        r#"use crate as root; use root::{context as ctx, sql::{self, Query}}; use super::explorer; fn f() { ctx::run(); } #[cfg(test)] mod tests { use crate::catalog; } const S:&str="crate::arena";"#,
    );
    assert_eq!(
        found,
        ["context", "context::run", "explorer", "sql", "sql::Query"]
            .map(|path| format!("model -> {path}"))
            .into()
    );
}

#[test]
fn snapshot_reads_cannot_enter_a_builder_session() {
    for (module, source) in [
        ("read_model::accesses", "fn read(_: &crate::Engine) {}"),
        ("dimension_display", "use crate::context::CoreContext;"),
        ("storage::name_reader", "use crate::module_graph::Graph;"),
        ("storage::cells", "fn fetch() { crate::context::with(|c| c.store.fetch()); }"),
        ("semantic_plan::evaluation::name_cycles", "fn epoch() { crate::context::current(); }"),
        ("sql::planner::rows", "fn eval() { crate::module_graph::cell_evaluator(); }"),
        ("sql::data_tests", "use crate::storage::CURRENT_CELLS;"),
        ("refresh::plan", "use crate::context as session;"),
    ] {
        assert!(!violations(module, source).is_empty(), "{module}: {source}");
    }
}

#[test]
fn semantic_proofs_cannot_call_the_physical_solver_or_sql() {
    for source in [
        "use crate::recoverability::Term as Logical;",
        "fn f() { super::super::super::sql::scalar::validate_public_cast(); }",
        "fn f(_: Option<crate::sql::scalar::PhysicalType>) {}",
        "mod inner { fn f() { crate::recoverability::term(); } }",
        "use crate::statistics::StatisticsSnapshot;",
        "use crate::storage::bindings::infer_row_key;",
    ] {
        assert!(
            !violations("semantic_plan::evaluation::case", source).is_empty(),
            "{source}"
        );
    }
}

#[test]
fn catalog_and_translation_cannot_select_an_alternative() {
    for (module, source) in [
        (
            "storage::bindings::lag",
            "use crate::sql::planner::search::excluded_lag as report;",
        ),
        (
            "storage::cells::names",
            "fn fetch() { query.choose(store, target, candidates); }",
        ),
        (
            "storage::bindings",
            "fn pick() { attempt.choose_recipe(binding, want, site, options); }",
        ),
        (
            "sql::planner::apply",
            "fn lower() { self.attempt.choose_recipe(binding, want, site, options); }",
        ),
        (
            "sql::planner::values",
            "use super::context::Attempt as A; fn lower() { A::choose_recipe(a, b, w, s, opts); }",
        ),
        (
            "sql::planner::reads",
            "fn lower() { use super::Attempt as A; <A<'_>>::choose_recipe(a, b, w, s, opts); }",
        ),
        (
            "sql::planner::rows",
            "use super::context as ctx; fn lower() { ctx::Attempt::choose_component_recipe(a, choice); }",
        ),
        (
            "sql::planner::values",
            "fn lower() { self.attempt.choose_component_recipe(choice); }",
        ),
        (
            "sql::planner::values",
            "fn lower() { self.attempt.store().recipe_alternatives(&choice); }",
        ),
        (
            "sql::planner::apply",
            "use crate::storage::Store as S; fn lower() { <S>::recipe_alternatives(db, &choice); }",
        ),
        (
            "sql::planner::apply",
            "use crate::recoverability as rules; fn lower() { rules::application_paths(expr); }",
        ),
        (
            "sql::planner::conditions::walk",
            "use crate::recoverability::{application_paths as paths, Recipe};",
        ),
        (
            "sql::planner::apply",
            "fn lower() { super::search::active(); }",
        ),
        (
            "sql::planner::stages",
            "fn lower() { self.trial.choose(key, choices); }",
        ),
        (
            "sql::planner::reads",
            "fn lower() { crate::sql::planner::materializations::decide_all(); }",
        ),
        (
            "sql::planner::conditions::walk",
            "use super::super::context::ChoiceKey;",
        ),
        (
            "sql::planner::conditions::walk",
            "use super::super::context::Attempt as A; fn f(){ A::choose(a, key); }",
        ),
        (
            "sql::planner::conditions::walk",
            "fn step() { super::super::materializations::suppliers::supplier(); }",
        ),
        (
            "sql::planner::layout",
            "fn lower() { record.decision.source(recovery, field); }",
        ),
    ] {
        assert!(!violations(module, source).is_empty(), "{module}: {source}");
    }
}

#[test]
fn aliases_follow_module_and_block_scope_even_when_the_import_itself_is_legal() {
    let found = violations(
        "sql::planner::lookups",
        r#"
        use root::sql::planner::{self as owner, materializations as m};
        use crate as root;
        mod nested {
            use super::*;
            fn choose() { super::owner::search::choose_for(); m::covers::Problem::search(); }
        }
        fn first() { use super::context as m; m::Attempt::new(); }
        fn second() { use m::Decision as D; D::source(record, field); }
    "#,
    );
    assert_eq!(found, [
        "sql::planner::lookups::nested -> sql::planner::search::choose_for",
        "sql::planner::lookups::nested -> sql::planner::materializations::covers::Problem::search",
        "sql::planner::lookups -> sql::planner::materializations::Decision::source",
    ].map(str::to_owned).into());
}

#[test]
fn adapters_keep_their_own_dependencies() {
    for (module, source) in [
        (
            "cell_evaluation::contracts",
            "use crate::storage::bindings::infer_row_key;",
        ),
        (
            "semantic_plan::evaluation::inverse",
            "use crate::invertibility::metric_leaves;",
        ),
        (
            "semantic_plan::evaluation::case",
            "use crate::semantic_plan::subject::Term;",
        ),
        (
            "module_graph::bindings",
            "use crate::recoverability::Recipe;",
        ),
        ("sql::planner::reuse", "use super::search::deadline;"),
        (
            "sql::planner::materializations::realization",
            "fn pick() { self.store().recipe_alternatives(&choice); self.choose_recipe(b, opts); }",
        ),
        (
            "module_graph::bindings",
            "use crate::storage::Store as S; fn prove() { S::recipe_alternatives(db, &choice); db.recipe_alternatives(&choice); }",
        ),
        (
            "sql::planner::values",
            "fn lower() { tuple.component(role); planner.decode_component(choice, rows); }",
        ),
        (
            "sql::planner::recoveries::continuation",
            "use crate::recoverability as rules; fn derive() { rules::application_paths(expr); }",
        ),
        (
            "sql::planner::apply",
            "fn lower() { self.identity_recipe(key); self.stored_continuation(expr); self.value_read(field); }",
        ),
        (
            "sql::planner::realization",
            "use super::context::ChoiceKey;",
        ),
        (
            "sql::planner::conditions::walk",
            "use super::super::context::Attempt;",
        ),
        (
            "sql::planner::values",
            "fn f() { self.choose(arms, fallback, layout); self.value_read(key); }",
        ),
        (
            "sql::planner::layout",
            "#[test] fn fixture() { super::search::plan(); }",
        ),
    ] {
        assert_eq!(
            violations(module, source),
            BTreeSet::new(),
            "{module}: {source}"
        );
    }
}

#[test]
fn lower_layers_do_not_import_request_routers_or_ui() {
    let mut violations = BTreeSet::new();
    for root in [
        "canonical",
        "contract_fingerprint",
        "read_model",
        "dimension_display",
        "refresh::plan",
        "sql::data_tests",
        "sql::refresh_impact",
        "data_tests",
        "model",
        "formula",
        "sets",
        "semantics",
        "scalar",
        "operations",
        "dimensions",
        "semantic_plan",
        "cell_evaluation",
        "storage",
        "module_graph::bindings",
        "module_graph::automatic",
        "module_graph::derivation",
        "recoverability",
        "sql::planner",
        "sql::relation::cost",
    ] {
        let mut layers = Layers {
            module: root.into(),
            ..Default::default()
        };
        layers.load();
        violations.extend(layers.violations);
    }
    assert!(
        violations.is_empty(),
        "Forbidden production dependencies: {violations:#?}"
    );
}
