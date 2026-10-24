//! Host-specific filenames and the path boundary shared by CLI, LSP and HTTP.
use std::path::{Path, PathBuf};

pub fn normalized(path: &Path) -> String {
    let value = path.to_string_lossy().replace('\\', "/");
    let mut value = if let Some(rest) = value.strip_prefix("//?/UNC/") {
        format!("//{rest}")
    } else {
        value.strip_prefix("//?/").unwrap_or(&value).to_owned()
    };
    if value.as_bytes().get(1) == Some(&b':') && value.as_bytes()[0].is_ascii_alphabetic() {
        value[..1].make_ascii_uppercase();
    }
    value
}
pub fn file_uri(path: &Path) -> String {
    let path = normalized(path);
    let prefix = if path.starts_with("//") {
        "file:"
    } else if path.as_bytes().get(1) == Some(&b':') {
        "file:///"
    } else {
        "file://"
    };
    let mut uri = prefix.to_owned();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~:".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}
pub fn uri_path(uri: &str) -> Result<PathBuf, String> {
    let path = uri.strip_prefix("file://").ok_or("Expected a file URI")?;
    let path = path.split(['#', '?']).next().unwrap();
    let path = if path.starts_with('/') {
        path.to_owned()
    } else if let Some(rest) = path.strip_prefix("localhost/") {
        format!("/{rest}")
    } else {
        format!("//{path}")
    };
    let mut bytes = Vec::new();
    let input = path.as_bytes();
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' {
            let hex = input
                .get(i + 1..i + 3)
                .and_then(|b| std::str::from_utf8(b).ok())
                .ok_or("Invalid URI escape")?;
            bytes.push(u8::from_str_radix(hex, 16).map_err(|_| "Invalid URI escape")?);
            i += 3;
        } else {
            bytes.push(input[i]);
            i += 1;
        }
    }
    let path = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    if path.contains('\0') {
        return Err("Invalid URI path".into());
    }
    let path = if path.starts_with('/') && path.as_bytes().get(2) == Some(&b':') {
        &path[1..]
    } else {
        &path
    };
    Ok(PathBuf::from(path))
}
/// Resolve aliases without requiring a new or deleted buffer to exist.
pub fn canonical_uri(uri: &str) -> Result<String, String> {
    let path = uri_path(uri)?;
    let ancestor = path
        .ancestors()
        .find(|path| path.exists())
        .ok_or("No existing document ancestor")?;
    let canonical = ancestor.canonicalize().map_err(|e| e.to_string())?;
    let relative = path.strip_prefix(ancestor).map_err(|e| e.to_string())?;
    let canonical = if relative.as_os_str().is_empty() {
        canonical
    } else {
        canonical.join(relative)
    };
    Ok(file_uri(&canonical))
}
pub fn worker_binary() -> Result<PathBuf, String> {
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let name = current.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if matches!(name, "typeql" | "typeql-lsp") {
        return Ok(current);
    }
    if let Some(profile) = current.parent().and_then(|p| {
        if p.file_name()
            .is_some_and(|n| n == "deps" || n == "examples")
        {
            p.parent()
        } else {
            Some(p)
        }
    }) {
        // Cargo helpers use typeql-lsp; the installed checker sits beside typeql.
        for name in ["typeql-lsp", "typeql"] {
            let binary = profile.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            if binary.is_file() {
                return Ok(binary);
            }
        }
    }
    if let Some(root) = std::env::var_os("TYPEQL_LIBRARY_ROOT") {
        let binary =
            PathBuf::from(root).join(format!("bin/typeql{}", std::env::consts::EXE_SUFFIX));
        if binary.is_file() {
            return Ok(binary);
        }
    }
    Err("Cannot locate the matching TypeQL worker binary; rebuild the SDK".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_document_uris_keep_files_and_resolve_missing_descendants() {
        let root = std::env::temp_dir().join(format!("typeql-uri-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("saved.lua");
        std::fs::write(&file, "return true").unwrap();
        assert_eq!(
            uri_path(&canonical_uri(&file_uri(&file)).unwrap()).unwrap(),
            file.canonicalize().unwrap()
        );
        let missing = root.join("new/nested.lua");
        assert_eq!(
            uri_path(&canonical_uri(&file_uri(&missing)).unwrap()).unwrap(),
            root.canonicalize().unwrap().join("new/nested.lua")
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn file_uri_round_trips_unix_drive_and_unc_paths() {
        for (path, uri) in [
            ("/tmp/a b#%.lua", "file:///tmp/a%20b%23%25.lua"),
            (
                "C:\\my project\\model.lua",
                "file:///C:/my%20project/model.lua",
            ),
            ("\\\\?\\C:\\model.lua", "file:///C:/model.lua"),
            (
                "\\\\?\\UNC\\server\\share\\model.lua",
                "file://server/share/model.lua",
            ),
        ] {
            assert_eq!(file_uri(Path::new(path)), uri);
            assert_eq!(
                normalized(&uri_path(uri).unwrap()),
                normalized(Path::new(path))
            );
        }
        assert_eq!(
            uri_path("file://localhost/tmp/a.lua#L2").unwrap(),
            PathBuf::from("/tmp/a.lua")
        );
        assert!(uri_path("file:///a%ZZ.lua").is_err());
        assert!(uri_path("file:///a%00.lua").is_err());
    }
}
