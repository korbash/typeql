#[path = "../../tools/typeql-dev/src/diagnostics.rs"]
#[allow(dead_code)]
mod diagnostics;
use std::{
    fs,
    time::{Duration, SystemTime},
};
fn aged(path: &std::path::Path, age: u64) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(age)))
        .unwrap();
}
#[test]
fn retention_age_budget_recent_and_symlinks() {
    let root = std::env::temp_dir().join(format!("typeql-retention-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    for (name, age, size) in [
        ("old", 4 * 86400, 1),
        ("large", 86400, 1024),
        ("recent", 0, 512),
        ("keep", 700, 1),
    ] {
        let path = root.join(format!("typeql-{name}"));
        fs::write(&path, vec![0; size]).unwrap();
        aged(&path, age);
    }
    let outside = root.join("outside");
    fs::write(&outside, "safe").unwrap();
    aged(&outside, 4 * 86400);
    #[cfg(unix)]
    {
        let link = root.join("typeql-link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        fs::File::open(&link).unwrap();
    }
    diagnostics::retain(&root, SystemTime::now(), 600).unwrap();
    assert!(!root.join("typeql-old").exists());
    assert!(!root.join("typeql-large").exists());
    assert!(root.join("typeql-recent").exists());
    assert!(root.join("typeql-keep").exists());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "safe");
    // Advancing the retention clock expires the link without touching its target.
    diagnostics::retain(
        &root,
        SystemTime::now() + Duration::from_secs(4 * 86400),
        600,
    )
    .unwrap();
    assert_eq!(fs::read_to_string(&outside).unwrap(), "safe");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn old_directories_are_deleted_but_recent_descendants_are_protected() {
    let root = std::env::temp_dir().join(format!("typeql-retention-{}", uuid::Uuid::new_v4()));
    let old = root.join("typeql-old");
    let busy = root.join("typeql-busy");
    for directory in [&old, &busy] {
        fs::create_dir_all(directory).unwrap();
        fs::write(directory.join("payload"), [0; 1024]).unwrap();
        aged(&directory.join("payload"), 4 * 86400);
        fs::File::open(directory)
            .unwrap()
            .set_times(
                fs::FileTimes::new()
                    .set_modified(SystemTime::now() - Duration::from_secs(4 * 86400)),
            )
            .unwrap();
    }
    fs::write(busy.join("payload"), "still running").unwrap();
    diagnostics::retain(&root, SystemTime::now(), 1).unwrap();
    assert!(!old.exists());
    assert!(busy.join("payload").exists());
    fs::remove_dir_all(root).unwrap();
}
