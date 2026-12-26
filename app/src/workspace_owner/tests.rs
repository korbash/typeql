use super::*;

#[test]
fn publication_reply_requires_a_terminator_even_after_valid_json() {
    for method in ["check", "rebuild", "report", "execute_catalog"] {
        let (reader, mut writer) = Stream::pair().unwrap();
        protocol::write_body(&mut writer, br#"{"result":{}}"#).unwrap();
        drop(writer);
        assert!(read_reply(&reader, method)
            .unwrap_err()
            .contains("disconnected"));
    }
}

#[test]
fn saved_reply_preserves_deep_tuple_inspection() {
    let (reader, writer) = Stream::pair().unwrap();
    let value = (0..150).fold(
        json!({"type": "Integer"}),
        |child, _| json!({"type": "Product", "left": child, "right": {"type": "Integer"}}),
    );
    let reply = json!({"result": {"inspection": value}});
    let expected = reply.clone();
    let sent = std::thread::spawn(move || write_reply(&writer, "execute_saved", &reply));
    assert_eq!(read_reply(&reader, "execute_saved").unwrap(), expected);
    sent.join().unwrap().unwrap();
}

#[test]
fn oversized_saved_reply_reports_the_view_and_keeps_the_connection() {
    let (reader, writer) = Stream::pair().unwrap();
    let oversized = json!({"result":{"kind":"explorer","value":{
        "inspection":{"scope":{"path":"report.lua"}},
        "sql":"x".repeat(protocol::MAX_MESSAGE_BYTES)
    }}});
    let (next, acknowledge) = std::sync::mpsc::channel();
    let sent = std::thread::spawn(move || {
        write_reply(&writer, "execute_saved", &oversized)?;
        acknowledge.recv().map_err(|error| error.to_string())?;
        write_reply(&writer, "execute_saved", &json!({"result":"another view"}))
    });
    let failure = operation_result(read_reply(&reader, "execute_saved").unwrap()).unwrap_err();
    assert_eq!(failure.reason, FailureReason::ResourceLimit);
    assert!(failure.message.contains("saved view report.lua"));
    next.send(()).unwrap();
    let next = operation_result(read_reply(&reader, "execute_saved").unwrap()).unwrap();
    assert_eq!(next, "another view");
    sent.join().unwrap().unwrap();
}

#[test]
fn client_sends_no_environment_after_peer_verification() {
    let root = std::env::temp_dir().join(format!("typeql-owner-wire-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("typeql.json"), "{}").unwrap();
    let workspace = Workspace::load(&root).unwrap();
    let directory = root.join(".typeql");
    local_transport::private_directory(&directory).unwrap();
    let lock = private_file(&directory.join("workspace-owner.lock")).unwrap();
    lock.lock().unwrap();
    let address = socket_address(&directory).unwrap();
    let listener = Listener::bind(&address).unwrap();
    fs::write(
        directory.join("workspace-owner.json"),
        json!({"address":address,"token":"test-capability","pid":std::process::id()}).to_string(),
    )
    .unwrap();
    let server = std::thread::spawn(move || {
        let (hold, _) = listener.accept().unwrap();
        #[cfg(target_os = "linux")]
        assert!(local_transport::verify(&hold, std::process::id().wrapping_add(1)).is_err());
        let request = read(&hold).unwrap();
        assert_eq!(request["method"], "hold");
        assert!(request.get("environment").is_none());
        write(&hold, &json!({"result":"client-context"})).unwrap();
        let (script, _) = listener.accept().unwrap();
        let request = read(&script).unwrap();
        assert_eq!(request["method"], "script");
        // Model code reads no environment (semantics §3.3): a script session
        // sends only its session.
        assert_eq!(request["params"], json!({"session":1}));
        write(&script, &json!({"result":7})).unwrap();
        let (engine, _) = listener.accept().unwrap();
        assert_eq!(read(&engine).unwrap()["method"], "connect");
        write(&engine, &json!({"result":{"session":42}})).unwrap();
    });
    let client = Client::connect(&workspace).unwrap();
    let host = crate::engine_host::Host::remote(client.clone());
    assert_eq!(host.bind_script(1).unwrap(), 7);
    let endpoint = client.endpoint().unwrap();
    assert_eq!(endpoint.session, 42);
    assert_eq!(endpoint.stream.read_timeout().unwrap(), None);
    assert_eq!(endpoint.stream.write_timeout().unwrap(), None);
    drop(host);
    server.join().unwrap();
    drop(lock);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn panicking_owner_handler_does_not_stop_later_requests_or_rebuilds() {
    let fixture = crate::model_builder::tests::Fixture::new();
    let workspace = Workspace::load(&fixture.root).unwrap();
    let baseline = fixture.model.rebuild(|| false).unwrap();
    let owners: Owners = Default::default();
    owners
        .lock()
        .unwrap()
        .insert("test-client".into(), Context::default());
    let service = Arc::new(Service::default());
    let request = |method: &str| {
        let (client, server) = Stream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        write(
            &client,
            &json!({
                "token":"test-token", "compatibility":compatibility(&workspace),
                "owner":"test-client", "method":method
            }),
        )
        .unwrap();
        let (workspace, model, owners, service) = (
            workspace.clone(),
            fixture.model.clone(),
            owners.clone(),
            service.clone(),
        );
        let connection = std::thread::spawn(move || {
            handle(server, "test-token", &workspace, model, owners, service)
        });
        (read_reply(&client, method), connection.join())
    };
    service
        .panic_in_request
        .store(true, std::sync::atomic::Ordering::Release);
    let (failed, connection) = request("wait");
    assert!(!service
        .panic_in_request
        .load(std::sync::atomic::Ordering::Acquire));
    let (report, report_connection) = request("report");
    report_connection.unwrap().unwrap();
    connection.unwrap().unwrap();
    let failure = operation_result(failed.unwrap()).unwrap_err();
    assert_eq!(failure.reason, crate::saved::FailureReason::Internal);
    assert_eq!(
        failure.message,
        "Owner request panicked: injected owner request panic"
    );
    assert_eq!(report.unwrap()["result"]["revision"], baseline["revision"]);

    let path = fixture.root.join("project.lua");
    fs::write(
        &path,
        "tq.namespace('fixture').edited=tq.Number;return true",
    )
    .unwrap();
    fixture.model.did_save(&path).unwrap();
    let (rebuilt, connection) = request("rebuild");
    connection.unwrap().unwrap();
    assert!(rebuilt.unwrap()["result"]["revision"].as_u64() > baseline["revision"].as_u64());
}

#[test]
fn a_client_waits_for_a_live_owner_that_is_still_opening_the_model() {
    let (client, mut owner) = Stream::pair().unwrap();
    let answer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        write(&owner, &json!({"result":"context"})).unwrap();
        // Keep the peer open until the client has read the answer.
        let _ = owner.read(&mut [0]);
    });
    let mut notices = Vec::new();
    await_owner(
        &client,
        7,
        Duration::from_secs(30),
        Duration::from_millis(50),
        |waited| notices.push(waited),
    )
    .unwrap();
    // The wait reported its progress and left the stream blocking again.
    assert!(notices.len() >= 2, "{notices:?}");
    assert!(notices.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(result(read(&client).unwrap()).unwrap(), json!("context"));
    drop(client);
    answer.join().unwrap();
}

#[test]
fn a_client_reports_an_owner_that_exits_or_never_opens_the_model() {
    let (client, owner) = Stream::pair().unwrap();
    let limit = await_owner(
        &client,
        7,
        Duration::from_millis(80),
        Duration::from_secs(1),
        |_| panic!("no notice before the limit"),
    )
    .unwrap_err();
    assert!(limit.contains("owner 7 did not open the model"), "{limit}");
    assert!(limit.contains("workspace-owner.log"), "{limit}");
    drop(owner);
    let exited = await_owner(
        &client,
        7,
        Duration::from_secs(30),
        Duration::from_secs(1),
        |_| {},
    )
    .unwrap_err();
    assert!(exited.contains("exited during startup"), "{exited}");
}
