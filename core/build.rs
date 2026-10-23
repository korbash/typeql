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
}
