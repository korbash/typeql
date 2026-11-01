use std::process::Command;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
// Cargo sets this for launched binaries. Forwarding it back to Cargo changes
// build-script environment fingerprints between direct and nested builds.
pub fn cargo_environment(command: &mut Command) {
    let keys: Vec<_> = std::env::vars_os()
        .map(|(key, _)| key)
        .chain(command.get_envs().map(|(key, _)| key.to_owned()))
        .filter(|key| {
            let key = key.to_string_lossy();
            key.starts_with("CARGO_PKG_")
                || key.starts_with("CARGO_MANIFEST_")
                || key == "OUT_DIR"
                || key == "CARGO_BIN_NAME"
        })
        .collect();
    for key in keys {
        command.env_remove(key);
    }
}
pub fn run(command: &mut Command) -> Result<()> {
    if command.get_program() == std::ffi::OsStr::new("cargo") {
        cargo_environment(command);
    }
    eprintln!("{command:?}");
    let status = command.status()?;
    if !status.success() {
        return Err(format!("command failed: {status}").into());
    }
    Ok(())
}
