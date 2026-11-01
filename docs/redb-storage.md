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
existing file without project metadata initializes the schema in the same
owned handle; other metadata errors are reported.

Persisted compatibility combines `SCHEMA_VERSION`, a digest of serialized data
declarations and `SEMANTICS_VERSION`. The engine build identity protects live
transport compatibility; recompiling an unchanged storage/semantics version
does not invalidate persisted results. `spec/semantic-goldens.json` binds the
SQL/LSP/Explorer golden inventory to the explicit semantics version.
Persisted role/index discriminants have explicit values.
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
The database page cache is limited to 32 MiB and managed by redb. Typed ObjectMap
reads additionally retain at most 2048 decoded rows; a storage write invalidates
their epoch. Unchanged semantic caches survive command boundaries. Failed
commands reset their temporary state before another VM uses the Engine.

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
hash executables for semantic compatibility. Engine rebuilds retain compatible
saved models. Lua source inputs are validated separately.

## Explorer presentation

Explorer graphs are derived RAM state in CoreContext, not canonical rows.
An open request carries the selected document and options and returns a complete
view, resource metadata and navigation identity. Views can be reconstructed after
discarding the cache. No server view-session, dictionary suffix or normalized
Explorer row collection is required. Rendering does not advance the semantic
allocator. The complete serialized answer has a 2 MiB budget and reports omissions.

Lattice construction creates temporary types and relation proofs. These remain
command-local. A type escaping in a semantic response is promoted together with
its immediate type dependencies. The persistent Fact rows do not contain a
precomputed lattice matrix.

## Default disk storage and process ownership

CLI, LSP and Explorer use one workspace owner's `.typeql/model.redb` by default.
No storage environment variable is required. `TYPEQL_STORE_FILE` remains an
explicit embedding/test override, included in owner compatibility checks.
Durable CLI scripts reserve the saved Engine until their connection closes;
other clients can still read their private snapshots. Explicit `:memory:` scripts
use an isolated local host. Embedders without a
configured project root can explicitly create an isolated in-memory Engine. Failure to open
the configured disk file is an error, never an implicit memory fallback.

One owner process per canonical workspace retains the shared redb handle and
page cache between commands. Startup/lifetime locks prevent two owners. No SDK
read/write-owner, waiter or generation-restart protocol remains. redb rejects a
second writer handle and recovers its last commit after a crash.

Only the saved builder writes the common model. Host-owned contexts use row
and readiness deltas plus deletion tombstones over a pinned redb read transaction;
they create no foundation or private database files. Invalidating a common
object stores its readiness flag without copying its payload. Readers trust the
published object's Current flag; they do not validate inputs or recalculate.
Missing or noncurrent objects return an explicit preparing state.

A context without edits reads the common snapshot directly. Matching sets of
unsaved texts share immutable layers with copy-on-write; the host caps active
layers. A draft waits for the saved builder's publication before calculating its
own affected objects. Saved dependencies discovered by a client are requested
from that builder instead of being privately rebuilt. Idle contexts adopt new
common snapshots and compact records that became common, retaining tombstones
and private source text. See [context-layer.md](context-layer.md).

The default 64 MiB context limit is a guard, not an eviction budget. Exceeding it
reports a limit error with counters and never discards declarations or marks
other records stale to reclaim memory. Host statistics expose context bytes,
record counts, preparing replies and builder waits. Closing a client's pool
releases its layers. Startup also cleans abandoned legacy snapshot files while
preserving files with a live lock.

Open buffers travel in framed worker messages, never in process environment
variables or command arguments. Explicit EngineInputs belong to the Rust host;
there is no worker-side input manifest. Interactive LSP work has an 1800 ms
budget with a preparing response. Other Lua requests and individual recalculation
units have their own deadlines; the complete model build has no total timeout.

Opening a durable file validates format/semantics, project identity and input
hashes before reading a ready graph. A semantic content change marks the file's
reverse dependents dirty; unrelated object rows and indexes remain available.
Lua identity compares tree-sitter tokens, excluding comments and whitespace
outside literals. Invalid syntax is conservative. Trivia updates source anchors
without invalidation; reads map locations to the current text. Observed byte
reads use raw hashes even for `.lua` data files. SDK semantic or format changes
still reset conservatively; environment and resolution changes invalidate their
observers. The global ID counter remains monotonic.

