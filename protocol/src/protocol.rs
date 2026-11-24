use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, Write};
/// A saved immutable Cell selected through one exact public Name.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SavedAddress {
    pub cell: String,
    pub namespace: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}
impl SavedAddress {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let address: Self = serde_json::from_value(value.clone())
            .map_err(|_| "Некорректная ссылка на сохранённое имя".to_owned())?;
        address.validate()?;
        Ok(address)
    }
    pub fn validate(&self) -> Result<(), String> {
        const INVALID: &str = "Некорректная ссылка на сохранённое имя";
        if self.cell.len() != 64
            || !self
                .cell
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            || self.namespace.starts_with('@')
            || self.domain.as_ref().is_some_and(|domain| {
                domain.is_empty() || domain.len() > 4096 || domain.chars().any(char::is_control)
            })
            || [&self.namespace, &self.name]
                .iter()
                .any(|s| s.is_empty() || s.len() > 2048 || s.chars().any(char::is_control))
        {
            return Err(INVALID.into());
        }

        // Keep the limit on the historical JSON address carried by the URL.
        // The allowed characters need escaping only for quotes and backslashes.
        let escaped_len =
            |s: &str| s.len() + s.bytes().filter(|c| matches!(c, b'"' | b'\\')).count();
        let length = r#"{"cell":"","namespace":"","name":""}"#.len()
            + self.cell.len()
            + escaped_len(&self.namespace)
            + escaped_len(&self.name)
            + self
                .domain
                .as_ref()
                .map_or(0, |domain| r#","domain":"""#.len() + escaped_len(domain));
        if length > 6000 {
            return Err(INVALID.into());
        }
        Ok(())
    }
    pub fn url(&self) -> String {
        format!(
            "/c/{}",
            serde_json::to_vec(self)
                .unwrap()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        )
    }
}
#[derive(Deserialize, Serialize)]
pub struct SavedSource {
    pub source_hash: Option<String>,
    pub syntax: Vec<crate::lua::SyntaxError>,
    pub model: bool,
    pub revision: u64,
}

pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 8 * 1024;
#[derive(Clone, Deserialize, Serialize)]
pub struct Explorer {
    pub url: String,
    pub directory: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
}
impl Explorer {
    pub fn browser_url(&self) -> String {
        self.browser_link("/")
    }
    pub fn browser_link(&self, path: &str) -> String {
        format!(
            "{}{}{}",
            self.url.trim_end_matches('/'),
            path,
            self.access_token
                .as_ref()
                .map(|token| format!("#typeql-token={token}"))
                .unwrap_or_default()
        )
    }
}
pub fn read_message(input: &mut impl BufRead) -> Result<Option<Value>, String> {
    read_frame(input)
}
/// One JSON-RPC frame from a peer that may send malformed messages.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    Message(Value),
    /// The frame ended where expected, but its length or JSON body is
    /// invalid. The stream remains synchronized and the server answers with
    /// a JSON-RPC parse error.
    Malformed(String),
}
/// Reads the next frame. `Err` is a transport failure after which framing
/// cannot continue (end of input inside a frame, oversized frame, I/O error).
pub fn read_incoming(input: &mut impl BufRead) -> Result<Option<Incoming>, String> {
    let length = match read_header(input)? {
        None => return Ok(None),
        Some(Ok(length)) => length,
        Some(Err(failure)) => return Ok(Some(Incoming::Malformed(failure))),
    };
    let body = read_body(input, length)?;
    Ok(Some(match serde_json::from_slice(&body) {
        Ok(message) => Incoming::Message(message),
        Err(failure) => Incoming::Malformed(failure.to_string()),
    }))
}
pub fn read_frame<T: serde::de::DeserializeOwned>(
    input: &mut impl BufRead,
) -> Result<Option<T>, String> {
    read_frame_with(input, |body| {
        serde_json::from_slice(body).map_err(|e| e.to_string())
    })
}
pub fn read_frame_with<T>(
    input: &mut impl BufRead,
    decode: impl FnOnce(&[u8]) -> Result<T, String>,
) -> Result<Option<T>, String> {
    let Some(length) = read_header(input)? else {
        return Ok(None);
    };
    decode(&read_body(input, length?)?).map(Some)
}
/// Reads a complete header block. The inner error is a header that ended
/// normally but has no valid Content-Length; no body byte was consumed.
fn read_header(input: &mut impl BufRead) -> Result<Option<Result<usize, String>>, String> {
    let mut content_length: Option<Result<usize, String>> = None;
    let mut header_bytes = 0;
    loop {
        let mut line = String::new();
        let count = std::io::Read::take(&mut *input, (MAX_HEADER_BYTES + 1 - header_bytes) as u64)
            .read_line(&mut line)
            .map_err(|failure| failure.to_string())?;
        if count == 0 {
            return if header_bytes == 0 {
                Ok(None)
            } else {
                Err("truncated message header".into())
            };
        }
        header_bytes += count;
        if header_bytes > MAX_HEADER_BYTES {
            return Err("message header too large".into());
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((_, value)) = line
            .split_once(':')
            .filter(|(name, _)| name.eq_ignore_ascii_case("Content-Length"))
        {
            content_length = Some(if content_length.is_some() {
                Err("duplicate Content-Length header".into())
            } else {
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| format!("invalid Content-Length header {:?}", value.trim()))
            });
        }
    }
    Ok(Some(content_length.unwrap_or_else(|| {
        Err("missing Content-Length header".to_string())
    })))
}
fn read_body(input: &mut impl BufRead, length: usize) -> Result<Vec<u8>, String> {
    if length > MAX_MESSAGE_BYTES {
        return Err("message body too large".into());
    }
    let mut body = vec![0; length];
    input
        .read_exact(&mut body)
        .map_err(|failure| failure.to_string())?;
    Ok(body)
}

