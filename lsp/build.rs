fn main() {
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
