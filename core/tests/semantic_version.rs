//! Updating an output golden requires an explicit semantic-version baseline.
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
#[test]
fn golden_outputs_match_the_explicit_semantics_version() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let baseline: serde_json::Value =
        serde_json::from_slice(&fs::read(sdk.join("spec/semantic-goldens.json")).unwrap()).unwrap();
    fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, Vec<u8>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect(root, &path, files)
            } else {
                files.push((
                    path.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                    fs::read(path).unwrap(),
                ));
            }
        }
    }
    let mut files = Vec::new();
    collect(sdk, &sdk.join("spec/golden"), &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hash = Sha256::new();
    for (name, bytes) in files {
        hash.update(name);
        hash.update([0]);
        hash.update(bytes);
        hash.update([0]);
    }
    let actual = format!("{:x}", hash.finalize());
    let version = typeql_core::SEMANTICS_VERSION.to_string();
    assert_eq!(baseline[&version].as_str(),Some(actual.as_str()),"Golden outputs changed without a matching SEMANTICS_VERSION baseline. Preserve older entries, bump SEMANTICS_VERSION when inference rules change, and add the new output digest: {actual}");
}
