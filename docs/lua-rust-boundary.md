# Lua and Rust responsibilities

TypeQL's Lua code is the language adapter. User model and query modules are Lua
programs: they may import modules, call other Lua functions and assemble symbolic
formulas. The native command entry point invokes a protected Lua callback; semantic algorithms
do not execute user formulas. After construction, Rust owns set
algebra, applicability, type inference, formula transformations, dependencies,
reverse recovery and SQL compilation.

The target contract is [semantics §3.3](semantics.md) and
[architecture §4](architecture.md): user Lua control flow cannot depend on metric
values, inferred types or semantic checks. These remain symbolic expressions for
TypeQL case/choose. Symbolic objects in Lua conditions, logical operators and loop
controls are forbidden by contract; automatic diagnosis is deferred. Ordinary Lua
code and input changes can require re-execution; semantic cell changes cannot.
The runtime details below describe the migration state where they still expose
semantic reads, not an exception to this target contract.

Bindings trust user-declared data constraints as facts. Static formula checks use
these declarations without validating physical data. Generated tests against real
data are a separate future step ([semantics §5.5](semantics.md)).

## Lua adapter modules

The modules under `lua/typeql/` have the following roles.
The files remain separate where they have distinct callers or lifetimes.

Lua may reject malformed declaration tables or invalid handles and turn native
status flags into API errors. These adapter checks do not derive types or walk
query dependencies; the semantic decisions and records belong to Rust.

| Modules | Reason for Lua | Rust boundary |
| --- | --- | --- |
| `init`, `project`, `runtime/declarations` | Public constructors, symbolic references, declared field names, lexical candidates and invoking user callbacks with symbolic arguments. Records are emitted in batches without waiting for inferred state. | `module_graph` resolves declarations, member/call/operator nodes, SDK combinators, derive, physical sources and reverse bindings through the existing native semantic functions. |
| `metric`, `dimensions/core`, `dimensions/schema` | Metatables, overloaded Lua syntax, argument tables, formula composition, declaration callbacks, handles and lexical import interfaces. Folding a user list into symbolic union/product/formula nodes constructs a declaration; the Rust engine performs each set operation. | Types, narrowing, applicability, row operations, public members, grouping, identity references and catalog lookup/validation are native. |
| `dimensions/scope`, `function_metadata` | Only the executing Lua program can supply locals, upvalues, closure identity, function parameters and declaration positions. | Scope supplies declaration IDs, local/outer/import provenance and lexical depth; `scope.rs` ranks and selects candidates. |
| `dimensions/set`, `dimensions/builtins`, `dimensions/temporal`, `types` | Lua dimension handles, declared builtin metadata, aliases, operator overloads and conversion of native type keys back to handles. | Set inclusion/equality/emptiness, literal predicates, temporal precision, storage capabilities and result inference are Rust operations. |
| `ast`, `graph`, `model_reference` | Stable native IDs must be associated with actual Lua objects. The adapter pins referenced callbacks/handles, marshals tables and supplies exported result names. | Typed formula nodes live in the Rust arena; Rust closes dependencies and registered plans. |
| `fields`, `contract`, `util` | Normalize the supported Lua table forms, capture declaration metadata, freeze public tables, pack varargs and keep weak object state. | These helpers do not infer types, resolve dependencies or render SQL. |
| `namespaces` | Lua module exports, namespace handles, ordinary import tables, closures and declaration provenance. | Namespace applicability and candidate precedence are calculated in Rust. Lua discovers exports and supplies their declared namespace order. |
| `native`, `json` | Load the preloaded `typeql._host` module, marshal Lua tables and serialize external JSON. | Rust implements `request`, protected `command`, local `scope_index`, `run_process` and ABI checking. Rust also owns process framing and all engine transport IO. |
| `compiler`, `conformance`, `ir` | Wrap query results in the public Lua API and translate IDs to handles. | Compilation, storage comparisons and IR structure are native. Reverse builders run during construction with symbolic physical reads; preparation, inverse recovery, coverage/type validation and publication run inside `module_graph`, with no external `reverse` request. |
| `inspection`, `inspection_expression`, `inspection_graph`, `inspection_registry`, `relationship_graph`, `presentation` | Describe original Lua declarations, format their symbolic source notation, attach links/comments and map exported paths to UI cards. Bounded structure/lineage walks describe existing objects for display; they do not drive compilation or query dependency resolution. | Compact type presentation, equivalent graph nodes, set closure, lattice reduction, applicability and nearest types are calculated in Rust. |
| `interaction`, `explorer`, `query_document` | Invoke ordinary Lua functions, normalize interactive arguments, generate Lua examples and write/share preview artifacts. | SQL and semantic inspection are obtained from the native engine; Lua does not evaluate the query. |
| `lsp/session`, `lsp/sandbox` | Load saved modules in a private require graph during rebuild and instrument lexical probes at the actual source location. Local projects use normal Lua; the optional restricted policy exposes read access with a Lua heap limit. | Rust owns parsing, worker generation invalidation, process deadlines and semantic queries. |
| `paths` | Normalize paths, file URIs and Lua source locations. | Filesystem paths are adapter data, not type rules. |
| `runtime/run`, `runtime/cli_request`, `runtime/lsp_request` | Execute scripts/callbacks and map CLI object handles to Lua values. | Rust owns the worker loop, process framing, command commit/rollback, cancellation and command failure codes. |
| `runtime/definitions` | Observe Lua IO, describe facade objects/upvalues, invoke exported Lua functions and restore declared handles or requested closures. IO wrappers are restored after each callback. | Rust owns constructor eligibility, code versions, canonical argument keys and saved whole-call outputs. Lua still marshals legacy facade records while those projections are being removed. |

