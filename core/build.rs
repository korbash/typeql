use std::{env, process::Command};
#[path = "build_fingerprint.rs"]
mod fingerprint;

fn semantic_fingerprint() {
    fn collect(path: &std::path::Path, sources: &mut Vec<(String, String)>) {
        let mut entries = std::fs::read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect::<Vec<_>>();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                collect(&path, sources);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                sources.push((
                    path.to_string_lossy().replace('\\', "/"),
                    std::fs::read_to_string(path).unwrap(),
                ));
            }
        }
    }
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=build_fingerprint.rs");
    let mut sources = Vec::new();
    collect(std::path::Path::new("src"), &mut sources);
    let hash = fingerprint::fingerprint(
        sources
            .iter()
            .map(|(path, source)| (path.as_str(), source.as_str())),
    );
    println!("cargo:rustc-env=TYPEQL_SEMANTIC_HASH={hash}");
}

fn main() {
    semantic_fingerprint();
    println!("cargo:rerun-if-changed=src/lua_bridge.c");
    let mut bridge = cc::Build::new();
    bridge.file("src/lua_bridge.c").warnings(true);
    if let Ok(directory) = env::var("TYPEQL_LUA_INCLUDE_DIR") {
        bridge.include(directory);
    } else {
        let mut found = false;
        for package in ["lua5.4", "lua-5.4", "lua54", "lua"] {
            let Ok(version) = Command::new("pkg-config")
                .args(["--modversion", package])
                .output()
            else {
                continue;
            };
            if !version.status.success()
                || !String::from_utf8_lossy(&version.stdout)
                    .trim()
                    .starts_with("5.4.")
            {
                continue;
            }
            let output = Command::new("pkg-config")
                .args(["--cflags", package])
                .output()
                .expect("Lua pkg-config cflags");
            if !output.status.success() {
                continue;
            }
            for flag in String::from_utf8_lossy(&output.stdout).split_whitespace() {
                bridge.flag(flag);
            }
            found = true;
            break;
        }
        assert!(found,"Lua 5.4 headers are required: install its development package or set TYPEQL_LUA_INCLUDE_DIR");
    }
    bridge.compile("typeql_lua_bridge");
    for name in [
        "TYPEQL_LUA_LIB_DIR",
        "TYPEQL_LUA_INCLUDE_DIR",
        "TYPEQL_LUA_LIB_NAME",
        "PKG_CONFIG_PATH",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    // Link the same shared Lua 5.4 runtime used by the interpreter. In
    // particular, never embed a second, static Lua inside the module.
    if let Ok(directory) = env::var("TYPEQL_LUA_LIB_DIR") {
        println!("cargo:rustc-link-search=native={directory}");
    }
    if let Ok(name) = env::var("TYPEQL_LUA_LIB_NAME") {
        println!("cargo:rustc-link-lib=dylib={name}");
        return;
    }
    let target = env::var("CARGO_CFG_TARGET_OS").unwrap();
    if env::var("HOST") == env::var("TARGET") && target != "windows" {
        for package in ["lua5.4", "lua-5.4", "lua54", "lua"] {
            let Ok(version) = Command::new("pkg-config")
                .args(["--modversion", package])
                .output()
            else {
                continue;
            };
            if !version.status.success()
                || !String::from_utf8_lossy(&version.stdout)
                    .trim()
                    .starts_with("5.4.")
            {
                continue;
            }
            let Ok(output) = Command::new("pkg-config")
                .args(["--libs", package])
                .output()
            else {
                continue;
            };
            if !output.status.success() {
                continue;
            }
            for flag in String::from_utf8_lossy(&output.stdout).split_whitespace() {
                if let Some(path) = flag.strip_prefix("-L") {
                    println!("cargo:rustc-link-search=native={path}");
                } else if let Some(name) = flag.strip_prefix("-l") {
                    println!("cargo:rustc-link-lib=dylib={name}");
                }
            }
            return;
        }
    }
    let name = match target.as_str() {
        "windows" => "lua54",
        "macos" => "lua",
        _ => "lua5.4",
    };
    println!("cargo:rustc-link-lib=dylib={name}");
}
