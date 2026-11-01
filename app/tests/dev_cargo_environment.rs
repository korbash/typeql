#[path = "../../tools/typeql-dev/src/command.rs"]
mod command;
use std::{fs, process::Command};

#[test]
fn nested_cargo_does_not_rebuild_when_launcher_manifest_metadata_changes() {
    let root = std::env::temp_dir().join(format!("typeql-cargo-env-{}", uuid::Uuid::new_v4()));
    let project = root.join("fixture");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(
        project.join("Cargo.toml"),
        "[package]\nname='cargo-env-fixture'\nversion='0.0.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(project.join("src/lib.rs"), "pub fn fixture() {}\n").unwrap();
    fs::write(
        project.join("build.rs"),
        r#"
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_MANIFEST_DIR");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_NAME");
    println!("cargo:rerun-if-env-changed=OUT_DIR");
    let path = std::env::var("TYPEQL_TEST_BUILD_COUNTER").unwrap();
    let mut count = std::fs::read_to_string(&path).unwrap_or_default();
    count.push('x');
    std::fs::write(path, count).unwrap();
}
"#,
    )
    .unwrap();
    let counter = root.join("builds");
    for inherited in ["/launcher/one", "/launcher/two"] {
        command::run(
            Command::new("cargo")
                .current_dir(&project)
                .args(["check", "--offline"])
                .arg("--target-dir")
                .arg(root.join("target"))
                .env_remove("CARGO_BUILD_TARGET")
                .env_remove("CARGO_TARGET_DIR")
                .env("CARGO_MANIFEST_DIR", inherited)
                .env("CARGO_PKG_NAME", inherited)
                .env("OUT_DIR", inherited)
                .env("TYPEQL_TEST_BUILD_COUNTER", &counter),
        )
        .unwrap();
    }
    assert_eq!(
        fs::read_to_string(counter).unwrap(),
        "x",
        "unchanged inputs must keep their compiled units across launcher invocations"
    );
    fs::remove_dir_all(root).unwrap();
}
