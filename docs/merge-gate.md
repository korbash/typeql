# SDK verification

## Remote SDK PR gate

All parallel SDK work integrates into local `development`. The queue builds
that commit for testing immediately. When a batch is ready for release,
fast-forward the authorized GitHub `development` branch to the reviewed SHA.
Open or update the draft PR from `development` to `main` on `korbash/typeql`.
Keep subsequent local work out of that PR until the next publication.

Releasing to `main` requires a successful full gate on the current candidate.
The check is operator-triggered. Opening a PR, updating it or posting a comment
does not launch a build. A consumer's deployment bot has no role here.

On a configured maintainer workstation, after a separate request to check
the reviewed revision, run the operator command outside the source tree.
It uses the maintainer's GitHub CLI and SSH access. The launcher and
cluster settings are maintained separately from this public SDK.

```sh
typeql-pr-gate "$PR_NUMBER" "$REVIEWED_HEAD_SHA"
```

1. Provide the full 40-character head SHA. The launcher accepts an open,
   mergeable PR from the same repository. It validates both parents of
   GitHub's test merge in order, first the current base and then the reviewed
   head. If GitHub is still calculating mergeability, retry once it is ready.
2. The launcher sends that test merge to a disposable Kubernetes Job managed
   by Helm. It runs the existing `typeql-dev gate` with a time limit and an
   isolated workspace. The Job receives no GitHub credentials, application
   key, database credentials or Kubernetes service account token.
3. Check `TypeQL / manual gate` on the head commit. Success requires a
   verified SDK archive and an unchanged PR when the run finishes. Compare
   the recorded base and merge with the current PR before using the result.
   A later change of base can leave an older green status on the same head.
   A changed candidate needs fresh review and a separate run if requested.
4. The test package is discarded. The command cannot merge the PR or
   promote the test revision. Follow the [SDK store procedure](../README.md#local-sdk-store)
   for the actual integrated revision. A different GitHub merge SHA must be
   reconciled with local history before treating the two tips as equivalent.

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
[local SDK release](../README.md#local-sdk-store) for the merged implementation.

The local queue targets `development`. Check its publication result even
when the integration succeeds. An SDK PR gate runs independently on the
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
