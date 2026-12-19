use super::*;
use std::time::Instant;

fn run(
    script: &str,
    request: &str,
    timeout: Duration,
    reply_bytes: usize,
) -> Result<(Vec<u8>, ExitStatus), Failure> {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    exchange(
        command,
        &request,
        Limits {
            timeout,
            reply_bytes,
        },
    )
}

#[test]
fn a_blocked_stdin_silent_stdout_and_a_hung_wait_all_use_the_deadline() {
    for (script, n) in [
        ("exec sleep 30", 2 * 1024 * 1024),
        ("cat >/dev/null; exec sleep 30", 0),
        ("cat >/dev/null; printf ok; exec 1>&-; exec sleep 30", 0),
        ("cat >/dev/null; sleep 30 & exit 0", 0),
    ] {
        let start = Instant::now();
        assert_eq!(
            run(script, &"x".repeat(n), Duration::from_millis(300), 100).unwrap_err(),
            Failure::TimedOut,
            "{script}"
        );
        assert!(start.elapsed() < Duration::from_secs(8), "{script}");
    }
}

#[test]
fn excess_output_cancels_the_writer_even_when_the_child_retains_both_pipes() {
    let result = run(
        "printf '123456789'; exec sleep 30",
        &"x".repeat(2 * 1024 * 1024),
        Duration::from_secs(10),
        8,
    );
    assert_eq!(result.unwrap_err(), Failure::Oversized);
}

#[tokio::test]
async fn full_duplex_under_a_runtime_preserves_the_request_and_the_exact_reply_limit() {
    let request = "q".repeat(512 * 1024);
    let len = request.len() + 2;
    let (reply, status) = run(
        "head -c 262144 /dev/zero; cat",
        &request,
        Duration::from_secs(10),
        262144 + len,
    )
    .unwrap();
    assert!(status.success());
    assert_eq!(&reply[262144..], serde_json::to_vec(&request).unwrap());
}

#[test]
fn an_explicit_nonzero_exit_keeps_the_protocol_message_without_driver_logs() {
    let (reply, status) = run(
        "cat >/dev/null; printf private >&2; printf rejection; exit 9",
        "request",
        Duration::from_secs(5),
        100,
    )
    .unwrap();
    assert_eq!(status.code(), Some(9));
    assert_eq!(reply, b"rejection");
    assert_eq!(
        exchange(
            Command::new(""),
            &0,
            Limits {
                timeout: Duration::from_secs(1),
                reply_bytes: 10
            }
        )
        .unwrap_err(),
        Failure::Start
    );
}
