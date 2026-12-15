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

## Remove `require` from user Lua (2026-12-04)

Historical rationale and rollout notes follow. The current [Lua/Rust boundary](lua-rust-boundary.md)
records execution dependencies for both reads and calls of exported functions.
A save records pending changes for the next request or explicit rebuild.

User model files stop using `require`. Its two remaining roles are replaced:

- **Which files form the project.** Every Lua file under the project root is a
  module of the project. Execution order between files carries no meaning.
- **Sharing Lua code.** A factory or helper function is published in a namespace
  like any other object and obtained with `tq.use`; a call of an exported function
  is the only execution dependency between files.

`tq` is a global name in user files; `require("typeql")` is not needed.

Why: metric import already ignores `require` (semantics: it loads Lua code, it does
not import metrics). What `require` still decided — reachability from the
entrypoint, execution order, retiring publications of unreached modules — is the
source of the rebuild defects found in step 8 (stale "duplicate export" after
switching modules, exponential version hashing on shared dependencies, stale
results through a mutable table shared by two modules). With independent files a
module's version is its own code plus the exported functions it calls, a save
re-executes the changed file, and files have no channel for shared mutable state.

The migration covers the probe corpus, the examples and consumer models; its
place among the stages of `sql-generation-plan.md` is to be agreed.
