use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, Write};
#[derive(Clone, Deserialize, Serialize)]
pub struct Explorer {
    pub url: String,
    pub directory: String,
}
pub fn read_message(input: &mut impl BufRead) -> Result<Option<Value>, String> {
    let mut content_length = None;
    loop {
        let mut line = String::new();
        let count = input
            .read_line(&mut line)
            .map_err(|failure| failure.to_string())?;
        if count == 0 {
            return Ok(None);
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            content_length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|failure| failure.to_string())?,
            );
        }
    }
    let length = content_length.ok_or_else(|| "missing Content-Length header".to_string())?;
    let mut body = vec![0; length];
    input
        .read_exact(&mut body)
        .map_err(|failure| failure.to_string())?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|failure| failure.to_string())
}

pub fn write_message(output: &mut impl Write, message: &Value) -> Result<(), String> {
    let body = serde_json::to_vec(message).map_err(|failure| failure.to_string())?;
    write!(output, "Content-Length: {}\r\n\r\n", body.len())
        .map_err(|failure| failure.to_string())?;
    output
        .write_all(&body)
        .map_err(|failure| failure.to_string())?;
    output.flush().map_err(|failure| failure.to_string())
}
