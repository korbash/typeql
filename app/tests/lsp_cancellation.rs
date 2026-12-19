use crate::executions::{wait_worker_running, worker_units};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
use typeql_lsp::protocol::{read_message, write_message};

#[test]
fn cancellation_and_shutdown_interrupt_busy_workers_and_queued_requests() {
    let root = std::env::temp_dir().join(format!("typeql-cancel-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(root.join("demo")).unwrap();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::write(
        root.join("typeql.json"),
        json!({"library":sdk}).to_string(),
    )
    .unwrap();
    fs::write(
        root.join("demo/model.lua"),
        "local n=0 while true do n=n+1 end",
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .arg("--stdio")
        .current_dir(&root)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env("TYPEQL_EDITOR_BRIDGE", "0")
        .env_remove("TYPEQL_ROOT")
        .env_remove("TYPEQL_STORE_FILE")
        .env_remove("TYPEQL_STORE_INPUTS")
        .env_remove("TYPEQL_STORE_INPUTS_FILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let (sender, replies) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        while let Some(reply) = read_message(&mut output).unwrap() {
            if !reply["id"].is_number() && !reply["id"].is_string() {
                continue;
            }
            if sender.send(reply).is_err() {
                break;
            }
        }
    });
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        write_message(
            &mut input,
            &json!({"id":1,"method":"initialize","params":{}}),
        )
        .unwrap();
        assert_eq!(
            replies.recv_timeout(Duration::from_secs(3)).unwrap()["id"],
            1
        );
        let display = json!({"method":"display","selector":{"path":root.join("demo/model.lua")}});
        let params = json!({"args":["--explorer",display.to_string()]});
        write_message(
            &mut input,
            &json!({"id":2,"method":"typeql/explorer","params":params}),
        )
        .unwrap();
        let started = wait_worker_running(&root, "module", Duration::from_secs(10));
        write_message(
            &mut input,
            &json!({"id":"a","method":"typeql/explorer","params":params}),
        )
        .unwrap();
        // Keep the escaped spelling intact on the wire.
        let cancel = r#"{"method":"$/cancelRequest","params":{"id":"\u0061"}}"#;
        write!(input, "Content-Length: {}\r\n\r\n{cancel}", cancel.len()).unwrap();
        input.flush().unwrap();
        write_message(
            &mut input,
            &json!({"method":"$/cancelRequest","params":{"id":2}}),
        )
        .unwrap();
        let mut cancelled = Vec::new();
        for _ in 0..2 {
            let reply = replies
                .recv_timeout(Duration::from_secs(3))
                .expect("cancellation blocked");
            assert_eq!(reply["error"]["code"], -32800, "{reply}");
            cancelled.push(reply["id"].clone());
        }
        assert!(cancelled.contains(&json!(2)) && cancelled.contains(&json!("a")));
        // Nobody waits for the rebuild any more: the owner interrupts its Lua
        // (semantics §3.3), long before the execution budget would end it.
        let deadline = Instant::now() + Duration::from_secs(3);
        let units = loop {
            let units = worker_units(&root, "module");
            if units.len() > started {
                break units;
            }
            assert!(Instant::now() < deadline, "cancelled rebuild kept running");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(
            units[started - 1..],
            [None, Some("TypeQL request cancelled".to_owned())]
        );
        // A later request starts the interrupted rebuild again.
        write_message(
            &mut input,
            &json!({"id":4,"method":"typeql/explorer","params":params}),
        )
        .unwrap();
        assert_eq!(
            wait_worker_running(&root, "module", Duration::from_secs(10)),
            started + 2
        );
        write_message(
            &mut input,
            &json!({"id":5,"method":"shutdown","params":null}),
        )
        .unwrap();
        loop {
            let reply = replies
                .recv_timeout(Duration::from_secs(3))
                .expect("shutdown blocked");
            if reply["id"] == 5 {
                assert_eq!(reply["result"], Value::Null);
                break;
            }
        }
        write_message(&mut input, &json!({"method":"exit"})).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < deadline, "exit blocked");
            std::thread::sleep(Duration::from_millis(10));
        }
    }));
    if result.is_err() {
        let _ = child.kill();
    }
    drop(input);
    let _ = child.wait();
    let _ = reader.join();
    typeql_lsp::workspace_owner::stop(&typeql_lsp::workspace::Workspace::load(&root).unwrap())
        .unwrap();
    fs::remove_dir_all(root).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}
