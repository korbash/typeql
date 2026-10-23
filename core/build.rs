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
    let hash = fingerprint::fingerprint(
        sources
            .iter()
            .map(|(path, source)| (path.as_str(), source.as_str())),
    );
    println!("cargo:rustc-env=TYPEQL_SEMANTIC_HASH={hash}");
}

fn main() {
    semantic_fingerprint();
    for name in ["TYPEQL_SOURCE_REVISION", "TANGLED_COMMIT_SHA"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let revision = std::env::var("TYPEQL_SOURCE_REVISION")
        .or_else(|_| std::env::var("TANGLED_COMMIT_SHA"))
        .unwrap_or_else(|_| "unversioned".into());
    println!("cargo:rustc-env=TYPEQL_BUILD_REVISION={revision}");
}
