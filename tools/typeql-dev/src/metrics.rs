//! Reproducible source metrics; no compilation or model execution.
use crate::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use syn::{
    spanned::Spanned,
    visit::{self, Visit},
    Attribute, Item, Meta,
};

const HELP: &str = "usage: typeql-dev metrics [--root PATH]\n\n\
Print four stable key=value integers: production_rust_loc, test_rust_loc,\n\
lua_typeql_loc, ignored_or_skipped_tests. Default root: this SDK checkout.\n\
The root is read-only; metrics never builds or runs the measured source.\n\n\
LOC means physical lines (including blank/comment lines; final unterminated\n\
line counts once). Walk all .rs files and lua/typeql/**/*.lua. No symlinks.\n\
Exclude directories .git, .jj, .typeql, target, vendor, generated, node_modules, dist;\n\
exclude filenames containing .generated. or ending _generated.rs/_generated.lua.\n\
Rust files under a tests directory are entirely tests. Also count complete\n\
items marked #[test] or cfg that cannot hold without test (including their\n\
attributes and nested contents) as tests. Follow external mod declarations\n\
(including literal #[path]) from test-only modules recursively. Production imports of a shared module keep its non-test lines production.\n\
Everything else is production; blank/comments outside item spans stay with their file.\n\
A physical line shared by production and test items counts as test once.\n\
Unknown cfg predicates may hold; cfg_attr and macros are not expanded.\n\
External module classification assumes ordinary Rust module paths; custom\n\
Cargo test targets outside tests/ are not inferred from manifests.\n\
Rust must parse with syn; parse/read errors fail rather than undercount.\n\
Skip total = parsed Rust #[ignore] attributes (including reasons), plus\n\
static bare it.skip calls in all repository .lua files. Lua strings/comments\n\
are ignored; whitespace and parenthesized/string/table calls are accepted.\n\
No Lua execution: aliases, computed accesses, dynamic skip logic, runtime\n\
loop counts, cfg_attr-generated ignores and macro bodies are not counted.\n\
These are source inventory metrics, not executable coverage or runtime counts.";

pub fn run(default_root: &Path, args: &[String]) -> Result<()> {
    if args == ["--help"] || args == ["-h"] {
        println!("{HELP}");
        return Ok(());
    }
    let root = match args {
        [] => default_root,
        [flag, root] if flag == "--root" => Path::new(root),
        _ => return Err("usage: typeql-dev metrics [--root PATH] (see --help)".into()),
    };
    let m = measure(root)?;
    println!(
        "production_rust_loc={}\ntest_rust_loc={}\nlua_typeql_loc={}\nignored_or_skipped_tests={}",
        m.production, m.tests, m.lua, m.skips
    );
    Ok(())
}

#[derive(Debug, Default, PartialEq)]
struct Metrics {
    production: usize,
    tests: usize,
    lua: usize,
    skips: usize,
}
fn excluded(path: &Path) -> bool {
    path.components().any(|p| {
        matches!(
            p.as_os_str().to_str(),
            Some(
                ".git"
                    | ".jj"
                    | ".typeql"
                    | "target"
                    | "vendor"
                    | "generated"
                    | "node_modules"
                    | "dist"
            )
        )
    }) || path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        n.contains(".generated.") || n.ends_with("_generated.rs") || n.ends_with("_generated.lua")
    })
}
fn files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if excluded(path.strip_prefix(root)?) {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            files(root, &path, out)?;
        } else if kind.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

