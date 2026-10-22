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
codec-source digest, so embedders invalidate incompatible cached rows even without
`TYPEQL_ENGINE_HASH`. Persisted role/index discriminants have explicit values.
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

Read-only redb handles hold a shared SDK OS file lock. Several processes can read
the committed model concurrently. A worker can retain its read-only handle and
redb page cache between commands; it retains no transaction while idle. A writer
publishes its intent, and idle readers close their handles before releasing their
shared locks. Active reads finish before the writer takes the exclusive lock.
Read-to-write promotion rechecks the saved storage revision under that lock and
retries with a fresh owner if another process committed in the meantime. A writer
closes after committing; subsequent reads can retain a new read-only handle.
The OS releases the lock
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
Each semantic request has a 60-second default deadline. A fresh request VM may
need to build a missing result or an invalidated registry; an explicit
`TYPEQL_WORKER_TIMEOUT_SECONDS` can raise the deadline up to 600 seconds.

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
The LSP retains its transport process and native redb owner, and creates a fresh
Lua VM for every command. The VM and its semantic objects are destroyed after
the response. The next request uses the persisted model and lexical rows;
an unchanged saved registry does not require another factory execution. Unsaved
buffer edits can reuse a private database owner. Removing a model overlay returns
to the saved base rather than rebuilding the saved model in that private database.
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

LSP `initialize` only reports capabilities. Explorer startup begins in a background
thread after `initialized`. The first semantic request starts its Lua owner and
input scanner on a stable worker thread. A private,
atomically published `.typeql/input-snapshot-*.json` transfers only hashes and
file metadata to the native owner. The native owner must await a successful
scan and check its root, inventory and file identities before using saved rows.
Unix inode/ctime checks detect atomic replacement and same-size edits with
restored mtime; platforms without these identities rehash instead of accepting
the startup hint. A missing/failed scan is an error, never an unvalidated read.
The handoff file and its scanner are removed/joined when the owner stops.
Stopping an owner cancels its background scan between read blocks before
joining it; shutdown does not wait for the remaining artifact hashes.

Editor and Explorer requests have separate bounded queues. The protocol keeps
reading buffer changes, cancellation and shutdown while a worker evaluates.
Cancellation replies immediately. An active worker has two seconds to finish
and commit its valid cache before its process group is killed; queued cancellations
produce LSP error -32800. Document changes invalidate old snapshots with -32801;
their later worker results are discarded. Editor evaluation failures return
null for hover/definition and an empty completion list. Explicit Explorer errors
remain visible. Editor deadlines default to 60 seconds
(`TYPEQL_WORKER_TIMEOUT_SECONDS`), Explorer deadlines to 600 seconds
(`TYPEQL_EXPLORER_TIMEOUT_SECONDS`); both accept 1–600. Initialization schedules
background preparation on the stable worker threads that create each child,
preserving Linux parent-death signal semantics.

Local editor projects in stdio LSP and HTTP code hints use their normal Lua
environment by default. `TYPEQL_LSP_RESTRICT=1` opts into a limited environment
with file/environment read access, a default 256 MiB Lua heap limit
(`TYPEQL_LSP_MEMORY_LIMIT_BYTES`, minimum 1 MiB), and a five-second process deadline
(`TYPEQL_LSP_EVALUATION_TIMEOUT_SECONDS`, 1–60). The parent enforces this deadline;
Lua protected calls cannot intercept it. Caught allocation failures still reject
the command. Standard libraries are private copies and host metatables are not
exposed in this optional mode. The heap limit covers Lua allocations, not total
worker RSS or Rust storage allocations. Whole-registry
callback capture requires `TYPEQL_LSP_CAPTURE_REGISTRY=1`.
`TYPEQL_LSP_TRUST_PROJECT=1` overrides the optional restricted policy.
Explicit Explorer requests over LSP and HTTP use the normal project runtime;
they share the same execution policy. The process deadline and cancellation
still apply. Restricted editor evaluation permits reading arbitrary files and
environment variables; it is a capability boundary, not OS isolation.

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
