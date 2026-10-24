use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, Write};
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
    let mut content_length = None;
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
        if let Some((name, value)) = line
            .split_once(':')
            .filter(|(name, _)| name.eq_ignore_ascii_case("Content-Length"))
        {
            let _ = name;
            if content_length.is_some() {
                return Err("duplicate Content-Length header".into());
            }
            content_length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|failure| failure.to_string())?,
            );
        }
    }
    let length = content_length.ok_or_else(|| "missing Content-Length header".to_string())?;
    if length > MAX_MESSAGE_BYTES {
        return Err("message body too large".into());
    }
    let mut body = vec![0; length];
    input
        .read_exact(&mut body)
        .map_err(|failure| failure.to_string())?;
    decode(&body).map(Some)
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