## Canonical core data

Canonical Rust records use transactional redb tables; their target layout is in
the [architecture](architecture.md). Decoded records live for one command.

Plans and declaration catalogue entries are registered by the Rust record
executor through native functions. The `catalog.register` request, Lua plan
schema republishing and the pending-declaration publication loop are removed.

Record references are transport-local node addresses, not UUIDs or identities.
The workspace project has a stable symbolic reference. Nominal declaration
cells include the call module's namespace and name; facade keys exclude source
positions. Lexical aliases share a cell while retaining distinct binding
metadata for precedence, ambiguity and declaration links. Inference hashes use
the inferred type, independently of the formula cell and native numeric keys.

Binary arithmetic reuses type inference by operator and input type hashes.
Formula identities remain distinct when literals or input formulas differ.
Operand validation and SQL lowering share the same implementation on cache hits
and misses. Other inference families are still being moved to this cache.

An unchanged exported constructor can return its saved declaration handles
without running Lua code. Rust saves the result handles and name bindings produced by
the whole call; it does not replay individual constructor steps. Restoration
keeps semantic projections deferred, including namespace members and fields of
an augmented dimension. Mutable namespace reads and unsupported Lua state remain
explicit execution fallbacks until their dependencies can be represented by the
cell graph. Module code is loaded in the workspace context independently of any
temporary project's store. Temporary-project results never enter the saved
constructor cache.

- `catalog::Metric` is the only persistent metric record. Dependency traversal
  reads its current parents, fields, source and unused origins; it has no second
  metric registry. Creation accepts one draft with parent IDs; Rust derives
  nullability and unused origins from current catalog records.
- `sources::Registry` stores one source body per semantic key. Metrics and nested
  sources refer to IDs; runtime handles and semantic keys are indexes. Extra
  declaration metadata belongs to that body. SQL graph closure expands the same
  records used by dependency traversal. Dimension storage bindings are separate
  associations between a dimension and a plan/identity, not source copies.
- `formula::Expression` is a tagged Rust enum with typed fields. The persistent
  arena and closed formula graphs store those variants, not arbitrary `Value`
  maps. Unknown variants/fields and malformed reference types are rejected.
- `Expression::map_links` defines the traversal shared by arena reachability,
  expression transformations and SQL dependency walks. Literal values are data;
  expression references, case branches, named fields and source dimensions are
  visited as links. SQL explicitly excludes links that belong to another scope
  or are presentation metadata.
- Builtin method descriptions and applicability live in `operations.rs`. It also
  defines scalar-call arities/result carriers; aggregation and unary result rules
  run in Rust. Lua records method calls and arguments; native capability selection
  resolves them. Tuple construction/projection can carry an explicit semantic
  target type, which inference checks.
- `Receiver:case` records an ordinary method call. Rust decodes ordered direct
  receiver, condition, value and default Cell inputs into the same owned body
  used for saved substitution. Set branches use membership and branch-local
  application narrowing; the receiver retains its original domain and source.
