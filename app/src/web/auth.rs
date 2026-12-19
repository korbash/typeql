use super::{settings::SnowflakeConfig, ApiError, ApiResult};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use openssl::{
    hash::MessageDigest,
    pkey::{Id, PKey, Private},
    sign::Signer,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{io::AsyncReadExt, sync::Mutex};
struct Key {
    key: PKey<Private>,
    fingerprint: String,
}
struct Cache {
    key: Option<Key>,
    token: Option<(String, u64)>,
}
pub struct Auth {
    config: SnowflakeConfig,
    cache: Mutex<Cache>,
}
fn key_error() -> ApiError {
    ApiError::new(503,"Некорректный RSA PEM-ключ Snowflake или пароль ключа. Проверьте SNOWFLAKE_PRIVATE_KEY и SNOWFLAKE_PRIVATE_KEY_PASSPHRASE.")
}
fn secret_error() -> ApiError {
    ApiError::new(503,"Не удалось получить ключ Snowflake из 1Password. Проверьте доступ op CLI или укажите PEM-ключ в SNOWFLAKE_PRIVATE_KEY.")
}
fn selected_field(parts: &[String], record: &Value) -> ApiResult<String> {
    if !(parts.len() == 3 || parts.len() == 4) || parts.iter().any(String::is_empty) {
        return Err(secret_error());
    }
    let name = parts.last().unwrap();
    let section = if parts.len() == 4 {
        Some(&parts[2])
    } else {
        None
    };
    let fields: Vec<_> = record["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|field| {
            (field["id"].as_str() == Some(name) || field["label"].as_str() == Some(name))
                && section.is_none_or(|section| {
                    field["section"]["id"].as_str() == Some(section)
                        || field["section"]["label"].as_str() == Some(section)
                })
        })
        .collect();
    if fields.len() != 1 {
        return Err(secret_error());
    }
    fields[0]["value"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(secret_error)
}
pub async fn read_secret(value: &str) -> ApiResult<String> {
    let Some(reference) = value.trim().strip_prefix("op://") else {
        return Ok(value.into());
    };
    let parts: Vec<_> = reference
        .split('/')
        .map(super::decode)
        .collect::<ApiResult<_>>()
        .map_err(|_| secret_error())?;
    if !(parts.len() == 3 || parts.len() == 4) || parts.iter().any(String::is_empty) {
        return Err(secret_error());
    }
    let operation = async {
        let mut child = tokio::process::Command::new("op")
            .args([
                "item",
                "get",
                &parts[1],
                "--vault",
                &parts[0],
                "--format=json",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| secret_error())?;
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .unwrap()
            .take(256 * 1024 + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| secret_error())?;
        if bytes.len() > 256 * 1024 {
            return Err(secret_error());
        }
        if !child.wait().await.map_err(|_| secret_error())?.success() {
            return Err(secret_error());
        }
        let record: Value = serde_json::from_slice(&bytes).map_err(|_| secret_error())?;
        selected_field(&parts, &record)
    };
    tokio::time::timeout(Duration::from_secs(30), operation)
        .await
        .map_err(|_| secret_error())?
}
fn load_key(pem: &str, passphrase: &str) -> ApiResult<Key> {
    let pem = pem.replace("\\n", "\n");
    let pem = pem.trim().as_bytes();
    let key = if passphrase.is_empty() {
        PKey::private_key_from_pem(pem)
    } else {
        PKey::private_key_from_pem_passphrase(pem, passphrase.as_bytes())
    }
    .map_err(|_| key_error())?;
    if key.id() != Id::RSA || key.bits() < 2048 {
        return Err(key_error());
    }
    let der = key.public_key_to_der().map_err(|_| key_error())?;
    Ok(Key {
        key,
        fingerprint: format!("SHA256:{}", STANDARD.encode(Sha256::digest(der))),
    })
}
fn sign(config: &SnowflakeConfig, key: &Key, issued: u64) -> ApiResult<String> {
    let subject = format!(
        "{}.{}",
        config
            .account
            .split('.')
            .next()
            .unwrap_or("")
            .to_uppercase(),
        config.user.to_uppercase()
    );
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = json!({"iss":format!("{subject}.{}",key.fingerprint),"sub":subject,"iat":issued,"exp":issued+55*60});
    let unsigned = format!("{header}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
    let mut signer = Signer::new(MessageDigest::sha256(), &key.key).map_err(|_| key_error())?;
    signer
        .update(unsigned.as_bytes())
        .map_err(|_| key_error())?;
    Ok(format!(
        "{unsigned}.{}",
        URL_SAFE_NO_PAD.encode(signer.sign_to_vec().map_err(|_| key_error())?)
    ))
}
impl Auth {
    pub fn new(config: SnowflakeConfig) -> Self {
        Self {
            config,
            cache: Mutex::new(Cache {
                key: None,
                token: None,
            }),
        }
    }
    /// Validate inline credentials before replacing a working client. External
    /// secret references stay lazy, exactly as they are at initial startup.
    pub(super) fn check_local(&self) -> ApiResult<()> {
        let pem = self.config.private_key.trim();
        if !pem.starts_with("op://") {
            load_key(pem, &self.config.passphrase)?;
        }
        Ok(())
    }
    pub async fn token(&self) -> ApiResult<String> {
        self.at(SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs())
            .await
    }
    async fn at(&self, issued: u64) -> ApiResult<String> {
        if self.config.account.is_empty()
            || self.config.user.is_empty()
            || self.config.private_key.trim().is_empty()
        {
            return Err(ApiError::new(503,"Укажите SNOWFLAKE_ACCOUNT, SNOWFLAKE_USER и SNOWFLAKE_PRIVATE_KEY в web/.env.local."));
        }
        let mut cache = self.cache.lock().await;
        if let Some((token, expiry)) = &cache.token {
            if *expiry > issued + 60 {
                return Ok(token.clone());
            }
        }
        if cache.key.is_none() {
            let pem = read_secret(&self.config.private_key).await?;
            let passphrase = read_secret(&self.config.passphrase).await?;
            cache.key = Some(load_key(&pem, &passphrase)?);
        }
        let token = sign(&self.config, cache.key.as_ref().unwrap(), issued)?;
        cache.token = Some((token.clone(), issued + 55 * 60));
        Ok(token)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn jwt_verifies_and_refreshes_with_plain_escaped_and_encrypted_keys() {
        let key = PKey::from_rsa(openssl::rsa::Rsa::generate(2048).unwrap()).unwrap();
        let plain = String::from_utf8(key.private_key_to_pem_pkcs8().unwrap()).unwrap();
        let encrypted = String::from_utf8(
            key.private_key_to_pem_pkcs8_passphrase(
                openssl::symm::Cipher::aes_256_cbc(),
                b"password",
            )
            .unwrap(),
        )
        .unwrap();
        for (pem, password) in [
            (plain.clone(), ""),
            (plain.replace('\n', "\\n"), ""),
            (encrypted, "password"),
        ] {
            let auth = Auth::new(SnowflakeConfig {
                account: "xy12345.us-east-1".into(),
                user: "reader".into(),
                private_key: pem,
                passphrase: password.into(),
                ..Default::default()
            });
            let token = auth.at(1000).await.unwrap();
            assert_eq!(auth.at(1001).await.unwrap(), token);
            assert_ne!(auth.at(4300).await.unwrap(), token);
            let parts: Vec<_> = token.split('.').collect();
            let claims: Value =
                serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
            assert_eq!(claims["sub"], "XY12345.READER");
            assert_eq!(claims["exp"], 4300);
            let mut verifier = openssl::sign::Verifier::new(MessageDigest::sha256(), &key).unwrap();
            verifier
                .update(format!("{}.{}", parts[0], parts[1]).as_bytes())
                .unwrap();
            assert!(verifier
                .verify(&URL_SAFE_NO_PAD.decode(parts[2]).unwrap())
                .unwrap());
        }
    }
    #[test]
    fn selects_only_requested_secret_and_sanitizes_errors() {
        assert_eq!(selected_field(&["v".into(),"i".into(),"s".into(),"key".into()],&json!({"fields":[{"id":"key","section":{"label":"s"},"value":"selected"},{"id":"other","value":"unrelated"}]})).unwrap(),"selected");
        assert!(!load_key("PRIVATE SECRET", "")
            .err()
            .unwrap()
            .message
            .contains("PRIVATE SECRET"));
    }
}
