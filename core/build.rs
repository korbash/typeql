use std::{env, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/lua_bridge.c");
    cc::Build::new()
        .file("src/lua_bridge.c")
        .warnings(true)
        .compile("typeql_lua_bridge");
    for name in [
        "TYPEQL_LUA_LIB_DIR",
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
