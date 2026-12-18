//! Installation credentials live in this process only. No redirects, project
//! URLs, shell commands or response bodies in diagnostics.
use super::{Result, Settings};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use openssl::{hash::MessageDigest, pkey::PKey, sign::Signer};
use reqwest::{blocking::Client, Method};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{
    io::Read,
    sync::Mutex,
    time::{Duration, Instant},
};

const API: &str = "https://api.github.com";
pub(super) const INVALID: &str = "deploy adapter: invalid GitHub response";
pub(super) const REFUSED: &str = "deploy adapter: GitHub refused the PR merge";

pub(in crate::server::deploy) trait Remote {
    fn request(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value>;
    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        serde_json::from_value(self.request(Method::GET, path, None)?).map_err(|_| INVALID.into())
    }
    fn pages<T: DeserializeOwned>(&self, path: &str) -> Result<Vec<T>> {
        let mut items = Vec::new();
        let sep = if path.contains('?') { '&' } else { '?' };
        for page in 1..=20 {
            let batch: Vec<T> = self.get(&format!("{path}{sep}per_page=100&page={page}"))?;
            let last = batch.len() < 100;
            items.extend(batch);
            if last {
                return Ok(items);
            }
        }
        Err("deploy adapter: incomplete GitHub pagination".into())
    }
}

pub(in crate::server::deploy) struct Api {
    client: Client,
    settings: Settings,
}

struct Installation {
    identity: (u64, u64, u64, [u8; 32]),
    token: String,
    created: Instant,
}

// The daemon repeatedly opens short-lived queue/guard clients. Never mint
// a token just to find an empty queue, or for every heartbeat.
static INSTALLATION: Mutex<Option<Installation>> = Mutex::new(None);

fn jwt(app_id: u64, key: &[u8]) -> Result<String> {
    let bad = "deploy adapter: cannot sign GitHub App request";
    let rsa = openssl::rsa::Rsa::private_key_from_pem_passphrase(key, b"").map_err(|_| bad)?;
    let key = PKey::from_rsa(rsa).map_err(|_| bad)?;
    let now = chrono::Utc::now().timestamp();
    let payload = json!({"iat":now-60,"exp":now+480,"iss":app_id.to_string()});
    let encode = |v: Value| URL_SAFE_NO_PAD.encode(v.to_string());
    let data = format!(
        "{}.{}",
        encode(json!({"alg":"RS256","typ":"JWT"})),
        encode(payload)
    );
    let mut signer = Signer::new(MessageDigest::sha256(), &key).map_err(|_| bad)?;
    signer.update(data.as_bytes()).map_err(|_| bad)?;
    let signature = signer.sign_to_vec().map_err(|_| bad)?;
    Ok(format!("{data}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

fn github_request(client: &Client, method: Method, url: &str) -> reqwest::blocking::RequestBuilder {
    // Both admission and recovery after a lost merge reply require
    // merge_commit_sha. The 2026-03-10 PR response can omit it even
    // when mergeable is true. Keep the verified REST contract explicit.
    client
        .request(method, url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
}

fn send(
    client: &Client,
    token: &str,
    method: Method,
    url: String,
    body: Option<Value>,
) -> Result<Value> {
    let merging = method == Method::PUT;
    let mut req = github_request(client, method, &url).bearer_auth(token);
    if let Some(body) = body {
        req = req.json(&body)
    }
    let res = req
        .send()
        .map_err(|_| "deploy adapter: GitHub transport unavailable")?;
    if merging && matches!(res.status().as_u16(), 405 | 409 | 422) {
        return Err(REFUSED.into());
    }
    if !res.status().is_success() {
        return Err(format!(
            "deploy adapter: GitHub HTTP {}",
            res.status().as_u16()
        ));
    }
    let mut bytes = Vec::new();
    res.take(32 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() > 32 * 1024 * 1024 {
        return Err(INVALID.into());
    }
    serde_json::from_slice(&bytes).map_err(|_| INVALID.into())
}

impl Api {
    pub(super) fn connect(settings: &Settings) -> Result<Self> {
        let client = Client::builder()
            .user_agent("typeql-server")
            .https_only(true)
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "deploy adapter: GitHub client unavailable")?;
        Ok(Self {
            client,
            settings: settings.clone(),
        })
    }

    fn token(&self) -> Result<String> {
        let settings = &self.settings;
        let key = std::fs::read(&settings.private_key)
            .map_err(|_| "deploy adapter: cannot read GitHub key")?;
        let identity = (
            settings.app_id,
            settings.installation_id,
            settings.repository_id,
            openssl::sha::sha256(&key),
        );
        let mut slot = INSTALLATION.lock().map_err(|_| INVALID)?;
        if let Some(cached) = slot
            .as_ref()
            .filter(|c| c.identity == identity && c.created.elapsed() < Duration::from_secs(2700))
        {
            return Ok(cached.token.clone());
        }
        let url = format!(
            "{API}/app/installations/{}/access_tokens",
            settings.installation_id
        );
        let auth = send(
            &self.client,
            &jwt(settings.app_id, &key)?,
            Method::POST,
            url,
            Some(json!({
                "repository_ids":[settings.repository_id],
                "permissions":{"contents":"write","pull_requests":"read","statuses":"write"}
            })),
        )?;
        let token = auth["token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(INVALID)?
            .to_owned();
        *slot = Some(Installation {
            identity,
            token: token.clone(),
            created: Instant::now(),
        });
        Ok(token)
    }
}
impl Remote for Api {
    fn request(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let token = self.token()?;
        let response = send(
            &self.client,
            &token,
            method,
            format!("{API}/repos/{}/{}", self.settings.repository, path),
            body,
        );
        if response
            .as_ref()
            .is_err_and(|e| e == "deploy adapter: GitHub HTTP 401")
        {
            INSTALLATION
                .lock()
                .map_err(|_| INVALID)?
                .take_if(|x| x.token == token);
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pull_request_uses_the_contract_with_the_test_merge_sha() {
        let req = github_request(
            &Client::new(),
            Method::GET,
            "https://api.github.com/repos/owner/repo/pulls/17",
        )
        .build()
        .unwrap();
        assert_eq!(req.headers()["X-GitHub-Api-Version"], "2022-11-28");
    }

    #[test]
    fn signs_short_lived_app_assertion() {
        let rsa = openssl::rsa::Rsa::generate(2048).unwrap();
        let token = jwt(123, &rsa.private_key_to_pem().unwrap()).unwrap();
        let (data, signature) = token.rsplit_once('.').unwrap();
        let key = PKey::from_rsa(rsa).unwrap();
        let mut verify = openssl::sign::Verifier::new(MessageDigest::sha256(), &key).unwrap();
        verify.update(data.as_bytes()).unwrap();
        assert!(verify
            .verify(&URL_SAFE_NO_PAD.decode(signature).unwrap())
            .unwrap());
        let payload: Value = serde_json::from_slice(
            &URL_SAFE_NO_PAD
                .decode(data.split_once('.').unwrap().1)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(payload["iss"], "123");
        assert!(payload["exp"].as_i64().unwrap() - payload["iat"].as_i64().unwrap() <= 600);
    }
}
