//! Editor input values are queried by name over a private local endpoint. Neither
//! its capability nor environment values appear in the HTTP buffer response.
use crate::{
    local_transport::{self, Listener, Stream},
    protocol,
};
use serde_json::{json, Value};
use std::{
    io::BufReader,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, RwLock,
    },
};

pub struct Provider {
    pub descriptor: Value,
    path: PathBuf,
    registration: PathBuf,
    source: Arc<RwLock<Option<Value>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Provider {
    pub fn start(root: &Path, editor: &str) -> Result<Self, String> {
        Self::start_with(root, editor, None, false)
    }
    pub fn cached(root: &Path, source: Value) -> Result<Self, String> {
        Self::start_with(
            root,
            &format!("owner-inputs:{}", uuid::Uuid::new_v4()),
            Some(source),
            true,
        )
    }
    fn start_with(
        root: &Path,
        editor: &str,
        initial: Option<Value>,
        remember: bool,
    ) -> Result<Self, String> {
        local_transport::private_directory(&root.join(".typeql"))?;
        let directory = root.join(".typeql/editor-inputs");
        local_transport::private_directory(&directory)?;
        let token = uuid::Uuid::new_v4().simple().to_string();
        #[cfg(unix)]
        let path = local_transport::socket_path(&directory, &format!("{}.sock", &token[..12]))?;
        #[cfg(windows)]
        let path = PathBuf::from(format!(r"\\.\pipe\typeql-input-{token}"));
        let listener = Listener::bind(&path).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let descriptor = json!({"address":path,"pid":std::process::id(),"token":token,"root":root});
        let registration = directory.join(format!(
            "{}.json",
            crate::web::settings::hash(editor.as_bytes())
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        use std::io::Write;
        options
            .open(&registration)
            .map_err(|e| e.to_string())?
            .write_all(descriptor.to_string().as_bytes())
            .map_err(|e| e.to_string())?;
        let source = Arc::new(RwLock::new(initial));
        let inputs = source.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let halt = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut observed = std::collections::HashMap::<String, Option<String>>::new();
            while !halt.load(Ordering::Acquire) {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(2)));
                let Ok(Some(request)) = protocol::read_message(&mut BufReader::new(&stream)) else {
                    continue;
                };
                if request["token"] != token {
                    continue;
                }
                let Some(names) = request["names"].as_array().filter(|n| n.len() <= 128) else {
                    continue;
                };
                let environment = inputs.read().unwrap().clone();
                let mut values = serde_json::Map::new();
                for name in names.iter().filter_map(Value::as_str).filter(|name| {
                    !name.is_empty() && name.len() <= 256 && !name.contains(['\0', '='])
                }) {
                    match value(environment.as_ref(), name) {
                        Ok(value) => {
                            if remember {
                                observed.insert(name.into(), value.clone());
                            }
                            values.insert(name.into(), json!(value));
                        }
                        Err(_) if remember => {
                            values.insert(
                                name.into(),
                                json!(observed
                                    .get(name)
                                    .cloned()
                                    .unwrap_or_else(|| std::env::var(name).ok())),
                            );
                        }
                        Err(_) => {
                            values.clear();
                            break;
                        }
                    }
                }
                let _ = protocol::write_message(&mut &stream, &json!({"values":values}));
            }
        });
        Ok(Self {
            descriptor,
            path,
            registration,
            source,
            stop,
            thread: Some(thread),
        })
    }
    pub fn set_source(&self, source: Option<Value>) {
        *self.source.write().unwrap() = source;
    }
}
impl Drop for Provider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.registration);
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.path);
    }
}
pub fn lookup(root: &Path, editor: &str) -> Result<Value, String> {
    let path = root.join(".typeql/editor-inputs").join(format!(
        "{}.json",
        crate::web::settings::hash(editor.as_bytes())
    ));
    let descriptor: Value =
        serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    Ok(json!({"provider":descriptor}))
}
pub fn value(source: Option<&Value>, name: &str) -> Result<Option<String>, String> {
    let Some(source) = source else {
        return Ok(std::env::var(name).ok());
    };
    if !source["provider"].is_object() {
        return Ok(source[name].as_str().map(str::to_owned));
    }
    let source = &source["provider"];
    if name == "PWD" {
        return Ok(source["root"].as_str().map(str::to_owned));
    }
    let address = source["address"]
        .as_str()
        .ok_or("Missing private input address")?;
    let stream = Stream::connect(address).map_err(|e| e.to_string())?;
    local_transport::verify(
        &stream,
        source["pid"].as_u64().ok_or("Missing input process")? as u32,
    )?;
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(std::time::Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    protocol::write_message(
        &mut &stream,
        &json!({"token":source["token"],"names":[name]}),
    )?;
    let response =
        protocol::read_message(&mut BufReader::new(stream))?.ok_or("Input provider closed")?;
    if response["values"].get(name).is_none() {
        return Err("Input provider did not return the requested name".into());
    }
    Ok(response["values"][name].as_str().map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_retains_only_observed_values_after_the_launcher_disconnects() {
        let root =
            std::env::temp_dir().join(format!("typeql-observed-env-{}", uuid::Uuid::new_v4()));
        let parent = Provider::start(&root, "launch").unwrap();
        parent.set_source(Some(
            json!({"OBSERVED":"model-value","NEVER_REQUESTED":"unneeded-secret"}),
        ));
        let proxy = Provider::cached(&root, json!({"provider":parent.descriptor})).unwrap();
        let source = json!({"provider":proxy.descriptor});
        assert_eq!(
            value(Some(&source), "OBSERVED").unwrap().as_deref(),
            Some("model-value")
        );
        drop(parent);
        assert_eq!(
            value(Some(&source), "OBSERVED").unwrap().as_deref(),
            Some("model-value")
        );
        assert_eq!(value(Some(&source), "NEVER_REQUESTED").unwrap(), None);
        drop(proxy);
        std::fs::remove_dir_all(root).unwrap();
    }
}
