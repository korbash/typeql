use serde_json::{json, Value};
use std::{
    fs,
    io::BufReader,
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
        json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
    )
    .unwrap();
    fs::write(root.join("demo/model.lua"), "local f=assert(io.open('running','w')); f:write('x'); f:close(); local last=os.clock();while true do if os.clock()-last>0.05 then local tick=assert(io.open('heartbeat','w'));tick:write(os.clock());tick:close();last=os.clock() end end").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .arg("--stdio")
        .current_dir(&root)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env("TYPEQL_LSP_TRUST_PROJECT", "1")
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
            if !reply["id"].is_number() {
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
        let deadline = Instant::now() + Duration::from_secs(10);
        while !root.join("running").exists() {
            assert!(Instant::now() < deadline, "worker did not start user code");
            std::thread::sleep(Duration::from_millis(10));
        }
        write_message(
            &mut input,
            &json!({"id":3,"method":"typeql/explorer","params":params}),
        )
        .unwrap();
        write_message(
            &mut input,
            &json!({"method":"$/cancelRequest","params":{"id":3}}),
        )
        .unwrap();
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
        assert!(cancelled.contains(&json!(2)) && cancelled.contains(&json!(3)));
        // The independent saved builder is still running after both requests
        // were cancelled. A later request waits for it rather than rebuilding.
        write_message(
            &mut input,
            &json!({"id":4,"method":"typeql/explorer","params":params}),
        )
        .unwrap();
        let heartbeat = root.join("heartbeat");
        let before = fs::read(&heartbeat).unwrap_or_default();
        let deadline = Instant::now() + Duration::from_secs(3);
        while fs::read(&heartbeat).unwrap_or_default() == before {
            assert!(
                Instant::now() < deadline,
                "saved builder stopped after request cancellation"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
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
