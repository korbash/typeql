use super::settings::Settings;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn visit(path: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
            visit(&entry.map_err(|e| e.to_string())?.path(), files)?;
        }
    } else {
        files.push(path.to_owned());
    }
    Ok(())
}
fn fingerprint(root: &Path, paths: &[&str]) -> Result<String, String> {
    let mut files = Vec::new();
    for path in paths {
        visit(&root.join(path), &mut files)?;
    }
    // The same built Angular assets can move between hosts. Hash normalized
    // relative names in string order, independently of OS path separators.
    let mut files: Vec<_> = files
        .into_iter()
        .map(|file| {
            let relative = crate::platform::normalized(file.strip_prefix(root).unwrap());
            (relative, file)
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hash = Sha256::new();
    for (relative, file) in files {
        hash.update(relative.as_bytes());
        hash.update([0]);
        hash.update(fs::read(file).map_err(|e| e.to_string())?);
        hash.update([0]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
pub fn frontend_revision(root: &Path) -> Result<String, String> {
    fingerprint(
        root,
        &[
            "web/src",
            "web/shared",
            "web/public",
            "web/angular.json",
            "web/tsconfig.json",
            "web/tsconfig.app.json",
            "web/package.json",
            "web/package-lock.json",
            "web/vendor",
        ],
    )
}
fn dependency_revision(root: &Path) -> Result<String, String> {
    fingerprint(
        root,
        &["web/package.json", "web/package-lock.json", "web/vendor"],
    )
}
fn stamp(root: &Path) -> Value {
    fs::read(root.join("web/dist/explorer/.typeql-build.json"))
        .ok()
        .and_then(|s| serde_json::from_slice(&s).ok())
        .unwrap_or(Value::Null)
}
fn assets_ready(settings: &Settings) -> bool {
    let Ok(html) = fs::read_to_string(settings.static_dir.join("index.html")) else {
        return false;
    };
    if !super::matches(r#"<script\b[^>]*\bsrc=""#, &html) {
        return false;
    }
    let asset = regex::Regex::new(r#"<(?:script|link)\b[^>]*\b(?:src|href)="([^"]+)""#).unwrap();
    let ready = asset.captures_iter(&html).all(|m| {
        let path = &m[1];
        path.starts_with("http:")
            || path.starts_with("https:")
            || path.starts_with("data:")
            || settings
                .static_dir
                .join(path.trim_start_matches('/'))
                .is_file()
    });
    ready
}
pub fn ensure_frontend(settings: &Settings) -> Result<(), String> {
    // A standalone, already built runtime has no Angular source package.
    if !settings.library.join("web/package.json").exists() {
        return settings
            .static_dir
            .join("index.html")
            .is_file()
            .then_some(())
            .ok_or_else(|| "Интерфейс не собран. Выполните make web-build.".into());
    }
    let saved = stamp(&settings.library);
    if saved["revision"].as_str() == Some(frontend_revision(&settings.library)?.as_str())
        && assets_ready(settings)
    {
        return Ok(());
    }
    let run = |args: &[&str]| -> Result<(), String> {
        let output = Command::new(if cfg!(windows) { "npm.cmd" } else { "npm" })
            .args(args)
            .current_dir(settings.library.join("web"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .output()
            .map_err(|e| format!("Не удалось собрать frontend: {e}"))?;
        eprint!("{}", String::from_utf8_lossy(&output.stdout));
        if output.status.success() {
            Ok(())
        } else {
            Err(format!("npm завершился с кодом {}", output.status))
        }
    };
    if saved["dependencies"].as_str() != Some(dependency_revision(&settings.library)?.as_str())
        || !settings
            .library
            .join("web/node_modules/@angular/cli/bin/ng.js")
            .is_file()
    {
        run(&["ci", "--prefer-offline", "--no-audit", "--no-fund"])?;
    }
    run(&["run", "build"])?;
    if stamp(&settings.library)["revision"].as_str()
        != Some(frontend_revision(&settings.library)?.as_str())
        || !assets_ready(settings)
    {
        return Err("Веб-интерфейс изменился во время сборки. Повторите запуск LSP.".into());
    }
    Ok(())
}
pub fn service_revision(settings: &Settings) -> Result<String, String> {
    let mut hash = Sha256::new();
    hash.update(
        fs::read(std::env::current_exe().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?,
    );
    hash.update(fingerprint(
        &settings.library,
        &[
            "web/dist/explorer/.typeql-build.json",
            crate::platform::NATIVE_MODULE,
            "scripts/typeql-lsp-worker.lua",
        ],
    )?);
    hash.update(
        json!([
            settings.identity(),
            settings.library,
            settings.snowflake.account,
            settings.snowflake.user,
            settings.snowflake.database,
            settings.snowflake.schema,
            settings.snowflake.warehouse,
            settings.snowflake.role,
            settings.snowflake.private_key,
            settings.snowflake.passphrase
        ])
        .to_string(),
    );
    Ok(format!("{:x}", hash.finalize()))
}
pub struct StartupLock {
    path: PathBuf,
    owner: String,
}
impl StartupLock {
    pub fn acquire(root: &Path) -> Result<Self, String> {
        fs::create_dir_all(root.join(".typeql")).map_err(|e| e.to_string())?;
        let path = root.join(".typeql/explorer-start.lock");
        let owner = std::process::id().to_string();
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    file.write_all(owner.as_bytes())
                        .map_err(|e| e.to_string())?;
                    return Ok(Self { path, owner });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.to_string()),
            }
            #[cfg(unix)]
            if let Ok(previous) = fs::read_to_string(&path) {
                if let Ok(pid) = previous.parse::<i32>() {
                    if pid > 1
                        && unsafe { libc::kill(pid, 0) } != 0
                        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
                        && fs::read_to_string(&path).ok().as_deref() == Some(previous.as_str())
                    {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err("Другой LSP ещё обновляет веб-сервер. Повторите запуск.".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
impl Drop for StartupLock {
    fn drop(&mut self) {
        if fs::read_to_string(&self.path).ok().as_deref() == Some(self.owner.as_str()) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prebuilt_assets_need_no_node_and_detect_missing_or_changed_inputs() {
        let root = std::env::temp_dir().join(format!("typeql-freshness-{}", uuid::Uuid::new_v4()));
        let settings = Settings::with_environment(&root, std::collections::HashMap::new()).unwrap();
        fs::create_dir_all(&settings.static_dir).unwrap();
        fs::write(root.join("web/package.json"), "{}").unwrap();
        fs::write(
            settings.static_dir.join("index.html"),
            "<script src=\"main.js\"></script>",
        )
        .unwrap();
        fs::write(settings.static_dir.join("main.js"), "ready").unwrap();
        fs::write(root.join("web/dist/explorer/.typeql-build.json"), json!({"revision":frontend_revision(&root).unwrap(),"dependencies":dependency_revision(&root).unwrap()}).to_string()).unwrap();
        ensure_frontend(&settings).unwrap();
        assert!(assets_ready(&settings));
        let revision = frontend_revision(&root).unwrap();
        fs::write(root.join("web/package.json"), "{\"changed\":true}").unwrap();
        assert_ne!(frontend_revision(&root).unwrap(), revision);
        fs::remove_file(settings.static_dir.join("main.js")).unwrap();
        assert!(!assets_ready(&settings));
        fs::remove_dir_all(root).unwrap();
    }
}