- Duration constructors also emit literal syntax. Rust validates the integral
  count, applies the unit and creates the typed literal. This syntax can be used
  in independent projects without sharing their native metric handles.
- JSON-like `Value` requests and responses still exist at serialization and
  dispatch boundaries. Lowering builders can construct transport nodes before
  interning them; persistent formula storage validates and types them.

New semantic algorithms belong in Rust. Lua additions should be justified by a
Lua runtime object, declaration/formula construction, table serialization,
lexical scope, or presentation of Lua source/provenance. Arbitrary Lua execution
must stay on the adapter side of this boundary.

During migration, model execution and publication count remaining semantic queries
as `construction_barriers`. This is instrumentation of legacy reads to remove,
not permission for semantic results to drive user Lua. The transport forwards each
query to the engine.
Transport totals expose the methods responsible; request totals and wave counts
are deltas, rather than process lifetime totals. Metadata/control operations are
still included in the ordinary transport counters. The normal gate builds each
public example in a fresh process and requires exactly zero construction barriers.
The executable dimension examples run their assertions and SQL checks separately
from require-time construction, in `examples/dimensions/verify.lua`.

## Native failures and Lua memory errors

CLI, LSP and HTTP connect to one workspace-owner process. Its dedicated Rust
EngineHost retains the saved redb handle and caches; client Engines use a shared
immutable foundation and private sparse pages. Each context serializes its own
work and retains its stale set through cancellation. Probe offsets are excluded
from semantic snapshot identity. Connection closure releases its pools; liveness
locks protect files and startup removes abandoned copies. Explorer views are
complete reconstructible responses, without persisted view sessions or dictionaries.
See [revisions and rebuild](architecture.md).
Copying snapshots and scanning refresh inputs run outside the host thread.
Database lock acquisition on the actor has a short deadline and retries, while
connection waits observe request cancellation. Commands belong to private-channel
sessions. EOF aborts the client's command. An aborted session rejects subsequent
calls until an explicit begin.

`ModelBuilder` builds the saved model in a separate disposable Lua process on
initialization and saved-input changes. Native filesystem notifications watch
input parent directories, including atomic-save renames; periodic verification
is only a fallback. Requests wait cancellably for the builder. Hover, completion,
definition and diagnostics then read the published revision and never run Lua;
a position the model cannot answer gets an empty reply. Only Explorer documents
and CLI object handles still evaluate Lua in the builder process (until SQL is
built from plans and bindings). Cancellation kills the active process group.

The SDK uses one backend: native.lua requires typeql._host, registered by Rust
in a worker process using mlua. Lua 5.4.8 is vendored into the executable, with all
standard libraries including debug. The Lua-source/binary ABI is 4. Engine IPC
uses version 2, a JSON handshake negotiating MessagePack (or JSON) and ordered
arrays of calls/results on an
inherited socketpair (Unix) or named pipe (Windows). Only Rust opens the channel.
The worker registers request, command, scope_index and run_process. Scope indexing
calls the Rust syntax parser locally; command protects its Lua callback and sends
begin/commit/abort to the host. CLI --run uses this same process/host path.

The Rust worker reads and writes framed messages using binary Rust stdio. Every
editor request gets a fresh VM, with SDK chunks compiled while waiting for work.
Its private Rust context retains captured project stores until that context is
discarded. A VM change clears source runtime aliases, while captured bindings
remain available in their original stores; none enters the saved publication.
User print/io.stdout output goes to stderr during protocol requests. CLI scripts
retain stdout, stdin, arguments and exit codes. Interactive workers share the
foreground terminal process group; the parent forwards received termination
signals. The CLI object adapter holds one
VM for one complete CLI command; its intermediate object handles never escape
that worker. Its process loop and framing are also Rust.

Rust validates Lua transport tables before conversion: arrays must be dense,
objects must have string keys, mixed keys and raw nonfinite numbers are rejected,
and cycles or nesting beyond 128 levels return errors. JSON null remains the
SDK's empty table sentinel in both directions.

mlua handles protected calls and memory limits. A caught heap exhaustion prevents
semantic commit; cancellation and deadlines kill the process. Pure Lua modules
remain supported through package.path. The C-module searchers are disabled and
report an explicit unsupported-module error. External Lua and LuaRocks entry
points are unsupported. typeql-dev check exercises the single runtime path.

