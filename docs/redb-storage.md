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
its temporary calculation state. Write transactions explicitly use redb
`Durability::Immediate`: commit returns after redb has made the transaction
persistent. An unchanged transaction is aborted without a durable write.
The database page cache is limited to 32 MiB and managed by redb. Typed row
reads return owned values directly from redb; they are not retained in an SDK
row cache or key cache. Buffers contain only uncommitted writes and temporary
calculation results. There is no second retained Rust semantic graph.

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
the full dictionary when the client already has it. Its row reader does not
retain decoded rows or navigation objects in an SDK cache. Session/scope/view directories retain their
existing bounds of 32/16/64; obsolete row collection is separate maintenance.

Lattice construction creates temporary types and relation proofs. These remain
command-local. A type escaping in a semantic response is promoted together with
its immediate type dependencies. The persistent Fact rows do not contain a
precomputed lattice matrix.

## Default disk storage and process ownership

CLI, LSP and Explorer use the project's `.typeql/model.redb` by default. No
storage environment variable is required. `TYPEQL_STORE_FILE` can select another
file; `:memory:` is an explicit isolated test backend. Embedders without a
configured project root also keep their isolated native context. Failure to open
the configured disk file is an error, never an implicit memory fallback.

Each semantic command acquires the SDK's OS file lock, opens redb, validates the
saved generation, and closes redb before releasing the lock. Idle workers retain
no database file lock, write transaction or redb page cache. Concurrent processes
wait for the current command. A changed database identity/model revision forces
a fresh Lua owner before old facade IDs can be used. The OS releases the lock
after a killed process; redb recovers its last committed transaction. No lock
is stolen based on a timestamp and no user service is restarted.

Unsaved buffers use a private on-disk overlay seeded from the committed saved
model while holding the same base lock. The saved model is prepared separately
first, so closing an editor or discarding a buffer cannot discard the only built
model. CLI and other LSP instances continue to use saved disk semantics. A
worker's overlay files are removed when that worker generation is discarded;
abruptly terminated parents can leave unused overlay files in `.typeql/overlays`.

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

The CLI and LSP use the same instrumented source loader. Lexical scope rows
retain named SDK references, literals and SDK module/member references. Nested
plain namespace maps are separate interned rows reached through IDs, restored
lazily. Each source position retains at most eight execution occurrences. VM
stacks, file handles and arbitrary metatables are excluded. Cold LSP owners are
released after publishing their scopes; warm requests read only their needed
scope and SDK rows. The parent retains open buffer text rather than a second
copy of every saved source file.
Editor registry copies defer reading members until used; local assignment is
isolated from the shared registry. Unmodified copies retain a durable reference
when saving a lexical binding, instead of enumerating the complete model.
The LSP releases its semantic Lua owner after every completed request. Only an
SDK preparation owner may wait for its first request. The next request uses
the persisted model and lexical rows rather than a retained model or lexical
environment in RAM; it does not require another model factory execution.
File/name declaration directories use the existing object selector index to
restore matching lexical declarations without scanning every project declaration.

### Addressed editor reads

Registry paths, visible declarations and namespace ownership are durable Binding
variants in `objects`. Each alias or ownership link is an individual row. The
existing name index also indexes these rows by target object, containing scope,
type, name and semantic identity; there is no additional logical table.
Publication builds these indexes in the same transaction as the model.

Hover and completion request only their rendered description. They do not call
the complete registry traversal, namespace catalogue, related-dimension graph
or Explorer enrichment. Matching declaration/type directories and namespace
bindings are selected from redb. Complete web documentation still requests the
complete description explicitly.

Restored metrics keep parent/field/component links as IDs. A saved source is
also an ID: reading its properties reads one source row and following a child
reads that child. Restoring a metric does not expand its source tree or restore
all its parent and field metrics. Whole source trees are materialized only by
the closed-graph/compiler interfaces that request them.

The SDK does not memoize field-path results, type-property results or reusable
transport-packet combinations. It does not install the diagnostic source-read
cache used in the earlier profiling experiment. Weak references to live Lua
facade identities and buffers for constructing/changing values are not copies
of the persisted semantic model; the LSP disposes of them with the request.

Computed callable applications refer to a function, complete typed arguments and
a result definition. A known application restores that result. A missing
application compiles that callable's validated source span against its saved
lexical references. This executes the requested function without executing the
model factory. Callable metadata includes parameter/upvalue names and a source
binding position. It does not contain Lua bytecode or a serialized closure.
Unsupported/ambiguous lexical environments retain the explicit fresh-owner
fallback: abort the attempt and bind from source in a temporary Lua owner.
CLI/LSP retry once and the LSP releases that temporary owner afterward. Runtime
arguments that cannot be represented as literals or SDK references bypass
application reuse.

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

## Input validation and background preparation

Project and SDK inputs share a Rust inventory and SHA-256 scanner. One pool of
at most four readers interleaves project files, SDK files and external
dependencies. Each reader streams through a 64 KiB buffer. Duplicate paths are
read once per validation phase; tree hashes are computed from the resulting
per-file hashes in deterministic inventory order. The file dependency checks
and input observations use the same hashes instead of reading the tree again.
The inventory includes names, so adding/removing a Lua module still invalidates
the model. The digest format is versioned; upgrading from the old format
invalidates the old saved model, as an SDK change normally does.

On LSP `initialize`, input scanning starts in the background while the Lua owner
starts and loads its SDK. This does not run the model factory. A private,
atomically published `.typeql/input-snapshot-*.json` transfers only hashes and
file metadata to the native owner. The native owner must await a successful
scan and check its root, inventory and file identities before using saved rows.
Unix inode/ctime checks detect atomic replacement and same-size edits with
restored mtime; platforms without these identities rehash instead of accepting
the startup hint. A missing/failed scan is an error, never an unvalidated read.
The handoff file and its scanner are removed/joined when the owner stops.
Stopping an owner cancels its background scan between read blocks before
joining it; shutdown does not wait for the remaining artifact hashes.

The protocol does not await preparation during `initialize`. It awaits the
normal command barrier when a semantic request arrives. The preparation command
releases redb and its OS lock before the worker becomes idle; shutting down the
LSP also kills a child waiting for a database lock. The stable protocol thread
creates the child, preserving Linux parent-death signal semantics.

Parent generation checks inspect metadata rather than hashing the same source
contents again. Native command boundaries remain authoritative: they perform
fresh content scans before semantic use and before commit. A startup digest is
reused only once after checking its metadata; it is not a permanent source
cache. Engine binary hashes can be reused within an owner while Unix file
identities remain unchanged. Source/environment/engine changes during a command
still reject that command. Package integrity verification remains a separate
check when launching a packaged SDK.

`TYPEQL_STORAGE_TRACE=1` reports input count, content-read attempts, reader count
and scan time, plus the first request's wait for SDK preparation. It separates
validation cost from model factory execution; a background preparation entry is
not evidence that the project model was built.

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
