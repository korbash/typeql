//! Execute generated Snowflake SQL against independent seeded expectations.
#[path = "support/sql.rs"]
mod sql;
use std::{path::Path, process::Command};
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert!(
        (2..=3).contains(&args.len()),
        "usage: sql_check PROJECT SCRIPT [GROUP] | --fixtures JSON [GROUP]"
    );
    let groups: serde_json::Value = if args[0] == "--fixtures" {
        serde_json::from_slice(&std::fs::read(&args[1]).unwrap()).expect("fixture JSON")
    } else {
        let root = Path::new(&args[0]).canonicalize().unwrap();
        let binary = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/release/typeql-lsp{}",
            std::env::consts::EXE_SUFFIX
        ));
        let output = Command::new(binary)
            .args(["--run", &args[1]])
            .current_dir(&root)
            .env("TYPEQL_ROOT", &root)
            .env_remove("TYPEQL_PROJECT_MODULE")
            .env_remove("TYPEQL_LIBRARY_ROOT")
            .env_remove("TYPEQL_CORE_LIBRARY")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("fixture JSON")
    };
    let mut total = 0;
    let mut count = 0;
    for (name, group) in groups.as_object().unwrap() {
        if args.get(2).is_some_and(|filter| filter != name) {
            continue;
        }
        eprintln!("checking {name}");
        let n = sql::check(group, group["normalize_dates"].as_bool().unwrap_or(true));
        println!("{name}: {n} SQL execution checks passed");
        total += n;
        count += 1;
    }
    assert!(count > 0, "no fixture groups matched");
    println!("{total} SQL checks in {count} groups passed");
}
