# SDK verification

## Remote SDK PR gate

All parallel SDK work integrates into local `development`. Request a local
build at any time for early testing. When a batch is ready for release,
fast-forward the authorized GitHub `development` branch to the reviewed SHA.
Open or update the draft PR from `development` to `main` on `korbash/typeql`.
Keep subsequent local work out of that PR until the next publication.

The SDK GitHub App receives signed HTTPS webhooks. Its controller on SP
also rescans open PRs periodically to recover from missed deliveries.
It accepts PRs by the repository owner (`korbash`, verified by account ID)
from the same repository into `main`. Forks, other authors and comments
cannot request execution. The consumer project App has no role here.

1. Open a draft for testing. The controller checks both parents of GitHub's
   test merge and runs `typeql-dev gate` in a disposable Kubernetes Job.
   The Job downloads the public archive by SHA. It has no application key,
   GitHub token, database credentials or Kubernetes service account token.
2. Follow `TypeQL / SP gate` on the head commit. A failed gate leaves the
   PR open. Publish the fix to the same branch. An updated head or base
   requires another check. Repeated deliveries reuse the same Job while
   its result is retained.
3. **Mark ready only when release is authorized.** The controller verifies
   a successful Job for that PR and test merge, rechecks the owner, head,
   base, ready state and mergeability, then requests a GitHub merge commit
   with the expected head SHA. A draft can pass without merging. Pushing
   to a ready PR can release the new batch as soon as its gate passes.
4. The Job verifies a staged package and discards it. See the
   [SDK store procedure](../README.md#local-sdk-store) for the actual
   integrated revision. A model continues using its own `typeql.lock`.

`TypeQL / manual gate` is an independent operator diagnostic. Its status
does not authorize an automatic merge. Routine SDK work needs no SSH
connection to SP.

## Local verification

Run the following commands at the root of a source SDK workspace. Install
the [build prerequisites](../README.md#build-from-source), `cargo-nextest`
and the `wasm32-wasip2` Rust target first. The two commands share an exclusive
lock at `target/typeql-gate.lock` within the workspace.

| Command | Scope |
|---|---|
| `make gate` | Full gate only on a separate user request |
| `make check` | The full probe corpus, Rust doctests, isolated cold-start tests and the ignored release scaling test in addition to the common checks |

The portable equivalents are `cargo run --manifest-path tools/typeql-dev/Cargo.toml -- gate`
and the same invocation with `check`. Both build the Zed extension. The
[Snowflake suite](../spec/snowflake_conformance/README.md) and Angular unit
and browser tests run separately.

## Check order

Run `make deploy-check` for the [offline deployment suite](../deploy/test.sh).
It exercises install failures in a disposable store, checks OCI package
metadata without Docker, and renders the Helm chart and verifies lock selection
without a cluster. It requires Bash, GNU coreutils, find, grep, awk, cmp, jq,
flock and Helm. Both gate and check run this suite before the frontend when
Bash, Helm, jq and flock are available. Otherwise the summary reports SKIP.
A skipped stage gives no evidence about the chart or installer. Use the
standalone command when these checks are required.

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

Compile affected code and run focused tests for the changes. After
`workspace_unlock`, review the diff and submit the saved commit with the
[standing user instruction](../AGENTS.md#before-editing-and-through-completion)
as `force_reason`. Poll `submit_status` to completion. Build and verify a
[local SDK release](../README.md#local-sdk-store) only on explicit request.

The local queue targets `development`. An SDK PR gate runs independently on the
server and never advances either bookmark.

The equivalent `bookmark_set(name="development", revision=saved_commit, force_reason=instruction)`
uses the same queue. It preserves FIFO order, conflict detection, fresh-tip
checks and lease protection. The ticket records the caller and reason.

## Artifact retention

`make cache` applies the [manual build cache policy](../tools/typeql-dev/src/cache.rs).
The gate never prunes Cargo caches automatically. The `gate`, `check` and
`zed` commands [clean temporary entries](../tools/typeql-dev/src/diagnostics.rs)
named `typeql-*` after three days and then remove the oldest entries over
a combined 1 GiB. Entries modified in the last ten minutes are protected,
including directories with recently modified descendants. Cleanup never
follows symlinks and reports errors as warnings.