Under `TYPEQL_STORAGE_TRACE`, every completed build/request reports engine call
counts, frame bytes, host/transport/Lua time and top methods by count and time.
Module declaration notifications use bounded one-way frames. A request flushes
preceding notifications and returns the result of that exact call. Definition
and lexical metadata writes are synchronous, so their errors surface at the
write rather than a later read or commit. A failed metadata write aborts the
command before commit. The transport has no query memo, deferred request queue,
or placeholder replies. Immutable formula results and exported constructor
outputs are reused by the native store.
Set `TYPEQL_ENGINE_ENCODING=json` to compare wire serialization. Both encodings
keep the same bounded Content-Length framing and ordered packet shape.
There are no restart/rebind/model-pending control failures. Callable restore is
validated before registry reuse; input races abort the request. HTTP returns 409,
and LSP returns ServerCancelled with retriggerRequest for a changed-input report.

The application and worker transport use the same sorted JSON object contract.
Enabling `serde_json/preserve_order` only in the embedding application would
change canonical identity keys when Lua tables enumerate keys differently.

Native failures return a message and a stable code: `input-conflict`, `storage`,
`invalid-request`, `resource-limit` or `internal`. Lua preserves
these as error objects and never classifies worker control by message substring.
Core functions carry `CoreError` through the call graph; ordinary string errors
become invalid requests, never input-conflict based on their text.
Rust retains command-invalidating failures even when a user callback catches the
Lua error. Failures are recorded only within the current command and cleared on
begin. Aborted request VMs are discarded before a replacement process serves more work.

Lua/Rust conversion uses a strict traversal over mlua values, preserving the SDK
array marker, empty objects, false and null. Recursive or unsupported values are rejected. No custom
Lua FFI bridge or allocator exists. The optional Rust allocation tracker is
installed by the application executable; the core library declares no global
allocator. Rust panic containment remains at the semantic Engine entry point.

## Wire contract and remaining internal adapters

`protocol/explorer.schema.json` is the Explorer response contract. Rust validates
worker results against it; `web/server/generate-contract.ts` generates the browser
types and detects stale generated output during build/tests. Views are complete
responses; compact dictionaries and expired server-session resets were removed.

The primary SQL renderer and branch inference match typed formula variants.
Compatibility formula accessors take a closed `Field` enum; required IDs/text
return errors. Internal request adapters still use JSON values in several modules.
Explorer view derivation still lives under `core/src/explorer`;
presentation is independent of Explorer, and inspection no longer calls the UI.
Rust embedders create an explicit `Engine`; a production call outside an entered
engine returns an error instead of silently creating an in-memory database.

## Saved-file performance checks

The old in-process/overlay comparator was removed with migration step 1.
Saved-file incremental behavior is covered by the active saved_rebuild LSP/CLI
suite. The isolated 20k budget and measurements are scheduled for step 7 in
[migration-plan.md](migration-plan.md). The public CLI benchmark command remains
available for explicit saved-model diagnostics.

Keep the existing saved-file 2k fixture and 20k one-edit-to-hover test for historical
comparisons, including the original 20k one-second threshold. Additional large-module,
popular-name, mass-edit and cold-build scenarios supplement them. Record any required
API fixture adaptation and distinguish historical single runs from new three-run
medians. Parsing/Lua execution, affected graph traversal, type/plan computation and
storage writes are measured separately; preserving benchmarks does not require
running latency measurements for every migration change.

The retained factory DSL temporarily tags name metadata with `declaration_phase`
(`module` or `factory`) so replacing a factory preserves top-level declarations.
Ownership comes from authenticated `declared_by`, never the source location.
Remove this phase tag with factory replay in migration steps 2/4; it is not a
separate ownership index or table.

The saved-only worker reuses its loaded SDK, while command completion releases
module environments, registries, source indexes and Explorer registration handles.
Weak facade metadata follows live command objects or CLI transport handles. The
retained `bind_callable` bridge reconstructs a selected callable from persisted
lexical scopes; ambiguous same-line candidates fail closed. It never recovers
live user upvalues for this selection. This reconstruction and its factory DSL
metadata are removed in migration steps 4/5, rather than becoming a target resolver.
