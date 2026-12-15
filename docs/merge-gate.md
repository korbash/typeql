# Local verification

Run the following commands at the root of a source SDK workspace. Install
the [build prerequisites](../README.md#build-from-source), `cargo-nextest`
and the `wasm32-wasip2` Rust target first. The two commands share an exclusive
lock at `target/typeql-gate.lock` within the workspace.

| Command | Scope |
|---|---|
| `make gate` | The server's normal integration checks |
| `make check` | The full probe corpus, Rust doctests, isolated cold-start tests and the ignored release scaling test in addition to the common checks |

The portable equivalents are `cargo run --manifest-path tools/typeql-dev/Cargo.toml -- gate`
and the same invocation with `check`. Both build the Zed extension. The
[Snowflake suite](../spec/snowflake_conformance/README.md) and Angular unit
and browser tests run separately.

## Check order

The [runner](../tools/typeql-dev/src/gate.rs) prepares stale Angular assets,
then runs nextest for `protocol`, `core`, `tools/typeql-dev` and
`tools/frontend-assets`. It builds matching release executables, the debug
worker and example fixtures before running application tests. Only the
[app integration tests](../.config/nextest-app.toml) get one retry.
[Other tests](../.config/nextest.toml) have zero retries by default.

The runner exercises the SQL probe runner, editor snapshots and production
app suites. It checks Lua syntax, runs the Lua and SQL suites and executes
[regression probes](../spec/probes/README.md). Both modes also run a separate
`--all-choices materializations` pass. The summary distinguishes failures,
skipped stages and retries. The runner stops workspace owners for its SDK
and fixture roots before releasing the lock.

## Integrating a saved change

After `workspace_unlock`, inspect the saved diff, queue its commit with
`submit` and poll `submit_status` to a terminal state. The server checks the
change against current `main` and integrates it after gate success. A passing
gate with `TYPEQL_SDK_STAGE_REVISION` set stages the matching SDK. The
queue promotes that build after moving `main`. See the [local SDK store](../README.md#local-sdk-store).

For documentation-only changes, use the exact [standing instruction](../AGENTS.md#before-editing-and-through-completion)
as `force_reason`. Skipping the gate creates no staged package for that
commit. The last promoted SDK can therefore differ from the latest source
revision. For mixed changes the normal gate applies unless the user explicitly
instructs integration regardless of checks. A failed test grants no exception.

The equivalent `bookmark_set(name="main", revision=saved_commit, force_reason=instruction)`
uses the same queue. It preserves FIFO order, conflict detection, fresh-main
checks and lease protection. The ticket records the caller and reason.

## Artifact retention

`make cache` applies the [manual build cache policy](../tools/typeql-dev/src/cache.rs).
The gate never prunes Cargo caches automatically. The `gate`, `check` and
`zed` commands [clean temporary entries](../tools/typeql-dev/src/diagnostics.rs)
named `typeql-*` after three days and then remove the oldest entries over
a combined 1 GiB. Entries modified in the last ten minutes are protected,
including directories with recently modified descendants. Cleanup never
follows symlinks and reports errors as warnings.
