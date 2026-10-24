//! Per-workspace diagnostic journal. No sources, environment or capabilities.
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::Path,
    sync::{Mutex, Once, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
static WRITE: Mutex<()> = Mutex::new(());
static ROOT: OnceLock<std::path::PathBuf> = OnceLock::new();
static PANIC: Once = Once::new();
const LIMIT: u64 = 8 * 1024 * 1024;
const AGE: Duration = Duration::from_secs(14 * 86400);
pub fn init(root: &Path, component: &str) {
    let _ = ROOT.set(root.to_owned());
    PANIC.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Some(root) = ROOT.get() { event(root, "panic", json!({"location":info.location().map(ToString::to_string),"reason":info.to_string()})); }
            previous(info);
        }));
    });
    event(root, "start", json!({"component":component}));
}
pub fn event(root: &Path, event: &str, details: Value) {
    let Ok(_guard) = WRITE.lock() else { return };
    let _ = write(root, event, details);
}
fn write(root: &Path, event: &str, details: Value) -> std::io::Result<()> {
    let directory = root.join(".typeql/logs");
    fs::create_dir_all(&directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    }
    let now = SystemTime::now();
    let timestamp = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    // UTC civil date without a platform locale or an additional runtime.
    let z = timestamp.as_secs() as i64 / 86400 + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    let path = directory.join(format!("typeql-{year:04}-{month:02}-{day:02}.log"));
    // Cap both the active file and retained segments. Rotate before appending.
    if fs::metadata(&path).is_ok_and(|m| m.len() >= LIMIT) {
        for i in (1..4).rev() {
            let _ = fs::rename(
                path.with_extension(format!("log.{i}")),
                path.with_extension(format!("log.{}", i + 1)),
            );
        }
        let _ = fs::rename(&path, path.with_extension("log.1"));
    }
    for entry in fs::read_dir(&directory)?.flatten() {
        if entry.file_name().to_string_lossy().starts_with("typeql-")
            && entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .is_some_and(|t| now.duration_since(t).unwrap_or_default() > AGE)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(&path)?;
    writeln!(
        file,
        "{}",
        json!({"time_ms":timestamp.as_millis(),"pid":std::process::id(),"event":event,"details":details})
    )
}
pub struct Lifetime {
    root: std::path::PathBuf,
    component: &'static str,
    reason: String,
}
impl Lifetime {
    pub fn start(root: &Path, component: &'static str) -> Self {
        init(root, component);
        Self {
            root: root.to_owned(),
            component,
            reason: "scope exited".into(),
        }
    }
    pub fn reason(&mut self, reason: impl Into<String>) {
        self.reason = reason.into();
    }
}
impl Drop for Lifetime {
    fn drop(&mut self) {
        event(
            &self.root,
            "stop",
            json!({"component":self.component,"reason":self.reason}),
        );
    }
}
