//! Follow production modules, including release's nonstandard location
//! and explicit Rust path attributes. Test-only CLI parity is intentional.
use super::{Layers, Path, PathBuf};

impl Layers {
    pub(super) fn application_module(&mut self, file: PathBuf) {
        let parent = self.application_file.replace(file.clone());
        self.load_file(&file);
        self.application_file = parent;
    }
}

pub(super) fn child(file: &Path, item: &syn::ItemMod) -> PathBuf {
    let dir = file.parent().unwrap();
    if let Some(attr) = item.attrs.iter().find(|a| a.path().is_ident("path")) {
        let syn::Expr::Lit(value) = &attr.meta.require_name_value().unwrap().value else {
            panic!("expected literal module path");
        };
        let syn::Lit::Str(path) = &value.lit else {
            panic!("expected string module path");
        };
        return dir.join(path.value());
    }
    let base = if file.ends_with("mod.rs") {
        dir.to_owned()
    } else {
        file.with_extension("")
    }
    .join(item.ident.to_string());
    let source = base.with_extension("rs");
    if source.is_file() {
        source
    } else {
        base.join("mod.rs")
    }
}

#[test]
fn server_and_saved_refresh_do_not_depend_on_the_cli() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/src");
    for (module, file) in [
        ("server", "server/mod.rs"),
        ("release", "server/release.rs"),
        ("refresh", "refresh.rs"),
    ] {
        let mut layers = Layers {
            module: module.into(),
            ..Default::default()
        };
        layers.application_module(src.join(file));
        assert!(layers.violations.is_empty(), "{:#?}", layers.violations);
    }
}

#[test]
fn application_boundary_checks_paths_and_aliases_outside_tests() {
    let mut layers = Layers {
        module: "server".into(),
        application_file: Some("server/mod.rs".into()),
        ..Default::default()
    };
    let snippet = r#"
        use crate as root;
        use root::{cli::refresh as commands, refresh::saved_plan};
        fn run() { commands::run(); crate::cli::parse(); }
        #[cfg(test)] mod tests { use crate::cli::example; }
        const LABEL: &str = "crate::cli::message";
    "#;
    layers.items(&syn::parse_file(snippet).unwrap().items);
    assert_eq!(
        layers.violations,
        ["cli::refresh", "cli::refresh::run", "cli::parse"]
            .map(|path| format!("server -> {path}"))
            .into_iter()
            .collect()
    );
}
