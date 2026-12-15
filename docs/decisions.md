# SDK decisions

## Keep the development orchestrator independent of the app (2026-11-02)

[TypeQL's development runner](../tools/typeql-dev/Cargo.toml) has its own Cargo
package and lockfile. An app binary would force Cargo to compile the app library
and core before the gate could start. Both the runner and the app use
[frontend-assets](../tools/frontend-assets) for fingerprints and asset validation.
App, core and protocol keep separate manifests, lockfiles and target paths.

Run `cargo run --manifest-path tools/typeql-dev/Cargo.toml -- <command>` from the
SDK root. The transitional app proxy is gone. See [verification](merge-gate.md)
for the scope of `gate` and `check` and [the local SDK store](../README.md#local-sdk-store)
for publishing a matching build.

## Remove `require` from user Lua (2026-12-04)

During [consolidation](consolidation-plan.md), entrypoint reachability through
`require` caused stale duplicate exports after switching modules, exponential
version hashing on shared dependencies and stale reads through shared mutable
tables. Metric visibility already followed separate rules. The SDK now separates
three concerns.

- **Project membership.** Each saved Lua file under the project root is a
  module, excluding service directories and the installed SDK. User code has
  global `tq`. The sandbox omits `require`.
- **Sharing code.** Publish a factory or helper as a namespace object. Both
  reading and calling an exported function create execution dependencies on
  its provider. The builder tracks these dependencies across rebuilds.
- **Metric visibility.** File-level `tq.use(ns, options)` imports metrics
  and returns the namespace. Its options only affect metric resolution.
  Namespace objects remain accessible directly by their published names.
  Mutual metric imports alone create no execution dependency.

A save records pending work. The next request or an explicit `rebuild` triggers
the necessary module executions and recomputes affected cells. The builder
replaces a module's declarations atomically. See [the Lua/Rust boundary](lua-rust-boundary.md#from-a-save-to-a-read)
for the execution and recovery rules.
