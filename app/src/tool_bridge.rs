use crate::workspace::Workspace;
use serde_json::{json, Value};
use std::{
    io::BufReader,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};
pub type Result<T> = std::result::Result<T, String>;
pub struct Bridge {
    child: Child,
    host: crate::engine_host::Host,
    session: u64,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.host.disconnect(self.session);
    }
}
impl Bridge {
    pub fn new(w: &Workspace) -> Result<Self> {
        let model = crate::model_builder::ModelBuilder::shared(w.clone())?;
        // A failed project factory must not disable independent Lua modules.
        // Model-dependent commands still report that error when they load it.
        let _ = model.wait(|| false);
        let host = model.host.clone();
        let endpoint = host.connect()?;
        let mut cmd = Command::new(crate::platform::worker_binary()?);
        w.configure(&mut cmd);
        cmd.env("TYPEQL_EXPLORER_AUTOSTART", "0");
        cmd.env("TYPEQL_ENGINE_SESSION", endpoint.session.to_string());
        crate::worker::inherit(&mut cmd, &endpoint)?;
        let engine = host
            .bind_script_environment(endpoint.session, crate::worker::command_environment(&cmd))?;
        cmd.env("TYPEQL_ENGINE_ID", engine.to_string());
        let mut child = cmd
            .args(["worker", "--bridge"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            host,
            session: endpoint.session,
        })
    }
    pub fn request(&mut self, r: Value) -> Result<Value> {
        crate::protocol::write_message(&mut self.input, &r)?;
        let result = crate::protocol::read_message(&mut self.output)?.ok_or("CLI worker exited")?;
        if let Some(e) = result["error"].as_str() {
            return Err(e.into());
        }
        Ok(result["result"].clone())
    }
    pub fn get(&mut self, o: &Value, k: impl Into<Value>) -> Result<Value> {
        self.request(json!({"op":"get","object":o,"key":k.into()}))
    }
    pub fn call(&mut self, o: &Value, args: Vec<Value>) -> Result<Value> {
        self.request(json!({"op":"call","object":o,"args":args}))
    }
    pub fn method(&mut self, o: &Value, n: &str, args: Vec<Value>) -> Result<Value> {
        self.request(json!({"op":"method","object":o,"name":n,"args":args}))
    }
    pub fn data(&mut self, o: &Value) -> Result<Value> {
        if o.get("ref").is_some() {
            self.request(json!({"op":"json","object":o}))
        } else {
            Ok(o.clone())
        }
    }
    pub fn keys(&mut self, o: &Value) -> Result<Vec<String>> {
        let v = self.request(json!({"op":"keys","object":o}))?;
        let mut k: Vec<_> = v
            .as_array()
            .ok_or("keys must be array")?
            .iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect();
        k.sort();
        Ok(k)
    }
    pub fn module(&mut self, n: &str) -> Result<Value> {
        self.request(json!({"op":"module","name":n}))
    }
    pub fn invoke(&mut self, m: &str, f: &str, args: Vec<Value>) -> Result<Value> {
        self.request(json!({"op":"invoke","module":m,"name":f,"args":args}))
    }
    pub fn invoke_data(&mut self, m: &str, f: &str, args: Vec<Value>) -> Result<Value> {
        self.request(json!({"op":"invoke","module":m,"name":f,"args":args,"data":true}))
    }
}
