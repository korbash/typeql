use std::{fs, process::Command};

#[test]
fn cli_generates_and_checks_lock_without_loading_a_model_or_sdk() {
    let root = std::env::temp_dir().join(format!("typeql-lock-cli-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let mut config = serde_json::json!({"library":".","entrypoint":"absent.model","sdk":{
        "source":"https://example.test/typeql", "version":"0.3.0",
        "revision":"0123456789abcdef0123456789abcdef01234567"
    }});
    fs::write(root.join("typeql.json"), config.to_string()).unwrap();
    fs::write(
        root.join("sdk.json"),
        serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "abi": serde_json::from_str::<serde_json::Value>(include_str!("../../sdk.json")).unwrap()["abi"],
            "development": true,
            "revision": config["sdk"]["revision"]
        }).to_string(),
    ).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .current_dir(&root)
            .env("TYPEQL_ROOT", &root)
            .args(args)
            .output()
            .unwrap()
    };
    assert!(!run(&["lock", "--check"]).status.success());
    assert!(!root.join("typeql.lock").exists());
    let generated = run(&["lock"]);
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let original = fs::read(root.join("typeql.lock")).unwrap();
    assert!(run(&["lock", "--check"]).status.success());
    assert!(run(&["doctor"]).status.success());
    config["sdk"]["source"] = "https://other.example.test/typeql".into();
    fs::write(root.join("typeql.json"), config.to_string()).unwrap();
    assert!(!run(&["doctor"]).status.success());
    assert!(!run(&["lock", "--check"]).status.success());
    assert_eq!(original, fs::read(root.join("typeql.lock")).unwrap());
    assert!(!run(&["lock", "--unknown"]).status.success());
    assert_eq!(original, fs::read(root.join("typeql.lock")).unwrap());
    assert!(run(&["lock"]).status.success());
    assert!(run(&["doctor"]).status.success());
    config.as_object_mut().unwrap().remove("sdk");
    fs::write(root.join("typeql.json"), config.to_string()).unwrap();
    assert!(!run(&["doctor"]).status.success());
    assert!(!run(&["lock"]).status.success());
    fs::remove_dir_all(root).unwrap();
}
