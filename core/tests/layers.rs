//! Check parsed production imports, including grouped/renamed and relative paths.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use syn::visit::{self, Visit};
fn production(attrs: &[syn::Attribute]) -> bool {
    !attrs.iter().any(|a| {
        a.path().is_ident("cfg")
            && a.meta
                .require_list()
                .is_ok_and(|m| m.tokens.to_string() == "test")
    })
}
#[derive(Default)]
struct Imports(Vec<(Vec<String>, Option<String>)>);
fn imports(tree: &syn::UseTree, mut prefix: Vec<String>, output: &mut Imports) {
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
            output.0.push((prefix, Some(n.ident.to_string())));
        }
        syn::UseTree::Rename(n) => {
            prefix.push(n.ident.to_string());
            output.0.push((prefix, Some(n.rename.to_string())));
        }
        syn::UseTree::Glob(_) => output.0.push((prefix, None)),
    }
}
impl<'ast> Visit<'ast> for Imports {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        let attrs = match item {
            syn::Item::Mod(v) => &v.attrs,
            syn::Item::Fn(v) => &v.attrs,
            syn::Item::Use(v) => &v.attrs,
            _ => {
                visit::visit_item(self, item);
                return;
            }
        };
        if production(attrs) {
            visit::visit_item(self, item);
        }
    }
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        imports(&item.tree, vec![], self);
    }
}
fn resolve(
    path: &[String],
    module: &str,
    aliases: &BTreeMap<String, Vec<String>>,
) -> Option<Vec<String>> {
    let (head, rest) = path.split_first()?;
    let mut result = match head.as_str() {
        "crate" | "super" => vec![],
        "self" => vec![module.into()],
        other => aliases.get(other)?.clone(),
    };
    result.extend_from_slice(rest);
    Some(result)
}
struct Dependencies<'a> {
    module: &'a str,
    aliases: BTreeMap<String, Vec<String>>,
    found: BTreeSet<String>,
}
impl Dependencies<'_> {
    fn path(&mut self, path: Vec<String>) {
        if let Some(name) =
            resolve(&path, self.module, &self.aliases).and_then(|p| p.first().cloned())
        {
            self.found.insert(name);
        }
    }
}
impl<'ast> Visit<'ast> for Dependencies<'_> {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        let attrs = match item {
            syn::Item::Mod(v) => &v.attrs,
            syn::Item::Fn(v) => &v.attrs,
            syn::Item::Use(v) => &v.attrs,
            _ => {
                visit::visit_item(self, item);
                return;
            }
        };
        if production(attrs) {
            visit::visit_item(self, item);
        }
    }
    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.path(path.segments.iter().map(|s| s.ident.to_string()).collect());
        visit::visit_path(self, path);
    }
}
fn dependencies(module: &str, source: &str) -> BTreeSet<String> {
    let ast = syn::parse_file(source).unwrap();
    let mut imports = Imports::default();
    imports.visit_file(&ast);
    let mut d = Dependencies {
        module,
        aliases: BTreeMap::new(),
        found: BTreeSet::new(),
    };
    for _ in 0..=imports.0.len() {
        for (path, alias) in &imports.0 {
            if let (Some(alias), Some(value)) = (alias, resolve(path, module, &d.aliases)) {
                d.aliases.insert(alias.clone(), value);
            }
        }
    }
    for (path, _) in imports.0 {
        d.path(path);
    }
    d.visit_file(&ast);
    d.found
}
#[test]
fn layer_check_handles_grouping_aliases_relative_imports_and_test_scopes() {
    let found = dependencies(
        "model",
        r#"use crate as root; use root::{context as ctx, sql::{self, Query}}; use super::explorer; fn f() { ctx::run(); } #[cfg(test)] mod tests { use crate::catalog; } const S:&str="crate::arena";"#,
    );
    assert_eq!(
        found,
        ["context", "explorer", "sql"].map(str::to_owned).into()
    );
}
#[test]
fn lower_layers_do_not_import_request_routers_or_ui() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let typed_algebra_forbidden = &[
        "context",
        "catalog",
        "dimensions",
        "explorer",
        "module_graph",
        "read_model",
        "sql",
    ][..];
    for (file, forbidden) in [
        (
            "model",
            &["context", "catalog", "arena", "storage", "explorer", "sql"][..],
        ),
        (
            "formula",
            &["context", "catalog", "arena", "storage", "explorer", "sql"][..],
        ),
        (
            "sets",
            &[
                "context",
                "catalog",
                "dimensions",
                "semantics",
                "explorer",
                "sql",
            ][..],
        ),
        ("semantic_plan/types", typed_algebra_forbidden),
        ("semantics", typed_algebra_forbidden),
    ] {
        let path = root.join(format!("{file}.rs"));
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
        let found = dependencies(file, &source);
        for dependency in forbidden {
            assert!(
                !found.contains(*dependency),
                "{file} must not depend on {dependency}"
            );
        }
    }
}
