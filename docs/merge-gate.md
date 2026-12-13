# Local verification

`make gate` prepares current Angular assets and matching release/debug binaries,
then runs nextest for protocol, core and app (one retry), Lua syntax checks using
one worker per CPU, the Lua/SQL suites, SQL regression probes and the Zed
extension build. The probe step checks all fixture Lua syntax, then runs the
gate cases listed by the [probe rules](../spec/probes/README.md).
The runner reports measured elapsed time and accumulated setup, rebuild, Lua
worker startup, planning, SQL inspection and SQLite durations. Ignored and
cold-start tests do not run. The final summary records step durations, failures
and flaky tests. A per-workspace file lock excludes concurrent gate/check runs.
Install cargo-nextest before using this command.

Released saved results normally enter the server queue with `submit`; the server
integrates them automatically after gate success. If the user explicitly says
to integrate regardless of checks, `submit` accepts `force_reason` containing
that instruction and skips this request's gate. The same forced request can be
queued with `bookmark_set(name="main", revision=saved_commit,
force_reason=instruction)`. The reason and caller are persisted with the ticket.
FIFO order, fresh-main integration, conflict detection and lease protection still
apply. A routine merge request or a failed test does not itself authorize force.

For documentation-only changes the user has given a [standing instruction](../AGENTS.md#before-editing-and-through-completion).
Inspect the saved diff, then submit through the same queue with that instruction
as `force_reason`. Mixed changes still use the normal gate by default.

`make check` runs the entire SQL probe corpus and adds the isolated cold-start
and ignored release scaling checks. Run it before installing the SDK.
The first build includes dependency optimization and Angular preparation.

Build artifacts persist until an explicit `make cache`; commands never prune
Cargo caches automatically. Gate, check and zed remove `typeql-*` temporary
artifacts older than three days, then oldest artifacts over a combined 1 GiB.
Entries modified in the last ten minutes are protected, including directories
with recently modified descendants. Symlinks are never followed. Cleanup errors
are warnings. Project journals already rotate at 8 MiB with four segments and a
14-day age bound; this policy does not duplicate their rotation.
