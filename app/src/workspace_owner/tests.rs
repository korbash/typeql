use super::*;
#[test]
fn client_sends_only_observed_environment_digests_after_peer_verification() {
    use sha2::{Digest, Sha256};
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
        let (names, _) = listener.accept().unwrap();
        assert_eq!(read(&names).unwrap()["method"], "environment_names");
        write(&names, &json!({"result":["OBSERVED","ABSENT"]})).unwrap();
        let (script, _) = listener.accept().unwrap();
        let request = read(&script).unwrap();
        assert_eq!(request["method"], "script");
        assert_eq!(
            request["params"]["environment"],
            json!({"hashes":{"OBSERVED":format!("{:x}",Sha256::digest(b"private-value")),"ABSENT":null}})
        );
        assert!(!request.to_string().contains("unused-secret"));
        write(&script, &json!({"result":7})).unwrap();
        let (engine, _) = listener.accept().unwrap();
        assert_eq!(read(&engine).unwrap()["method"], "connect");
        write(&engine, &json!({"result":{"session":42}})).unwrap();
    });
    let client = Client::connect(&workspace).unwrap();
    let host = crate::engine_host::Host::remote(client.clone());
    assert_eq!(
        host.bind_script_environment(
            1,
            json!({"OBSERVED":"private-value","UNUSED":"unused-secret"})
        )
        .unwrap(),
        7
    );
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
        (read(&client), connection.join())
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
        "local tq=require('typeql');tq.namespace('fixture').edited=tq.Number;return true",
    )
    .unwrap();
    fixture.model.did_save(&path).unwrap();
    let (rebuilt, connection) = request("rebuild");
    connection.unwrap().unwrap();
    assert!(rebuilt.unwrap()["result"]["revision"].as_u64() > baseline["revision"].as_u64());
}
