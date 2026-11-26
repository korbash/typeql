use std::{fs, path::Path};
#[test]
fn runtime_tree_contains_only_lua_sources() {
    fn visit(path: &Path) {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                visit(&path);
            } else {
                assert_eq!(
                    path.extension().and_then(|s| s.to_str()),
                    Some("lua"),
                    "{}",
                    path.display()
                );
            }
        }
    }
    visit(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("lua"),
    );
}

#[test]
#[ignore = "requires typeql-dev package and TYPEQL_TEST_PACKAGE"]
fn generated_package_has_no_native_lua_dependency_and_valid_checksums() {
    use sha2::{Digest, Sha256};
    let root = std::path::PathBuf::from(
        std::env::var_os("TYPEQL_TEST_PACKAGE").expect("TYPEQL_TEST_PACKAGE"),
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("checksums.json")).unwrap()).unwrap();
    for (name, hash) in manifest.as_object().unwrap() {
        let path = root.join(name);
        assert!(
            path.extension()
                .is_none_or(|ext| ext != "so" && ext != "dll" && ext != "rockspec"),
            "{name}"
        );
        assert_eq!(
            format!("{:x}", Sha256::digest(fs::read(path).unwrap())),
            hash.as_str().unwrap(),
            "{name}"
        );
    }
    let binary = root.join(format!("bin/typeql{}", std::env::consts::EXE_SUFFIX));
    let checksums = std::process::Command::new(&binary)
        .arg("--sdk-checksums")
        .output()
        .unwrap();
    assert!(checksums.status.success());
    assert_eq!(
        String::from_utf8(checksums.stdout).unwrap().trim(),
        format!(
            "{:x}",
            Sha256::digest(fs::read(root.join("checksums.json")).unwrap())
        )
    );
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let mut command = if cfg!(target_os = "linux") {
            std::process::Command::new("ldd")
        } else {
            let mut c = std::process::Command::new("otool");
            c.arg("-L");
            c
        };
        let output = command.arg(binary).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!String::from_utf8_lossy(&output.stdout)
            .to_lowercase()
            .contains("liblua"));
    }
    #[cfg(windows)]
    assert!(binary.is_file());
}
