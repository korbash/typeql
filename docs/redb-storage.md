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

## Schema initialization

A writer commits the complete table skeleton before the first model command.
Aborting that command leaves a usable empty database. A shared open that finds an
existing file without project metadata releases its read lock and reopens under
the writer lock to initialize the schema; other metadata errors are reported.

`SCHEMA_VERSION` is the single format version. Project metadata also records a
codec-source digest, so embedders invalidate incompatible cached rows alongside
the compile-time engine identity. Persisted role/index discriminants have explicit values.
Invalidation replaces the MessagePack state field while preserving body bytes,
including nonfinite floats. Audits use a read transaction.

## Commands and lifetime

CLI, LSP and script adapters start commands with a read transaction. A command
that needs to change durable data upgrades to a write transaction after checking
that its saved generation is still current. A successful write flushes its changed
rows and both dependency indexes, commits, and drops its temporary calculation
state. Write transactions explicitly use redb
`Durability::Immediate`: commit returns after redb has made the transaction
persistent. A ready read closes its read transaction without opening a writer.
Unchanged pending records do not cause a write merely because the model revision
advanced. Scratch IDs do not advance the durable allocator; values that escape
into a saved result receive persistent IDs on promotion.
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
The engine identity is a build constant covering Rust tokens in core/src and
protocol/src, Cargo manifests and lockfiles, and the SDK version. Source commit
IDs are package metadata and do not invalidate semantic data. Startup does not
hash executables. Changes to engine code or dependency versions invalidate the
saved model; repeated starts of the same build retain it. Lua source inputs are
validated separately.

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
configured project root can explicitly create an isolated in-memory Engine. Failure to open
the configured disk file is an error, never an implicit memory fallback.

Read-only redb handles hold a shared SDK OS file lock. Several processes may
read committed state. EngineHost retains its handle and page cache between
commands, without retaining an idle transaction. A hosted writer also retains
its handle while uncontended; it yields to waiting readers and writers. Active
commands finish before another process takes the exclusive lock. Promotion
rechecks the stored revision under that lock. No lock is stolen by timestamp.
The OS releases locks after process death, and redb recovers its last commit.

Host-owned overlays are private redb files copied from committed saved state
while holding the base lock. ModelBuilder prepares the saved model independently
of editor queries. Buffer generation changes and close retire overlays; shutdown
removes them. Abruptly terminated parents may leave unused overlay files.

Open buffers travel in framed worker messages, never in process environment
variables or command arguments. Explicit EngineInputs belong to the Rust host;
there is no worker-side input manifest. Requests wait for the independent saved
builder and execute with a saved or overlay Engine. Request execution defaults
to 60 seconds, Explorer and model building to 600; cancellation remains separate.

Opening a durable file validates schema, project identity, engine hash and input
hashes before reading a ready graph. A content change marks the changed file's
reverse dependents dirty; unrelated object rows and indexes remain available.
SDK, schema, environment and module-resolution changes still reset the model
conservatively. The global ID counter remains monotonic. The imperative Lua model
registry is a rebuild unit: changing one of its observed inputs can rerun its
factory and invalidate its facade consumers. This does not implement statement
level replay of arbitrary Lua side effects. Unchanged canonical rows survive
that rebuild. Closing a buffer returns to the committed saved model. Changes detected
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
stacks, file handles and arbitrary metatables are excluded. Each LSP request VM is
released after publishing its scopes; warm requests read their needed
scope and SDK rows. The parent retains open buffer text rather than a second
copy of every saved source file.
Editor registry copies defer reading members until used; local assignment is
isolated from the shared registry. Unmodified copies retain a durable reference
when saving a lexical binding, instead of enumerating the complete model.
The LSP retains EngineHost and its redb Engines. Each request uses a disposable
process and fresh embedded Lua VM; the next request restores needed persisted
rows without rerunning an unchanged model factory. Unsaved generations retain
their own host-owned overlay Engine, seeded from saved state.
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

Dimension catalogs, property contracts and namespace members restore through
ID-backed adapters; accessing one named member reads its indexed candidate rows.
Composite aliases are indexed under component type keys as well as their exact
key, preserving alias selection before and after publication. Some eager work
remains: project headers contain the declaration ID directory, and restoring a
dimension's shape can restore its type children. This is separate from loading
every catalog declaration.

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

LSP initialized starts a dedicated ModelBuilder. EngineHost validates the input
inventory before serving saved rows and retains the redb handle and page cache.
A saved-file watcher and didSave restart only the builder when inputs change.
Requests wait cancellably for readiness. Unsaved buffer generations use private
redb snapshots copied from the committed saved Engine; closing or changing a
buffer retires them. Shutdown aborts sessions and removes overlay files.

Editor and Explorer have separate bounded queues and one precompiled replacement
worker per queue. Cancellation kills the active process group immediately and
EOF aborts its host-owned command. Explicit cancellation returns -32800; document
changes cancel both queues with -32801 and do not cancel the saved builder.
Editor failures return null or an empty completion list; Explorer errors remain
visible. Editor deadlines default to 60 seconds, Explorer/model deadlines to 600.
The worker is the same executable with embedded Lua, with fresh request VMs;
there is no external interpreter or process-level Lua FFI module.

Only source/environment input digests are scanned at startup. Engine identity is
the compile-time constant described above. No binary digest is read for engine
validation. Package integrity checks remain separate from semantic input reuse.
TYPEQL_STORAGE_TRACE reports calls, frame bytes, host/transport/Lua time and top
operations for each completed build and request.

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
