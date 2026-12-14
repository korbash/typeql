//! Bound a whole batch of CLI commands, including EOF on both output pipes.
use std::{
    io,
    process::{Command, Output, Stdio},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt};

async fn read(mut pipe: impl AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipe.read_to_end(&mut bytes).await?;
    Ok(bytes)
}

pub(super) fn run<const N: usize>(
    commands: [Command; N],
    args: &[&str],
    limit: Duration,
) -> io::Result<[Output; N]> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        let mut children = Vec::new();
        let result = tokio::time::timeout(limit, async {
            // Start every process and both readers before waiting for any exit.
            // A rebuild report can exceed the pipe capacity before the CLI exits.
            for command in commands {
                let mut child = tokio::process::Command::from(command)
                    .args(args)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()?;
                let stdout = tokio::spawn(read(child.stdout.take().unwrap()));
                let stderr = tokio::spawn(read(child.stderr.take().unwrap()));
                children.push((child, stdout, stderr));
            }
            let mut outputs = Vec::new();
            for (child, stdout, stderr) in &mut children {
                outputs.push(Output {
                    status: child.wait().await?,
                    stdout: stdout.await??,
                    stderr: stderr.await??,
                });
            }
            Ok(outputs.try_into().unwrap())
        })
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));

        if result.is_err() {
            for (child, stdout, stderr) in &mut children {
                stdout.abort();
                stderr.abort();
                // Tokio's kill waits for exit only after a successful signal.
                if let Err(error) = child.kill().await {
                    if !matches!(child.try_wait(), Ok(Some(_))) {
                        eprintln!("Failed to reap test CLI {:?}: {error}", child.id());
                    }
                }
            }
        }
        result
    });
    // A descendant can outlive the command and keep an inherited pipe open.
    runtime.shutdown_background();
    result
}

#[test]
fn captures_large_output_on_both_pipes() {
    use std::io::Write;
    const CHILD: &str = "TYPEQL_TEST_LARGE_PIPE_OUTPUT";
    const SIZE: usize = 1024 * 1024;
    if std::env::var_os(CHILD).is_some() {
        io::stdout().write_all(&vec![0; SIZE]).unwrap();
        io::stderr().write_all(&vec![0; SIZE]).unwrap();
        return;
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.env(CHILD, "1");
    let [output] = run(
        [command],
        &[
            "--exact",
            "cli_output::captures_large_output_on_both_pipes",
            "--nocapture",
        ],
        Duration::from_secs(10),
    )
    .unwrap();
    assert!(output.status.success());
    // The test harness itself also prints a header and summary.
    for stream in [&output.stdout, &output.stderr] {
        assert_eq!(stream.iter().filter(|&&byte| byte == 0).count(), SIZE);
    }
}
