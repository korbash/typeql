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