// Three-valued evaluation with test=false: unknown predicates may be true.
fn without_test(meta: &Meta) -> Option<bool> {
    match meta {
        Meta::Path(p) if p.is_ident("test") => Some(false),
        Meta::List(list) => {
            let children = list
                .parse_args_with(
                    syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated,
                )
                .ok()?;
            let values: Vec<_> = children.iter().map(without_test).collect();
            if list.path.is_ident("not") && values.len() == 1 {
                return values[0].map(|v| !v);
            }
            if list.path.is_ident("all") {
                if values.contains(&Some(false)) {
                    Some(false)
                } else if values.iter().all(|v| *v == Some(true)) {
                    Some(true)
                } else {
                    None
                }
            } else if list.path.is_ident("any") {
                if values.contains(&Some(true)) {
                    Some(true)
                } else if values.iter().all(|v| *v == Some(false)) {
                    Some(false)
                } else {
                    None
                }
            } else {
                None
            }
        }
        _ => None,
    }
}
fn test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("test")
            || (a.path().is_ident("cfg")
                && a.parse_args::<Meta>()
                    .ok()
                    .is_some_and(|m| without_test(&m) == Some(false)))
    })
}
fn attrs(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(i) => &i.attrs,
        Item::Enum(i) => &i.attrs,
        Item::ExternCrate(i) => &i.attrs,
        Item::Fn(i) => &i.attrs,
        Item::ForeignMod(i) => &i.attrs,
        Item::Impl(i) => &i.attrs,
        Item::Macro(i) => &i.attrs,
        Item::Mod(i) => &i.attrs,
        Item::Static(i) => &i.attrs,
        Item::Struct(i) => &i.attrs,
        Item::Trait(i) => &i.attrs,
        Item::TraitAlias(i) => &i.attrs,
        Item::Type(i) => &i.attrs,
        Item::Union(i) => &i.attrs,
        Item::Use(i) => &i.attrs,
        _ => &[],
    }
}
struct RustFile {
    lines: usize,
    test_lines: BTreeSet<usize>,
    modules: Vec<(PathBuf, bool)>,
    ignores: usize,
    all_test: bool,
}
struct Classifier {
    file: RustFile,
    module_dir: PathBuf,
    source_dir: PathBuf,
    in_test: bool,
}
impl Classifier {
    fn mark(&mut self, span: proc_macro2::Span) {
        self.file
            .test_lines
            .extend(span.start().line..=span.end().line);
    }
}
impl<'ast> Visit<'ast> for Classifier {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        if attr.path().is_ident("ignore") {
            self.file.ignores += 1;
        }
        visit::visit_attribute(self, attr);
    }
    fn visit_item(&mut self, item: &'ast Item) {
        let previous = self.in_test;
        self.in_test |= test_only(attrs(item));
        if self.in_test {
            self.mark(item.span());
        }
        visit::visit_item(self, item);
        self.in_test = previous;
    }
    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        let attrs = match item {
            syn::ImplItem::Const(i) => &i.attrs,
            syn::ImplItem::Fn(i) => &i.attrs,
            syn::ImplItem::Type(i) => &i.attrs,
            syn::ImplItem::Macro(i) => &i.attrs,
            _ => return,
        };
        if test_only(attrs) {
            self.mark(item.span());
        }
        visit::visit_impl_item(self, item);
    }
    fn visit_trait_item(&mut self, item: &'ast syn::TraitItem) {
        let attrs = match item {
            syn::TraitItem::Const(i) => &i.attrs,
            syn::TraitItem::Fn(i) => &i.attrs,
            syn::TraitItem::Type(i) => &i.attrs,
            syn::TraitItem::Macro(i) => &i.attrs,
            _ => return,
        };
        if test_only(attrs) {
            self.mark(item.span());
        }
        visit::visit_trait_item(self, item);
    }
    fn visit_foreign_item(&mut self, item: &'ast syn::ForeignItem) {
        let attrs = match item {
            syn::ForeignItem::Fn(i) => &i.attrs,
            syn::ForeignItem::Static(i) => &i.attrs,
            syn::ForeignItem::Type(i) => &i.attrs,
            syn::ForeignItem::Macro(i) => &i.attrs,
            _ => return,
        };
        if test_only(attrs) {
            self.mark(item.span());
        }
        visit::visit_foreign_item(self, item);
    }
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if item.content.is_some() {
            let previous = self.module_dir.clone();
            let previous_source = self.source_dir.clone();
            self.module_dir.push(item.ident.to_string());
            self.source_dir = self.module_dir.clone();
            visit::visit_item_mod(self, item);
            self.module_dir = previous;
            self.source_dir = previous_source;
        } else {
            let explicit = item.attrs.iter().find_map(|a| {
                if !a.path().is_ident("path") {
                    return None;
                }
                if let Meta::NameValue(v) = &a.meta {
                    if let syn::Expr::Lit(l) = &v.value {
                        if let syn::Lit::Str(s) = &l.lit {
                            return Some(self.source_dir.join(s.value()));
                        }
                    }
                }
                None
            });
            let name = item.ident.to_string();
            let paths = explicit.map(|p| vec![p]).unwrap_or_else(|| {
                vec![
                    self.module_dir.join(format!("{name}.rs")),
                    self.module_dir.join(name).join("mod.rs"),
                ]
            });
            for path in paths {
                self.file.modules.push((path, self.in_test));
            }
            visit::visit_item_mod(self, item);
        }
    }
}
fn rust_file(path: &Path, text: &str) -> Result<RustFile> {
    let ast = syn::parse_file(text).map_err(|e| format!("{}: {e}", path.display()))?;
    let parent = path.parent().unwrap();
    let stem = path.file_stem().unwrap().to_string_lossy();
    let module_dir = if matches!(stem.as_ref(), "lib" | "main" | "mod") {
        parent.to_owned()
    } else {
        parent.join(stem.as_ref())
    };
    let all_test = test_only(&ast.attrs);
    let mut visitor = Classifier {
        file: RustFile {
            lines: text.lines().count(),
            test_lines: BTreeSet::new(),
            modules: vec![],
            ignores: 0,
            all_test,
        },
        module_dir,
        source_dir: parent.to_owned(),
        in_test: all_test,
    };
    visitor.visit_file(&ast);
    Ok(visitor.file)
}
fn measure(root: &Path) -> Result<Metrics> {
    let root = root.canonicalize()?;
    let mut paths = vec![];
    files(&root, &root, &mut paths)?;
    paths.sort();
    let mut rust = BTreeMap::new();
    let mut m = Metrics::default();
    for path in paths {
        match path.extension().and_then(|s| s.to_str()) {
            Some("rs") => {
                rust.insert(path.clone(), rust_file(&path, &fs::read_to_string(&path)?)?);
            }
            Some("lua") => {
                let text = fs::read_to_string(&path)?;
                if path.starts_with(root.join("lua/typeql")) {
                    m.lua += text.lines().count();
                }
                m.skips += lua_skips(&text);
            }
            _ => {}
        }
    }
    let forced_test_files: BTreeSet<_> = rust
        .iter()
        .filter(|(p, f)| {
            f.all_test
                || p.strip_prefix(&root)
                    .unwrap()
                    .components()
                    .any(|c| c.as_os_str() == "tests")
        })
        .map(|(p, _)| p.clone())
        .collect();
    let mut test_files = forced_test_files.clone();
    loop {
        let mut added = vec![];
        for (path, file) in &rust {
            for (child, marked) in &file.modules {
                let Ok(child) = child.canonicalize() else {
                    continue;
                };
                if (*marked || test_files.contains(path))
                    && rust.contains_key(&child)
                    && !test_files.contains(&child)
                {
                    added.push(child.clone());
                }
            }
        }
        if added.is_empty() {
            break;
        }
        test_files.extend(added);
    }
    // A helper imported by ordinary production code is not test-only, even if
    // another test-only module imports it as well. Propagate that context too.
    let mut production: BTreeSet<_> = rust
        .keys()
        .filter(|p| !test_files.contains(*p))
        .cloned()
        .collect();
    loop {
        let mut added = vec![];
        for path in &production {
            for (child, marked) in &rust[path].modules {
                let Ok(child) = child.canonicalize() else {
                    continue;
                };
                if !marked
                    && rust.contains_key(&child)
                    && !forced_test_files.contains(&child)
                    && !production.contains(&child)
                {
                    added.push(child);
                }
            }
        }
        if added.is_empty() {
            break;
        }
        production.extend(added);
    }
    test_files.retain(|p| !production.contains(p));
    for (path, file) in rust {
        let tests = if test_files.contains(&path) {
            file.lines
        } else {
            file.test_lines
                .iter()
                .filter(|&&line| line > 0 && line <= file.lines)
                .count()
        };
        m.tests += tests;
        m.production += file.lines - tests;
        m.skips += file.ignores;
    }
    Ok(m)
}

