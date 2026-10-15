use std::{collections::BTreeMap, fs, path::Path, process::Command};

#[test]
fn rockspec_covers_the_runtime_tree() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let output = Command::new(typeql_lsp::platform::lua().unwrap()).current_dir(sdk)
        .args(["-e", "local s={}; assert(loadfile('typeql-scm-1.rockspec','t',s))(); for name,path in pairs(s.build.install.lua) do print(path..'\\t'..name) end"])
        .output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let actual: BTreeMap<String, String> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| {
            let (path, name) = line.split_once('\t').unwrap();
            (path.into(), name.into())
        })
        .collect();
    fn visit(sdk: &Path, directory: &Path, expected: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                visit(sdk, &path, expected);
            } else if path.extension().is_some_and(|e| e == "lua") {
                let relative = typeql_lsp::platform::normalized(path.strip_prefix(sdk).unwrap());
                let name = relative
                    .strip_prefix("lua/")
                    .unwrap()
                    .strip_suffix(".lua")
                    .unwrap();
                let name = name.strip_suffix("/init").unwrap_or(name).replace('/', ".");
                expected.insert(relative, name);
            }
        }
    }
    let mut expected = BTreeMap::new();
    visit(sdk, &sdk.join("lua"), &mut expected);
    assert_eq!(actual, expected);
}
