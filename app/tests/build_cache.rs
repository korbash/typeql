#[path = "../../tools/typeql-dev/src/cache.rs"]
#[allow(dead_code)]
mod cache;

// Verify the OS lock protocol against Cargo itself, not just another File lock.
#[test]
fn cargo_waits_for_the_cache_lock() {
    use std::{
        fs,
        process::{Command, Stdio},
        time::{Duration, Instant, SystemTime},
    };
    let sdk = std::env::temp_dir().join(format!(
        "typeql-cargo-lock-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let app = sdk.join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::create_dir_all(app.join("target/debug")).unwrap();
    fs::write(
        app.join("Cargo.toml"),
        "[package]\nname='cache-lock-fixture'\nversion='0.0.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(app.join("src/lib.rs"), "pub fn fixture() {}\n").unwrap();
    let lock = fs::File::create(app.join("target/debug/.cargo-lock")).unwrap();
    lock.lock().unwrap();
    let stderr = sdk.join("stderr");
    let mut child = Command::new("cargo")
        .arg("check")
        .arg("--offline")
        .arg("--manifest-path")
        .arg(app.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(app.join("target"))
        .env_remove("CARGO_BUILD_TARGET")
        .env_remove("CARGO_TARGET_DIR")
        .stdout(Stdio::null())
        .stderr(fs::File::create(&stderr).unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let waited = loop {
        if fs::read_to_string(&stderr)
            .unwrap()
            .contains("Blocking waiting for file lock")
        {
            break true;
        }
        if child.try_wait().unwrap().is_some() || Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    if !waited {
        let _ = child.kill();
        let _ = child.wait();
        panic!(
            "Cargo did not honor the cache lock: {}",
            fs::read_to_string(stderr).unwrap()
        );
    }
    cache::prune(&sdk).unwrap(); // must defer while that same lock is held
    drop(lock);
    let status = child.wait().unwrap();
    assert!(status.success(), "{}", fs::read_to_string(stderr).unwrap());
    fs::remove_dir_all(sdk).unwrap();
}