Modules and recipes publish separately. Dirty rows retain input-result proofs:
unchanged semantic input versions revive a row without executing it. Module
outputs hash exported values; reuse proofs retain observed inputs. The scheduler
rechecks its remaining warm queue after each module commit so cutoff also avoids
starting redundant Lua processes. Dynamic/aliased imports and
untracked module effects are logged and rerun conservatively. Project factories
restore unchanged module exports. Module callables receiving mutable objects
execute against those live objects; arbitrary Lua side effects are not replayed.
Unchanged canonical rows survive rebuilds. Ownership references do not imply a
dependency on the entire project catalogue. Closing a buffer returns to the
committed saved model. A facade publication finalizes output hashes after all
references exist; cyclic components keep the same identity across partial
publications. Source positions and private lexical observations do not change
public module outputs. Query results retain references to known model objects
instead of publishing their temporary declarations into the shared project.
Facade rows publish in bounded batches of 128 before finalizing their output
hashes. Payload changes update only the difference between old and new dependency
edges. Persistent engine channels have no inherited RPC deadline; the worker
supervisor controls unit cancellation and time budgets.
Changes detected during a command poison its transaction even if Lua catches the input error;
the owner must restart. Project descriptors are tracked alongside Lua inputs.
Module resolution observes missing candidates as well as the selected file;
adding an unrelated module does not invalidate the graph. Inputs are revalidated before commit. Tool caches and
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
Unsupported/ambiguous lexical environments are detected before restoring a
registry; the source factory is selected before evaluation. There is no
rebind/restart control error or automatic VM retry loop. Runtime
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
Resolution checks include names and missing candidates. Unix digest reuse checks
device/inode, ctime, size and mtime; a same-size replacement with restored mtime
is re-read. Other platforms re-read content. The digest format is versioned.
Repeated observations of identical loaded Lua bytes reuse their verified token
fingerprint in the command and transport session. Changed payloads are checked
again; file validation and the commit guard remain active.

The workspace owner starts its ModelBuilder. EngineHost validates the input
inventory before serving saved rows and retains the redb handle and page cache.
A saved-file watcher and didSave restart only the builder when inputs change.
Known hover/completion/definition and Explorer reads use independent read
transactions over the last published model, with freshness metadata. They do
not change existing array APIs: HTTP responses also carry `X-TypeQL-Freshness`
with the same metadata, scoped to that request. Snapshot reads do
not acquire the semantic writer or execute Lua. Unknown objects prioritize
their module; dynamic expressions use a bounded Lua fallback. Each client
retains its memory layer and stale recipes through edits and cancellation.
Connection closure releases that client's engines without stopping the owner.

Interactive and background work have separate bounded queues and warm
replacement workers. Edits debounce for 300 ms and cancel the active unit only
when its inputs are affected. Cancellation kills that process group;
cleanup does not block the protocol reader. Explicit cancellation
returns -32800; document changes cancel ordinary requests with -32801 and pull
diagnostics with -32802/retriggerRequest, without cancelling the saved builder.
Evaluation failures are reported rather than hidden as empty successful replies.
Before a model is ready, tree-sitter provides local navigation, symbols and
highlighting. Owner loss triggers background reconnection and open-buffer
resynchronization. Three failed connection attempts terminate the stdio adapter
with a recorded reason.
The worker is the same executable with embedded Lua, with fresh request VMs;
there is no external interpreter or process-level Lua FFI module.

Only source/environment input digests are scanned at startup. Engine identity is
the compile-time constant described above. No binary digest is read for engine
validation. Package integrity checks remain separate from semantic input reuse.
TYPEQL_STORAGE_TRACE reports calls, frame bytes, host/transport/Lua time and top
operations for each completed build and request.
The rotating `.typeql/logs/typeql-YYYY-MM-DD.log` journal records lifecycle
reasons, request freshness/timing, worker outcomes and per-wave counters.
Counters distinguish dirty marking, proof-based reuse, module/recipe execution
and logical object-record bytes read/written. `make responsiveness-check` runs
isolated cold-start and generated 200-module/20,000-metric latency scenarios
(the latter uses the production release profile);
the development `check` command includes them after correctness tests.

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
