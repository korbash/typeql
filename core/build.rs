#[path = "build_fingerprint.rs"]
mod fingerprint;

fn semantic_fingerprint() {
    fn collect(path: &std::path::Path, sources: &mut Vec<(String, String)>) {
        let mut entries = std::fs::read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect::<Vec<_>>();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                collect(&path, sources);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                sources.push((
                    path.to_string_lossy().replace('\\', "/"),
                    std::fs::read_to_string(path).unwrap(),
                ));
            }
        }
    }
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=build_fingerprint.rs");
    let mut sources = Vec::new();
    collect(std::path::Path::new("src"), &mut sources);
    println!("cargo:rerun-if-changed=../protocol/src");
    collect(std::path::Path::new("../protocol/src"), &mut sources);
    for path in [
        "Cargo.toml",
        "Cargo.lock",
        "../protocol/Cargo.toml",
        "../protocol/Cargo.lock",
        "../app/Cargo.lock",
    ] {
        println!("cargo:rerun-if-changed={path}");
        sources.push((path.into(), std::fs::read_to_string(path).unwrap()));
    }
    let hash = fingerprint::fingerprint(
        sources
            .iter()
            .map(|(path, source)| (path.as_str(), source.as_str())),
    );
    println!("cargo:rustc-env=TYPEQL_SEMANTIC_HASH={hash}");
}

fn main() {
    semantic_fingerprint();
    // Persisted codecs depend on data declarations, not function bodies or
    // executable timestamps. Whitespace/comments are normalized by tokenizing.
    let mut declarations = Vec::new();
    for path in [
        "src/storage.rs",
        "src/storage/bindings.rs",
        "src/table_key.rs",
        "src/datum.rs",
        "src/refresh.rs",
        "src/storage/cells.rs",
        "src/storage/modules.rs",
        "src/storage/record.rs",
        "src/storage/name_metadata.rs",
        "../protocol/src/lua_recovery.rs",
        "../protocol/src/lua_module_policy.rs",
        "../protocol/src/refresh/address.rs",
        "src/storage/cells/codec.rs",
        "src/storage/cells/name_key.rs",
        "src/storage/cells/operation.rs",
        "src/error.rs",
        "src/scope.rs",
        "src/lua_boundary.rs",
        "src/semantic_plan/evaluation/selection.rs",
        "src/storage/source.rs",
        "src/metric_properties.rs",
        "src/storage/calls.rs",
        "src/storage/calls/outputs.rs",
        "src/semantic_plan.rs",
        "src/semantic_plan/types.rs",
        "src/semantic_plan/identity.rs",
        "src/semantic_plan/signature.rs",
        "src/semantic_plan/values.rs",
        "src/model.rs",
        "src/sets.rs",
        "src/formula.rs",
    ] {
        let Ok(source) = std::fs::read_to_string(path) else {
            continue;
        };
        let tokens: proc_macro2::TokenStream = source.parse().unwrap();
        let tokens = tokens.into_iter().collect::<Vec<_>>();
        let mut schema = proc_macro2::TokenStream::new();
        let mut at = 0;
        let mut serialized = false;
        let mut attributes = Vec::new();
        while at < tokens.len() {
            // These declarations also determine the numeric field positions
            // of a flattened expression. Their fields live in the macro input.
            if path == "src/formula.rs"
                && matches!(&tokens[at], proc_macro2::TokenTree::Ident(id) if id == "metadata" || id == "expression_kinds")
                && matches!(tokens.get(at + 1), Some(proc_macro2::TokenTree::Punct(p)) if p.as_char() == '!')
            {
                schema.extend(tokens[at..at + 3].iter().cloned());
                at += 3;
                continue;
            }
            if matches!(&tokens[at],proc_macro2::TokenTree::Punct(p) if p.as_char()=='#') {
                if let Some(proc_macro2::TokenTree::Group(group)) = tokens.get(at + 1) {
                    if group.delimiter() == proc_macro2::Delimiter::Bracket {
                        let text = group.stream().to_string();
                        serialized |= text.contains("Serialize") || text.contains("Deserialize");
                        attributes.extend([tokens[at].clone(), tokens[at + 1].clone()]);
                        at += 2;
                        continue;
                    }
                }
            }
            if matches!(&tokens[at],proc_macro2::TokenTree::Ident(id) if id=="struct"||id=="enum") {
                if serialized {
                    schema.extend(attributes.drain(..));
                }
                loop {
                    let token = tokens[at].clone();
                    let end = matches!(&token,proc_macro2::TokenTree::Group(g) if matches!(g.delimiter(),proc_macro2::Delimiter::Brace|proc_macro2::Delimiter::Parenthesis));
                    if serialized {
                        schema.extend([token]);
                    }
                    at += 1;
                    if end || at == tokens.len() {
                        break;
                    }
                }
                serialized = false;
                attributes.clear();
            } else {
                if matches!(&tokens[at],proc_macro2::TokenTree::Ident(id) if id=="fn"||id=="mod"||id=="impl"||id=="const")
                {
                    serialized = false;
                    attributes.clear();
                }
                at += 1;
            }
        }
        declarations.push((path.to_owned(), schema.to_string()));
    }
    let digest = fingerprint::fingerprint(
        declarations
            .iter()
            .map(|(path, source)| (path.as_str(), source.as_str())),
    );
    println!("cargo:rustc-env=TYPEQL_STORAGE_FORMAT_HASH={digest}");
}
