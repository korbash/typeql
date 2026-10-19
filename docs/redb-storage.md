# Transactional semantic tables

The Rust semantic engine stores its canonical records in redb. The logical
schema has four tables; redb's secondary indexes are implementation details.

| Table | Main columns | Indexes |
| --- | --- | --- |
| `meta` | Schema, database identity, project root, engine hash, model revision, next global ID | Project identity |
| `files` | ID, path, disk/active hashes, optional unsaved text, revision | ID, path |
| `objects` | ID, kind, role, readiness, built revision, optional semantic key/hash, typed body | ID, scoped name, full formula key, source/type compatibility keys |
| `dependencies` | Dependent object ID, dependency object/file ID | Unique pair, each traversal direction |

Dimensions, metrics, expressions, sources, plans, scopes, bindings, functions
and queried type facts share `objects`. Bindings point to definitions; formulas
are separate objects. Names can have several candidates and aliases have their
own binding rows. The formula index includes the complete canonical key beside
its SHA-256, so a hash collision does not overwrite another formula.

Expression nodes contain one operation and immediate argument IDs. Argument
order and repetition are preserved. Source trees and type links are stored as
IDs and expanded only for the existing transport/compiler API. File positions
and Lua callable descriptions belong to declarations and bindings. `_runtime`
handles are rejected when writing canonical objects.

## Commands and lifetime

CLI, LSP and script adapters wrap commands in one write transaction. A successful
command flushes its changed rows and both dependency indexes, commits, and drops
decoded Rust records and view/navigation response memos. The database page cache
is limited to 32 MiB. Objects decoded during one command use stable borrowed
addresses; there is no second retained Rust semantic graph.

Failed commands abort. Their Lua owner must be discarded because Lua declaration
handles may point at rolled-back IDs; the LSP worker restarts that owner before
another request. Namespace/callable adapters still retain Lua declaration objects
and environments. Explorer model/session state currently uses one derived Plan
record; its response memos are excluded from serialization.

Lattice construction creates temporary types and relation proofs. These remain
command-local. A type escaping in a semantic response is promoted together with
its immediate type dependencies. The persistent Fact rows do not contain a
precomputed lattice matrix.

## File-backed experiment

The default context currently uses an in-memory redb backend. Set
`TYPEQL_STORE_FILE` to an absolute path under the consumer's ignored `.typeql/`
directory to use a durable file. Native redb locking prevents a second owner of
that file; automatic multi-process sharing is not implemented yet.

Opening a durable file validates schema, project identity, engine hash and input
hashes before reading a ready graph. The current implementation conservatively
rebuilds the whole model after an input/overlay/engine change and keeps the global
ID counter monotonic. Closing a buffer restores its disk input. Changes detected
during a command poison its transaction even if Lua catches the input error;
the owner must restart. Project descriptors are tracked alongside Lua inputs.
The Lua file inventory is hashed too, so adding a module or changing resolution
invalidates the graph. Inputs are revalidated before commit. Tool caches and
Rust target directories are excluded from that inventory.

A fresh Lua owner still executes the model modules to bind callbacks and public
Lua objects. Persisted constructor identities reuse project, nominal dimension,
declaration, plan, metric-instance and binding IDs during unchanged replay.
Independent equal-looking declarations remain distinct; anonymous formula
nodes and equal derived plans use semantic interning. Explicit projection order
remains part of plan identity. Constructor identity indexes compare complete
keys and keep only digest/occurrence counters in the Lua owner's Rust adapter.
Restoring the complete Lua facade without executing model modules remains
migration work. Measure this replay explicitly; it is not a zero-replay restore.

The native `storage` operation exposes `meta`, `stats`, `audit`, `identity`, `scope`, `bind`,
`name` and `file` for adapter use. `audit` checks stored object identities, transient
handle exclusion, dependency targets, both edge indexes and formula-index targets.

## Reproducible measurements

`app/examples/measure_process.rs` records fresh-process wall time and sampled
process-tree PSS/RSS on Linux. Its 10 ms samples are approximate peaks. Keep the
same executable, model/view/test revision, SDK artifacts and filesystem-cache
policy for a comparison. Store consumer data and reports in that consumer.

`app/examples/compare_snapshots.rs` compares exported graph/description artifacts
across storage generations. It removes identity tokens, derives structural IDs
for anonymous types and normalizes unordered collections. It preserves ordered
arguments, projections, fields and literal values. SQL execution fixtures remain
the separate check for query meaning.
