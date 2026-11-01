//! Compatibility launcher for existing service gate configurations.
#[allow(dead_code)]
#[path = "../../../tools/typeql-dev/src/command.rs"]
mod command;
use std::{
    env,
    path::Path,
    process::{Command, ExitCode},
};
fn main() -> ExitCode {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut command = Command::new("cargo");
    command
        .current_dir(sdk)
        .args([
            "run",
            "--manifest-path",
            "tools/typeql-dev/Cargo.toml",
            "--",
        ])
        .args(env::args_os().skip(1));
    command::cargo_environment(&mut command);
    match command.status() {
        Ok(status) => ExitCode::from(status.code().unwrap_or(1) as u8),
        Err(error) => {
            eprintln!("cannot launch typeql-dev: {error}");
            ExitCode::FAILURE
        }
    }
}
