# SDK decisions

## Keep the development orchestrator independent of the app (2026-11-02)

Keep `tools/typeql-dev` as a standalone Cargo package: placing its binary in
app makes Cargo compile the app library and core before the gate can start.
The separate package and lockfile keep that startup independent of app changes.
Share frontend fingerprint and asset validation through `tools/frontend-assets`
instead of depending on the app library or copying its freshness logic.
App, core and protocol retain their existing manifests, lockfiles and target
paths; this decision does not introduce a shared Cargo workspace.

The app `typeql-dev` binary remains a compatibility proxy until all external
launchers use `cargo run --manifest-path tools/typeql-dev/Cargo.toml -- <command>`.
The shared merge service reads its gate configuration at startup; changing
`gates.json` takes effect after an explicitly authorized service restart.