pub fn write_message(output: &mut impl Write, message: &Value) -> Result<(), String> {
    write_frame(output, message)
}
pub fn write_frame(output: &mut impl Write, message: &impl Serialize) -> Result<(), String> {
    let body = serde_json::to_vec(message).map_err(|failure| failure.to_string())?;
    write_body(output, &body)
}
pub fn write_body(output: &mut impl Write, body: &[u8]) -> Result<(), String> {
    if body.len() > MAX_MESSAGE_BYTES {
        return Err("message body too large".into());
    }
    write!(output, "Content-Length: {}\r\n\r\n", body.len())
        .map_err(|failure| failure.to_string())?;
    output
        .write_all(body)
        .map_err(|failure| failure.to_string())?;
    output.flush().map_err(|failure| failure.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing_rejects_oversized_and_truncated_messages_before_allocating() {
        for frame in [
            format!("Content-Length: {}\r\n\r\n", MAX_MESSAGE_BYTES + 1),
            "Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}".into(),
            "Content-Length: 2\r\n".into(),
            "Content-Length: 2\r\n\r\n{".into(),
            "X".repeat(MAX_HEADER_BYTES + 1),
        ] {
            assert!(read_message(&mut frame.as_bytes()).is_err());
        }
        assert!(read_message(&mut &b""[..]).unwrap().is_none());
        assert_eq!(
            read_message(&mut &b"content-length: 2\r\n\r\n{}"[..]).unwrap(),
            Some(serde_json::json!({}))
        );
    }
}

#[cfg(test)]
mod saved_address_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn saved_address_requires_explicit_cell_and_one_name() {
        let value =
            json!({"cell":"ab".repeat(32),"namespace":"file:reports/users","name":"платёж"});
        let address = SavedAddress::parse(&value).unwrap();
        crate::contract::validate("SavedAddress", &value).unwrap();
        let bytes = address.url()[3..]
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            SavedAddress::parse(&serde_json::from_slice::<Value>(&bytes).unwrap()).unwrap(),
            address
        );
        for bad in [
            json!({"cell":12,"namespace":"a","name":"b"}),
            json!({"cell":"AB".repeat(32),"namespace":"a","name":"b"}),
            json!({"cell":"ab".repeat(32),"namespace":"@internal","name":"b"}),
            json!({"cell":"ab".repeat(32),"namespace":"a","name":""}),
            json!({"cell":"ab".repeat(32),"namespace":"a","name":"b","path":"other"}),
        ] {
            assert!(SavedAddress::parse(&bad).is_err());
        }
    }
    #[test]
    fn saved_address_keeps_the_exact_metric_domain_in_the_wire_contract() {
        let object = json!({"cell":"ab".repeat(32),"namespace":"sample","name":"value"});
        let base = SavedAddress::parse(&object).unwrap();
        assert!(base.domain.is_none());
        assert!(serde_json::to_value(&base).unwrap().get("domain").is_none());
        for domain in ["first-domain", "second-domain"] {
            let mut metric = object.clone();
            metric["domain"] = json!(domain);
            crate::contract::validate("SavedAddress", &metric).unwrap();
            let address = SavedAddress::parse(&metric).unwrap();
            assert_ne!(base.url(), address.url());
            let bytes = address.url()[3..]
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), metric);
            assert_eq!(
                SavedAddress::parse(&metric).unwrap().domain.as_deref(),
                Some(domain)
            );
        }
    }
}
