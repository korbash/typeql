//! Run Lua construction fixtures with assertions owned by the Rust test process.
use super::*;
use crate::{engine_host::Host, workspace::Workspace};
use std::{fs::File, process::Command};

const TEST: &str = "lua_worker::sdk_specs::sdk_specs";
const CASE: &str = "TYPEQL_RUST_SPEC_CASE";
const MODELS: [&str; 9] = [
    "examples.project",
    "examples.metrics",
    "examples.dimensions.builtin_schema",
    "examples.dimensions.schema",
    "examples.dimensions.storage",
    "examples.dimensions.main",
    "examples.dimensions.builtins",
    "examples.reverse_sources",
    "spec.readings_fixture",
];

#[test]
#[ignore = "SDK fixture runner (invoked by typeql-dev check)"]
fn sdk_specs() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let workspace = Workspace {
        root: sdk.into(),
        library: sdk.into(),
        entrypoint: "project".into(),
    };
    if let Ok(case) = std::env::var(CASE) {
        run_fixture(workspace, &case);
        return;
    }
    // Each fixture runs in a clean process and VM. Require caches and script
    // state therefore cannot hide the construction of any model.
    for case in ["suite", "namespace-expressions", "namespace-error-scopes"]
        .into_iter()
        .chain(MODELS)
    {
        let mut child = Command::new(std::env::current_exe().unwrap());
        workspace.configure(&mut child);
        let status = child
            .env(CASE, case)
            .env("TYPEQL_STORE_FILE", ":memory:")
            .args([
                "--exact",
                TEST,
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .status()
            .unwrap();
        assert!(status.success(), "Lua fixture {case} failed: {status}");
    }
}

fn run_fixture(workspace: Workspace, case: &str) {
    let host = Host::start_owned(workspace.clone()).unwrap();
    let endpoint = host.connect().unwrap();
    let session = endpoint.session;
    let engine = host.bind_script(session).unwrap();
    #[cfg(unix)]
    let file = File::from(std::os::fd::OwnedFd::from(endpoint.stream));
    #[cfg(windows)]
    let file = File::options()
        .read(true)
        .write(true)
        .open(endpoint.pipe)
        .unwrap();
    let transport = Rc::new(RefCell::new(
        Transport::connected(file, session, engine).unwrap(),
    ));
    let vm = Vm::new(transport, false).unwrap();
    install_assertions(&vm, &workspace, host.clone(), session, case).unwrap();
    let mut args = vec!["--run".into()];
    match case {
        "suite" => args.push("spec/run.lua".into()),
        "namespace-expressions" => args.push("spec/namespace_expressions.lua".into()),
        "namespace-error-scopes" => args.push("spec/namespace_error_scopes.lua".into()),
        _ => args.extend(["spec/construct_model.lua".into(), case.into()]),
    }
    assert_eq!(vm.run_script(&args).unwrap(), 0);
    if case.starts_with("examples.") {
        let diagnostics = host.published().unwrap().diagnostics(None).unwrap();
        assert!(diagnostics.is_empty(), "{case}: {diagnostics:?}");
    }
}

fn install_assertions(
    vm: &Vm,
    workspace: &Workspace,
    host: Host,
    session: u64,
    fixture: &str,
) -> mlua::Result<()> {
    let lua = &vm.lua;
    let root = crate::platform::normalized(&workspace.library);
    let native: Table = lua
        .load(
            r#"
        local root = ...
        package.path = root .. '/lua/?.lua;' .. root .. '/lua/?/init.lua;' .. package.path
        return require('typeql.native')
    "#,
        )
        .call(root)?;
    let scopes = Rc::new(RefCell::new(Vec::<Vec<String>>::new()));
    let pending = scopes.clone();
    let emit: Function = native.get("emit")?;
    native.set(
        "emit",
        lua.create_function(move |_, request: Table| {
            if request.get::<Option<String>>("operation")?.as_deref() == Some("module_graph") {
                if let Some(references) = pending.borrow_mut().last_mut() {
                    for record in request.get::<Table>("records")?.sequence_values::<Table>() {
                        if let Some(reference) = record?.get::<Option<String>>("ref")? {
                            references.push(reference);
                        }
                    }
                }
            }
            emit.call::<()>(request)
        })?,
    )?;

    let flush: Function = lua
        .load(
            r#"
        return function()
            local declarations = package.loaded['typeql.runtime.declarations']
            if declarations then declarations.flush() end
        end
    "#,
        )
        .eval()?;
    let probe: Function = lua
        .load(
            r#"
            return function(body)
                local declarations = require('typeql.runtime.declarations')
                local previous = declarations.begin_reads()
                local ok, result = pcall(body)
                if ok then declarations.finish_reads(previous)
                else declarations.cancel_reads(previous) end
                return ok, result
            end
        "#,
        )
        .eval()?;
    let tostring: Function = lua.globals().get("tostring")?;
    let transport = vm.transport.clone();
    lua.globals().set(
        "typeql_spec_raises",
        lua.create_function(move |_, (expected, body, exact): (Option<String>, Function, Option<bool>)| {
            flush.call::<()>(())?;
            scopes.borrow_mut().push(Vec::new());
            let outcome = probe.call::<(bool, LuaValue)>(body);
            let flushed = flush.call::<()>(());
            let references = scopes.borrow_mut().pop().expect("active assertion scope");
            let (ok, failure) = outcome?;
            let failure = if ok {
                flushed?;
                if references.is_empty() {
                    return Err(external("expected callback to fail"));
                }
                // Fence the one-way declaration notifications before reading from
                // Rust. The engine check travels only through the Rust test channel.
                transport
                    .borrow_mut()
                    .exchange(json!({"operation":"storage","method":"stats"}))
                    .map_err(external)?;
                match host.check_spec_references(session, references) {
                    Ok(()) => return Err(external("expected callback to fail")),
                    Err(error) if error.code() != "invalid-request" => return Err(external(error)),
                    Err(error) => error.to_string(),
                }
            } else {
                tostring.call::<String>(failure)?
            };
            if let Some(expected) = expected {
                if exact == Some(true) && failure != expected {
                    return Err(external(format!("expected error {expected:?}, got {failure}")));
                }
                if exact != Some(true) && !failure.contains(&expected) {
                    return Err(external(format!("expected error containing {expected:?}, got {failure}")));
                }
            }
            Ok(())
        })?,
    )?;

    let transport = vm.transport.clone();
    let fixture = fixture.to_owned();
    lua.globals().set(
        "typeql_spec_transport",
        lua.create_function(move |_, (expected, body): (Table, Function)| {
            let before = transport.borrow().totals.clone();
            let values = body.call::<MultiValue>(())?;
            let delta = transport.borrow().totals.since(&before);
            for (key, actual) in [
                ("exchanges", delta.synchronous_exchanges),
                ("notifications", delta.notifications),
            ] {
                if let Some(expected) = expected.get::<Option<u64>>(key)? {
                    if expected != actual {
                        return Err(external(format!(
                            "{fixture}: expected {expected} {key}, got {actual}, methods {:?}",
                            delta.methods
                        )));
                    }
                }
            }
            Ok(values)
        })?,
    )
}
