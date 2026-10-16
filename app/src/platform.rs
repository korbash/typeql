//! Host-specific filenames and the path boundary shared by CLI, LSP and HTTP.
use std::{
    path::{Path, PathBuf},
    process::Command,
};

pub const NATIVE_MODULE: &str = if cfg!(windows) {
    "lua/typeql/_native.dll"
} else {
    "lua/typeql/_native.so"
};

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
pub fn lua() -> Result<std::ffi::OsString, String> {
    // An explicit command may be a wrapper (or a fixture process). Preserve
    // its invocation contract; native.lua verifies the real worker's Lua ABI.
    if let Some(value) = std::env::var_os("TYPEQL_LUA") {
        return Ok(value);
    }
    let candidates: Vec<std::ffi::OsString> = ["lua5.4", "lua54", "lua"].map(Into::into).to_vec();
    for candidate in &candidates {
        if Command::new(candidate)
            .args([
                "-e",
                "assert(_VERSION == 'Lua 5.4', 'TypeQL requires Lua 5.4')",
            ])
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return Ok(candidate.clone());
        }
    }
    Err(format!(
        "Lua 5.4 is required; set TYPEQL_LUA to its executable (tried {candidates:?})"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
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
