fn main() {
    use sha2::{Digest, Sha256};
    fn sources(path: &std::path::Path, hash: &mut Sha256) {
        let mut entries = std::fs::read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect::<Vec<_>>();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                sources(&path, hash);
            } else if path.extension().is_some_and(|s| s == "rs") {
                hash.update(path.to_string_lossy().replace('\\', "/"));
                hash.update(std::fs::read(path).unwrap());
            }
        }
    }
    println!("cargo:rerun-if-changed=src");
    for key in [
        "TYPEQL_EMBEDDED_SDK_REVISION",
        "TYPEQL_EMBEDDED_SDK_CHECKSUMS",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
        if let Ok(value) = std::env::var(key) {
            println!("cargo:rustc-env={key}={value}");
        }
    }
    let mut hash = Sha256::new();
    sources(std::path::Path::new("src"), &mut hash);
    println!("cargo:rustc-env=TYPEQL_APP_HASH={:x}", hash.finalize());
    println!("cargo:rerun-if-env-changed=TYPEQL_HTTP_CONTRACT");
    let source = match std::env::var("TYPEQL_HTTP_CONTRACT") {
        Ok(path) => {
            println!("cargo:rerun-if-changed={path}");
            format!("include!({path:?});")
        }
        Err(_) => String::new(),
    };
    std::fs::write(
        std::path::Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("consumer_contract.rs"),
        source,
    )
    .unwrap();
}
