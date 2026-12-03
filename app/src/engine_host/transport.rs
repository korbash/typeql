use super::Message;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc as channel,
};
use typeql_core::{lua_boundary::LuaRequest, CoreError};
use typeql_protocol::engine::{self, Call, Reply};

pub(super) struct IncomingCall {
    pub(super) session: u64,
    pub(super) engine: u64,
    pub(super) notification: bool,
    pub(super) label: String,
    pub(super) request: Result<IncomingRequest, CoreError>,
}

pub(super) enum IncomingRequest {
    Transport(TransportRequest),
    Lua(LuaRequest),
}

#[derive(serde::Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum TransportRequest {
    Handshake {
        version: u32,
        engine_hash: String,
    },
    ModuleExecuting {
        name: String,
        path: Option<String>,
    },
    ModuleFinished {
        name: String,
        path: Option<String>,
        #[serde(default)]
        conservative: Vec<String>,
        success: Option<bool>,
        failure: Option<ModuleExecutionFailure>,
    },
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ModuleExecutionFailure {
    pub(super) path: String,
    pub(super) message: String,
}

impl From<Call> for IncomingCall {
    fn from(call: Call) -> Self {
        let Call {
            session,
            engine,
            notification,
            mut call,
        } = call;
        let label = format!(
            "{}:{}",
            call["operation"].as_str().unwrap_or(""),
            call["method"].as_str().unwrap_or("")
        );
        let request = if call["operation"] == "transport" {
            call.as_object_mut().unwrap().remove("operation");
            serde_json::from_value(call).map(IncomingRequest::Transport)
        } else {
            serde_json::from_value(call).map(IncomingRequest::Lua)
        }
        .map_err(|error| CoreError::Invalid(error.to_string()));
        Self {
            session,
            engine,
            notification,
            label,
            request,
        }
    }
}

async fn frame(input: &mut (impl AsyncRead + Unpin)) -> Result<Option<Vec<Call>>, String> {
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if input.read(&mut byte).await.map_err(|e| e.to_string())? == 0 {
            return if header.is_empty() {
                Ok(None)
            } else {
                Err("truncated engine header".into())
            };
        }
        header.push(byte[0]);
        if header.len() > 8192 {
            return Err("engine header too large".into());
        }
        if header.ends_with(b"\r\n\r\n") || header.ends_with(b"\n\n") {
            break;
        }
    }
    let text = std::str::from_utf8(&header).map_err(|e| e.to_string())?;
    let mut length = None;
    for line in text.lines() {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("Content-Length") {
                if length.is_some() {
                    return Err("duplicate Content-Length header".into());
                }
                length = Some(value.trim().parse::<usize>().map_err(|e| e.to_string())?);
            }
        }
    }
    let length = length.ok_or("missing Content-Length header")?;
    if length > crate::protocol::MAX_MESSAGE_BYTES {
        return Err("engine body too large".into());
    }
    let mut body = vec![0; length];
    input
        .read_exact(&mut body)
        .await
        .map_err(|e| e.to_string())?;
    engine::decode(&body).map(Some)
}
pub(super) async fn connection(
    stream: impl AsyncRead + AsyncWrite + Unpin + 'static,
    session: u64,
    sender: channel::UnboundedSender<Message>,
) {
    let (input, mut output) = tokio::io::split(stream);
    let mut input = tokio::io::BufReader::new(input);
    let (responses, mut receive) =
        channel::unbounded_channel::<(Vec<bool>, tokio::sync::oneshot::Receiver<Vec<Reply>>)>();
    let (closed, mut closure) = tokio::sync::oneshot::channel();
    let writer = tokio::task::spawn_local(async move {
        while let Some((notifications, response)) = receive.recv().await {
            let Ok(response) = response.await else {
                break;
            };
            let response: Vec<_> = response
                .into_iter()
                .zip(notifications)
                .filter_map(|(reply, notification)| (!notification).then_some(reply))
                .collect();
            if response.is_empty() {
                continue;
            }
            let mut bytes = Vec::new();
            if engine::write(&mut bytes, &response).is_err() {
                bytes.clear();
                let failures: Vec<_> = response
                    .iter()
                    .map(|_| {
                        Reply::failure("resource-limit", "engine response exceeds frame limit", 0)
                    })
                    .collect();
                if engine::write(&mut bytes, &failures).is_err() {
                    break;
                }
            }
            if output.write_all(&bytes).await.is_err() {
                break;
            }
        }
        let _ = output.shutdown().await;
        let _ = closed.send(());
    });
    loop {
        let framed = tokio::select! {result=frame(&mut input)=>result,_=&mut closure=>break};
        let Ok(Some(calls)) = framed else {
            break;
        };
        let (answer, result) = tokio::sync::oneshot::channel();
        let notifications = calls.iter().map(|call| call.notification).collect();
        if sender
            .send(Message::Batch(
                session,
                calls.into_iter().map(IncomingCall::from).collect(),
                answer,
            ))
            .is_err()
            || responses.send((notifications, result)).is_err()
        {
            break;
        }
    }
    let _ = sender.send(Message::Disconnect(session));
    writer.abort();
}