// Keep strings as opaque tokens so `it.skip 'name'` is still a static call.
fn lua_skips(text: &str) -> usize {
    let b = text.as_bytes();
    let mut tokens = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let comment = b[i..].starts_with(b"--");
        if comment {
            i += 2;
        }
        let start = i;
        if b.get(i) == Some(&b'[') {
            let mut j = i + 1;
            while b.get(j) == Some(&b'=') {
                j += 1;
            }
            if b.get(j) == Some(&b'[') {
                let close = format!("]{}]", "=".repeat(j - i - 1));
                i = text[j + 1..]
                    .find(&close)
                    .map_or(b.len(), |n| j + 1 + n + close.len());
                if !comment {
                    tokens.push("string".to_owned());
                }
                continue;
            }
        }
        if comment {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if matches!(b[i], b'\'' | b'"') {
            let quote = b[i];
            i += 1;
            while i < b.len() {
                if b[i] == b'\\' {
                    i = (i + 2).min(b.len());
                } else if b[i] == quote {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            tokens.push("string".to_owned());
        } else if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            tokens.push(text[start..i].to_owned());
        } else {
            // Lua identifiers are ASCII; consume other bytes without slicing UTF-8.
            tokens.push(char::from(b[i]).to_string());
            i += 1;
        }
    }
    tokens
        .windows(4)
        .enumerate()
        .filter(|(i, t)| {
            t[0] == "it"
                && t[1] == "."
                && t[2] == "skip"
                && matches!(t[3].as_str(), "(" | "{" | "string")
                && (*i == 0 || !matches!(tokens[*i - 1].as_str(), "." | ":" | "function"))
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_lines_and_inline_test_items() {
        let source = "// production\nfn p() {}\n\n#[cfg(test)]\nmod checks {\n // test comment\n #[test]\n #[ignore = \"reason\"]\n fn t() { let _ = r#\"#[ignore]\"#; }\n}\nfn q() {}";
        let f = rust_file(Path::new("src/lib.rs"), source).unwrap();
        assert_eq!(f.lines, 11);
        assert_eq!(f.test_lines, (4..=10).collect());
        assert_eq!(f.ignores, 1);
        let f = rust_file(
            Path::new("src/lib.rs"),
            "#[test]\nfn t() {}\nimpl A {\n #[cfg(test)]\n fn helper() {}\n}\n",
        )
        .unwrap();
        assert_eq!(f.test_lines, [1, 2, 4, 5].into());
    }
    #[test]
    fn cfg_requires_test_rather_than_mentioning_it() {
        for (cfg, expected) in [
            ("test", true),
            ("all(unix, test)", true),
            ("any(unix, test)", false),
            ("not(test)", false),
            ("not(not(test))", true),
        ] {
            let f = rust_file(
                Path::new("src/lib.rs"),
                &format!("#[cfg({cfg})]\nfn f() {{}}\n"),
            )
            .unwrap();
            assert_eq!(!f.test_lines.is_empty(), expected, "{cfg}");
        }
    }
    #[test]
    fn static_lua_calls_ignore_comments_strings_and_member_access() {
        let source = r###"
            it.skip('one', function() end); it . skip -- comment
            ('two', function() end)
            it.skip 'three'; it.skip [[four]]; it.skip { 'five' }
            -- it.skip('no')
            --[==[ it.skip('no') ]==]
            local a = "it.skip('no')"; local b = [=[ it.skip('no') ]=]
            other.it.skip('no'); it.skipped('no'); it['skip']('no')
            function it.skip() end; it.skip = function() end
        "###;
        assert_eq!(lua_skips(source), 5);
    }
    #[test]
    fn tree_classifies_external_modules_integration_tests_and_exclusions() {
        // Real filesystem traversal is part of the contract, not a mocked list.
        let root = std::env::temp_dir().join(format!("tqm-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        for (path, text) in [
            ("src/lib.rs", "#[cfg(test)]\nmod checks;\nmod production;\n"),
            (
                "src/checks.rs",
                "mod support;\n#[test]\n#[ignore]\nfn test() {}\n",
            ),
            ("src/checks/support.rs", "// helper\nfn support() {}\n"),
            ("src/production.rs", "fn production() {}\n"),
            (
                "tests/integration.rs",
                "// integration\n#[test]\nfn test() {}\n",
            ),
            ("src/target/no.rs", "invalid excluded rust"),
            ("src/nested/vendor/no.rs", "invalid excluded rust"),
            ("src/nested/generated/no.rs", "invalid excluded rust"),
            ("src/nested/.typeql/no.rs", "invalid excluded rust"),
            ("vendor/no.rs", "invalid excluded rust"),
            ("generated/no.rs", "invalid excluded rust"),
            ("src/no.generated.rs", "invalid excluded rust"),
            ("src/no_generated.rs", "invalid excluded rust"),
            ("lua/typeql/api.lua", "-- api\nreturn {}\n"),
            ("lua/typeql/generated/no.lua", "it.skip('excluded')"),
            ("spec/test.lua", "it.skip('one'); -- it.skip('no')\n"),
        ] {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        assert_eq!(
            measure(&root).unwrap(),
            Metrics {
                production: 2,
                tests: 11,
                lua: 2,
                skips: 2
            }
        );
        // Shared helper stays production, including a normalized literal path.
        fs::write(root.join("src/lib.rs"), "#[cfg(test)]\nmod checks;\nmod production;\n#[path = \"checks/../checks/shared.rs\"]\nmod shared;\n").unwrap();
        fs::write(
            root.join("src/checks.rs"),
            "mod support;\n#[test]\n#[ignore]\nfn test() {}\nmod shared;\n",
        )
        .unwrap();
        fs::write(root.join("src/checks/shared.rs"), "fn shared() {}\n").unwrap();
        assert_eq!(
            measure(&root).unwrap(),
            Metrics {
                production: 5,
                tests: 12,
                lua: 2,
                skips: 2
            }
        );
    }
    #[test]
    fn explicit_paths_file_cfg_and_parse_errors() {
        let f = rust_file(
            Path::new("src/lib.rs"),
            "#[cfg(test)]\n#[path = \"odd.rs\"]\nmod checks;\n",
        )
        .unwrap();
        assert_eq!(f.modules, [(PathBuf::from("src/odd.rs"), true)]);
        assert!(
            rust_file(
                Path::new("src/helper.rs"),
                "#![cfg(test)]\nfn helper() {}\n"
            )
            .unwrap()
            .all_test
        );
        let nested = rust_file(
            Path::new("src/lib.rs"),
            "#[cfg(test)] mod outer { #[path = \"custom.rs\"] mod child; }",
        )
        .unwrap();
        assert_eq!(
            nested.modules,
            [(PathBuf::from("src/outer/custom.rs"), true)]
        );
        assert!(rust_file(Path::new("broken.rs"), "fn broken(").is_err());
    }
}
