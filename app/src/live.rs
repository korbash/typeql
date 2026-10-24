//! Capability protected access to the owner's current buffers, without history.
use crate::requests::Document;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, RwLock,
};
use std::time::{Duration, Instant};

pub type Documents = Arc<RwLock<HashMap<String, Document>>>;

/// Dropping the owner closes its capability endpoint as well as its buffers.
pub struct Bridge {
    pub endpoint: String,
    stop: Arc<AtomicBool>,
    address: std::net::SocketAddr,
    thread: Option<std::thread::JoinHandle<()>>,
    inputs: crate::input_provider::Provider,
}
impl Bridge {
    pub fn set_environment(&self, environment: Value) {
        self.inputs.set_source(Some(environment));
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            // Wake blocking accept so an idle bridge consumes no polling CPU.
            let _ = std::net::TcpStream::connect(self.address);
            let _ = thread.join();
        }
    }
}

pub fn serve(root: &Path, documents: Documents) -> Result<Bridge, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    let mut random = [0u8; 32];
    openssl::rand::rand_bytes(&mut random).map_err(|e| e.to_string())?;
    let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let endpoint = format!(
        "http://{}/{token}",
        listener.local_addr().map_err(|e| e.to_string())?
    );
    let prefix = crate::worker::file_uri(root)
        .trim_end_matches('/')
        .to_owned()
        + "/";
    let root = root.to_string_lossy().to_string();
    let stop = Arc::new(AtomicBool::new(false));
    let halt = stop.clone();
    let inputs = crate::input_provider::Provider::start(Path::new(&root), &endpoint)?;
    let thread = std::thread::spawn(move || {
        while !halt.load(Ordering::Acquire) {
            let (mut socket, _) = match listener.accept() {
                Ok(value) => value,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            let _ = socket.set_nonblocking(false);
            let _ = socket.set_read_timeout(Some(Duration::from_millis(100)));
            let _ = socket.set_write_timeout(Some(Duration::from_secs(2)));
            let mut request = Vec::new();
            let deadline = Instant::now() + Duration::from_millis(500);
            while request.len() < 4096 && Instant::now() < deadline && !halt.load(Ordering::Acquire)
            {
                let mut part = [0u8; 512];
                match socket.read(&mut part) {
                    Ok(0) => break,
                    Ok(n) => request.extend_from_slice(&part[..n]),
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        continue
                    }
                    Err(_) => break,
                }
                if request.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&request);
            let allowed = request.ends_with("\r\n\r\n")
                && request.starts_with(&format!("GET /{token} HTTP/1.1\r\n"))
                && !request.to_ascii_lowercase().contains("\r\norigin:");
            let (status, body) = if allowed && !halt.load(Ordering::Acquire) {
                let docs = documents.read().unwrap_or_else(|e| e.into_inner());
                let size: usize = docs.values().map(|d| d.text.len()).sum();
                if docs.len() > 64 || size > 8 * 1024 * 1024 {
                    (
                        413,
                        json!({"error":"Too many open editor buffers"}).to_string(),
                    )
                } else {
                    let overlays: Vec<Value> = docs
                        .iter()
                        .filter(|(uri, _)| uri.ends_with(".lua") && uri.starts_with(&prefix))
                        .map(|(uri, d)| json!({"uri":uri,"source":d.text,"version":d.version}))
                        .collect();
                    (200, json!({"root":root,"buffers":overlays}).to_string())
                }
            } else {
                (403, "{}".into())
            };
            let _ = write!(socket, "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}", body.len());
        }
    });
    Ok(Bridge {
        endpoint,
        stop,
        address,
        thread: Some(thread),
        inputs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(endpoint: &str, origin: bool) -> String {
        let (address, token) = endpoint
            .strip_prefix("http://")
            .unwrap()
            .split_once('/')
            .unwrap();
        let mut socket = std::net::TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        write!(socket, "GET /{token} HTTP/1.1\r\nHost: {address}\r\n").unwrap();
        if origin {
            write!(socket, "Origin: http://localhost\r\n").unwrap();
        }
        write!(socket, "\r\n").unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        response
    }
    #[test]
    fn current_buffers_and_owner_lifetime() {
        let docs = Arc::new(RwLock::new(HashMap::from([(
            "file:///fixture/consumer.lua".into(),
            Document {
                text: "local result=1".into(),
                version: Some(1),
                probe_offsets: vec![],
            },
        )])));
        let root = std::env::temp_dir().join(format!("typeql-live-{}", uuid::Uuid::new_v4()));
        let uri = crate::worker::file_uri(&root.join("consumer.lua"));
        let document = docs
            .write()
            .unwrap()
            .remove("file:///fixture/consumer.lua")
            .unwrap();
        docs.write().unwrap().insert(uri, document);
        let bridge = serve(&root, docs.clone()).unwrap();
        bridge.set_environment(json!({"A_SECRET":"must-never-be-returned"}));
        let first = request(&bridge.endpoint, false);
        let body: Value = serde_json::from_str(first.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body["buffers"][0]["source"], "local result=1");
        assert!(body.get("environment").is_none());
        assert!(!first.contains("A_SECRET") && !first.contains("must-never-be-returned"));
        docs.write().unwrap().clear();
        assert!(request(&bridge.endpoint, false).contains("\"buffers\":[]"));
        assert!(request(&bridge.endpoint, true).starts_with("HTTP/1.1 403"));
        let address = bridge
            .endpoint
            .strip_prefix("http://")
            .unwrap()
            .split_once('/')
            .unwrap()
            .0
            .to_owned();
        drop(bridge);
        assert!(std::net::TcpStream::connect(address).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
