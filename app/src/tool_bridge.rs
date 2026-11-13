use crate::{model_builder::ModelBuilder, workspace::Workspace};
use serde_json::{json, Value};
use std::sync::Arc;
pub type Result<T> = std::result::Result<T, String>;
/// CLI transport handles; the workspace's saved executor evaluates requests.
pub struct Bridge {
    model: Arc<ModelBuilder>,
    client: String,
}
impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.model.execute_saved(
            "cli",
            json!({"client":self.client,"close":true}),
            None,
            || false,
        );
    }
}
impl Bridge {
    pub fn new(workspace: &Workspace) -> Result<Self> {
        Ok(Self {
            model: ModelBuilder::shared(workspace.clone())?,
            client: uuid::Uuid::new_v4().to_string(),
        })
    }
    pub fn request(&mut self, request: Value) -> Result<Value> {
        self.model.execute_saved(
            "cli",
            json!({"client":self.client,"request":request}),
            None,
            || false,
        )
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
