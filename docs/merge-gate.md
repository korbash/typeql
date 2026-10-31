# Local verification

`make gate` prepares current Angular assets and matching release/debug binaries,
then runs nextest for protocol, core and app (one retry), Lua syntax checks using
one worker per CPU, the Lua/SQL suites and the Zed extension build. Ignored and
cold-start tests do not run. The final summary records step durations, failures
and flaky tests. A per-workspace file lock excludes concurrent gate/check runs.
Install cargo-nextest before using this command.

`make check` adds the isolated cold-start and ignored release responsiveness
checks. Run it before installing the SDK. A warm gate targets five minutes;
the first build includes dependency optimization and Angular preparation.

Build artifacts persist until an explicit `make cache`; commands never prune
Cargo caches automatically. Gate, check and zed remove `typeql-*` temporary
artifacts older than three days, then oldest artifacts over a combined 1 GiB.
Entries modified in the last ten minutes are protected, including directories
with recently modified descendants. Symlinks are never followed. Cleanup errors
are warnings. Project journals already rotate at 8 MiB with four segments and a
14-day age bound; this policy does not duplicate their rotation.
