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
decoded Rust records. A ready read creates no object IDs or rows and makes no
durable commit: its unchanged transaction is aborted. The database page cache
is limited to 32 MiB. Objects decoded during one command use stable borrowed
addresses; there is no second retained Rust semantic graph.

Failed commands abort. Their Lua owner must be discarded because Lua declaration
handles may point at rolled-back IDs; the LSP worker restarts that owner before
another request. Namespace/callable adapters still retain Lua declaration objects
and environments when executing builders. Durable registry adapters keep small
directories of IDs and restore requested SDK objects lazily.

Typed engine records use direct MessagePack codecs. They are not converted into
a JSON object tree before storage. JSON fields remain only where they are actual
literals or transport/presentation data. Type references in stored engine rows
are object IDs; compatibility string keys are reconstructed at the API boundary.
CLI function resolution, invocation and JSON result transport share one command.
The selected syntax helper is hashed with the engine at owner startup; probing
its existence does not register its binary as a repeatedly hashed model input.

## Explorer rows in objects

Explorer uses derived Plan variants in `objects`, with the same dependency and
selector indexes. It does not introduce another logical table.

| Row | Main columns |
| --- | --- |
| Explorer header | Graph/version IDs, bounded session directory |
| Session | Document, graph, scope, view and dictionary IDs |
| Graph/document | Small metadata, IDs of their collections and references |
| Collection | ID, item count |
| Member | Collection ID, position, target object ID, optional dictionary number |
| Node/edge/link | One typed display item |
| Scope | Document/navigation IDs, resolution and declaration references |
| View | Parameters, scope/dictionary IDs, IDs of selected item collections |
| Dictionary | Identity and ordered member collection |

Collection position preserves ordering and repeated references; dependency
edges remain a set. A ready view reads its own rows and only the missing suffix
of its dictionary. It does not decode the entire explorer, other sessions or
the full dictionary when the client already has it. Navigation and decoded-row
memos remain local to the command. Session/scope/view directories retain their
existing bounds of 32/16/64; obsolete row collection is separate maintenance.

Lattice construction creates temporary types and relation proofs. These remain
command-local. A type escaping in a semantic response is promoted together with
its immediate type dependencies. The persistent Fact rows do not contain a
precomputed lattice matrix.

## File-backed experiment

The default context currently uses an in-memory redb backend. Set
`TYPEQL_STORE_FILE` to an absolute path under the consumer's ignored `.typeql/`
directory to use a durable file. Native redb locking prevents a second owner of
that file; automatic multi-process sharing is not implemented yet.

LSP source buffers travel over its worker protocol. When a durable store is
selected, its startup input manifest is passed through a private temporary file
in the consumer's `.typeql/` directory (`TYPEQL_STORE_INPUTS_FILE`), removed when
the worker stops. Source text is never placed in the process environment by the
LSP; large models must not depend on the operating system's argument limits.
The first request to a new Lua owner allows up to 600 seconds for loading and
instrumenting a model; requests reusing that owner retain the 60 second limit.

Opening a durable file validates schema, project identity, engine hash and input
hashes before reading a ready graph. The current implementation conservatively
rebuilds the whole model after an input/overlay/engine change and keeps the global
ID counter monotonic. Closing a buffer restores its disk input. Changes detected
during a command poison its transaction even if Lua catches the input error;
the owner must restart. Project descriptors are tracked alongside Lua inputs.
The Lua file inventory is hashed too, so adding a module or changing resolution
invalidates the graph. Inputs are revalidated before commit. Tool caches and
Rust target directories are excluded from that inventory. Model construction and
callable rebinding observe ordinary file reads and environment reads. Environment
values are stored only as hashes. Untracked subprocess execution disables reuse
of the registry instead of publishing it as a ready model.

A fresh CLI/LSP owner can restore the configured registry, namespace bindings,
dimensions, metrics and plans without executing the model modules. The SDK facade
descriptions are closed typed Binding variants in `objects`; they contain IDs,
annotations and callable source selectors, not Lua VM snapshots or arbitrary
closure environments. Materialization and reverse metadata is retained too.

Computed callable applications refer to a function, complete typed arguments and
a result definition. A known application restores that result. A missing
application rolls back its attempt and requests a fresh internal Lua owner to
bind the current module environment and execute the builder. CLI/LSP retry the
operation once; no user service is restarted. The LSP drops this temporary owner
after the response, preserving the ready database;
captured values are reconstructed by Lua. Runtime arguments that cannot be
represented as literals or SDK references bypass application reuse.

Persisted constructor identities reuse project, nominal dimension, declaration,
plan, metric-instance and binding IDs when rebinding unchanged source.
Independent equal-looking declarations remain distinct; anonymous formula
nodes and equal derived plans use semantic interning. Explicit projection order
remains part of plan identity. Constructor identity indexes compare complete
keys and keep only digest/occurrence counters in the Lua owner's Rust adapter.
Restart tests use a model execution marker, compare SQL and explorer snapshots,
and change external files and environment inputs. They distinguish a ready read
from a callable miss that legitimately needs Lua execution.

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
