//! A single request per adapter process. The protocol caller owns retries.
//! Drive the pipes outside any CLI or server Tokio runtime, under one deadline.
use std::{
    io::{self, BufWriter, Write},
    process::{Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
};

#[cfg(all(test, unix))]
mod tests;

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub timeout: Duration,
    pub reply_bytes: usize,
}

impl Limits {
    pub fn configured(key: &str, default_seconds: u64, reply_bytes: usize) -> Result<Self, String> {
        let seconds = match std::env::var_os(key) {
            None => default_seconds,
            Some(value) => value
                .to_str()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|&v| v > 0 && Instant::now().checked_add(Duration::from_secs(v)).is_some())
                .ok_or_else(|| format!("{key} must be a positive timeout in seconds"))?,
        };
        Ok(Self {
            timeout: Duration::from_secs(seconds),
            reply_bytes,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Failure {
    Start,
    Interrupted,
    TimedOut,
    Oversized,
}

impl Failure {
    pub fn message(self, kind: &str) -> String {
        match self {
            Self::Start => format!("cannot start {kind} adapter"),
            Self::Interrupted => format!("{kind} adapter exchange interrupted"),
            Self::TimedOut => format!("{kind} adapter timed out"),
            Self::Oversized => format!("oversized {kind} adapter response"),
        }
    }
}

// A large SQL manifest stays borrowed. Backpressure limits outstanding input
// to two chunks. Dropping the receiver wakes even a blocked serializer.
const CHUNK: usize = 64 * 1024;
struct Input(mpsc::Sender<Vec<u8>>);

impl Write for Input {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = bytes.len().min(CHUNK);
        self.0
            .blocking_send(bytes[..n].to_vec())
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn exchange(
    command: Command,
    request: &(impl serde::Serialize + Sync),
    limits: Limits,
) -> Result<(Vec<u8>, ExitStatus), Failure> {
    let deadline = Instant::now()
        .checked_add(limits.timeout)
        .ok_or(Failure::Start)?;
    let (tx, rx) = mpsc::channel(2);
    thread::scope(|scope| {
        let writer = thread::Builder::new()
            .spawn_scoped(scope, move || {
                let mut input = BufWriter::with_capacity(CHUNK, Input(tx));
                serde_json::to_writer(&mut input, request).is_ok() && input.flush().is_ok()
            })
            .map_err(|_| Failure::Start)?;
        let result = thread::Builder::new()
            .spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| Failure::Start)?
                    .block_on(communicate(command, rx, deadline, limits.reply_bytes))
            })
            .map_err(|_| Failure::Start)?
            .join();
        let encoded = writer.join().unwrap_or(false);
        let (bytes, status) = result.map_err(|_| Failure::Interrupted)??;
        if !encoded && status.success() {
            return Err(Failure::Interrupted);
        }
        Ok((bytes, status))
    })
}

async fn communicate(
    command: Command,
    mut input: mpsc::Receiver<Vec<u8>>,
    deadline: Instant,
    reply_bytes: usize,
) -> Result<(Vec<u8>, ExitStatus), Failure> {
    let mut command = tokio::process::Command::from(command);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().map_err(|_| Failure::Start)?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let operation = async {
        let send = async move {
            while let Some(bytes) = input.recv().await {
                // An early rejection may still have a useful status and reply.
                if stdin.write_all(&bytes).await.is_err() {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        let read = async move {
            let mut bytes = Vec::new();
            stdout
                .take(reply_bytes as u64 + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| Failure::Interrupted)?;
            if bytes.len() > reply_bytes {
                return Err(Failure::Oversized);
            }
            Ok(bytes)
        };
        let (sent, bytes) = tokio::try_join!(send, read)?;
        let status = child.wait().await.map_err(|_| Failure::Interrupted)?;
        if !sent && status.success() {
            return Err(Failure::Interrupted);
        }
        Ok((bytes, status))
    };
    let result = tokio::time::timeout_at(deadline.into(), operation)
        .await
        .unwrap_or(Err(Failure::TimedOut));
    if result.is_err() {
        #[cfg(unix)]
        if let Some(pid) = child.id() {
            // SAFETY: this child is still unreaped and owns the process group.
            // A descendant can keep either descriptor open after its parent exits.
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
        let _ = child.kill().await;
    }
    result
}
