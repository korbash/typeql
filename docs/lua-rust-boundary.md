# Lua and Rust responsibilities

TypeQL's Lua code is the language adapter. User model and query modules are Lua
programs: they may import modules, call other Lua functions and assemble symbolic
formulas. The native command entry point invokes a protected Lua callback; semantic algorithms
do not execute user formulas. After construction, Rust owns set
algebra, applicability, type inference, formula transformations, dependencies,
reverse recovery and SQL compilation.

## Lua adapter modules

The modules under `lua/typeql/` have the following roles.
The files remain separate where they have distinct callers or lifetimes.

Lua may reject malformed declaration tables or invalid handles and turn native
status flags into API errors. These adapter checks do not derive types or walk
query dependencies; the semantic decisions and records belong to Rust.

| Modules | Reason for Lua | Rust boundary |
| --- | --- | --- |
| `init`, `project` | Public constructors, module registries, invoking user formula callbacks and associating Lua declarations with a project. | Metric creation, schema inference, storage validation and reverse binding use native requests. |
| `metric`, `dimensions/core`, `dimensions/schema` | Metatables, overloaded Lua syntax, argument tables, formula composition, declaration callbacks, handles and lexical import interfaces. Folding a user list into symbolic union/product/formula nodes constructs a declaration; the Rust engine performs each set operation. | Types, narrowing, applicability, row operations, public members, grouping, identity references and catalog lookup/validation are native. |
| `dimensions/scope`, `function_metadata` | Only the executing Lua program can supply locals, upvalues, closure identity, function parameters and declaration positions. | Scope supplies declaration IDs, local/outer/import provenance and lexical depth; `scope.rs` ranks and selects candidates. |
| `dimensions/set`, `dimensions/builtins`, `dimensions/temporal`, `types`, `result_type` | Lua dimension handles, builtin names, aliases, operator overloads and conversion of native type keys back to handles. | Set inclusion/equality/emptiness, literal predicates, temporal precision, storage capabilities and result inference are Rust operations. |
| `ast`, `graph`, `model_reference` | Stable native IDs must be associated with actual Lua objects. The adapter pins referenced callbacks/handles, marshals tables and supplies exported result names. | Typed formula nodes live in the Rust arena; Rust closes dependencies and registered plans. |
| `fields`, `contract`, `util` | Normalize the supported Lua table forms, capture declaration metadata, freeze public tables, pack varargs and keep weak object state. | These helpers do not infer types, resolve dependencies or render SQL. |
| `namespaces` | Lua module exports, namespace handles, ordinary import tables, closures and declaration provenance. | Namespace applicability and candidate precedence are calculated in Rust. Lua discovers exports and supplies their declared namespace order. |
| `native`, `json` | Load the preloaded `typeql._host` module, marshal Lua tables and serialize external JSON. | Rust implements `request`, protected `command`, local `scope_index`, `run_process` and ABI checking. Rust also owns process framing and all engine transport IO. |
| `compiler`, `conformance`, `ir`, `reverse` | Wrap native results in the public Lua API and translate IDs to handles. Reverse recovery may invoke an explicitly supplied Lua builder. | Compilation, storage comparisons, IR structure and inverse analysis are native. |
| `inspection`, `inspection_expression`, `inspection_graph`, `inspection_registry`, `relationship_graph`, `presentation` | Describe original Lua declarations, format their symbolic source notation, attach links/comments and map exported paths to UI cards. Bounded structure/lineage walks describe existing objects for display; they do not drive compilation or query dependency resolution. | Compact type presentation, equivalent graph nodes, set closure, lattice reduction, applicability and nearest types are calculated in Rust. |
| `interaction`, `explorer`, `query_document` | Invoke ordinary Lua functions, normalize interactive arguments, generate Lua examples and write/share preview artifacts. | SQL and semantic inspection are obtained from the native engine; Lua does not evaluate the query. |
| `lsp/session`, `lsp/evaluator`, `lsp/sandbox` | Load drafts in a private require graph, instrument lexical probes and invoke Lua chunks/closures at the actual source location. Local projects use normal Lua; the optional restricted policy exposes read access with a Lua heap limit. | Rust owns parsing, worker generation invalidation, process deadlines and semantic queries. |
| `lsp/completion`, `lsp/hover`, `lsp/definition` | Map runtime Lua handles, lexical names and declaration locations into editor responses. | Applicability and inferred types come from the same native APIs used by model code and the web. |
| `paths` | Normalize paths, file URIs and Lua source locations. | Filesystem paths are adapter data, not type rules. |
| `runtime/run`, `runtime/cli_request`, `runtime/lsp_request` | Execute scripts/callbacks and map CLI object handles to Lua values. | Rust owns the worker loop, process framing, command commit/rollback, cancellation and command failure codes. |
| `runtime/definitions` | Observe Lua IO, describe facade objects/upvalues and restore requested closures from parsed source and durable lexical bindings. It temporarily wraps IO while executing a callback and restores the wrappers afterward. | Rust owns canonical identity keys, application keys, dependency invalidation and the decision whether observed effects allow reuse. Lua still marshals facade identity records and restores their object graphs. |

## Canonical core data

Canonical Rust records now use the transactional redb object tables described
in [redb storage](redb-storage.md). Decoded records live for one command. The Lua
facade and durable restart limitations are listed there explicitly.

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
  run in Rust. Lua stores executable wrappers. Tuple construction/projection can
  carry an explicit semantic target type, which inference checks. Some arithmetic
  draft construction and public-method normalization still live in Lua.
- JSON-like `Value` requests and responses still exist at serialization and
  dispatch boundaries. Lowering builders can construct transport nodes before
  interning them; persistent formula storage validates and types them.

New semantic algorithms belong in Rust. Lua additions should be justified by a
Lua runtime object, declaration/formula construction, table serialization,
lexical scope, or presentation of Lua source/provenance. Arbitrary Lua execution
must stay on the adapter side of this boundary.

## Native failures and Lua memory errors

LSP and HTTP queues own a long-lived Rust `EngineHost` on one dedicated thread
(`app/src/engine_host.rs`). Its saved Engine retains the redb handle and cache;
private overlay Engines are copied from committed saved state and retired when
the buffer generation changes. Commands belong to authenticated private-channel
sessions. EOF aborts the client's command and unblocks waiting sessions.

`ModelBuilder` builds the saved model in a separate disposable Lua process on
initialization and saved-input changes. Editor cancellations and unsaved edits
only kill request processes. Requests wait cancellably for the builder, then use
a saved or overlay Engine. Each queue keeps a replacement process with compiled
SDK modules ready. Cancellation immediately kills the active process group.

The SDK uses one backend: native.lua requires typeql._host, registered by Rust
in a worker process using mlua. Lua 5.4.8 is vendored into the executable, with all
standard libraries including debug. The Lua-source/binary ABI is 3. Engine IPC
uses version 2, a JSON handshake negotiating MessagePack (or JSON) and ordered
arrays of calls/results on an
inherited socketpair (Unix) or named pipe (Windows). Only Rust opens the channel.
The worker registers request, command, scope_index and run_process. Scope indexing
calls the Rust syntax parser locally; command protects its Lua callback and sends
begin/commit/abort to the host. CLI --run uses this same process/host path.

The Rust worker reads and writes framed messages using binary Rust stdio. Every
editor request gets a fresh VM, with SDK chunks compiled while waiting for work.
User print/io.stdout output goes to stderr during protocol requests. CLI scripts
retain stdout, stdin, arguments and exit codes. The CLI object adapter holds one
VM for one complete CLI command; its intermediate object handles never escape
that worker. Its process loop and framing are also Rust.

mlua handles protected calls and memory limits. A caught heap exhaustion prevents
semantic commit; cancellation and deadlines kill the process. Pure Lua modules
remain supported through package.path. The C-module searchers are disabled and
report an explicit unsupported-module error. External Lua and LuaRocks entry
points are unsupported. typeql-dev check exercises the single runtime path.

Under `TYPEQL_STORAGE_TRACE`, every completed build/request reports engine call
counts, frame bytes, host/transport/Lua time and top methods by count and time.
Definition and lexical-snapshot writes are copied immediately into bounded
transport batches. Namespace indexing sends semantic-ID inputs as batches to
the existing Rust expression evaluator; the returned IDs are used only by that
index construction. Reads observe preceding writes; commit is a separate barrier
after all deferred results succeed. Abort discards queued writes. Set
`TYPEQL_ENGINE_BATCH=0` to measure individual writes with the same protocol.
The Rust transport also reuses semantic-ID results within a command, bounded to
32 MiB. Keys include the expression handle, complete graph options and per-entry
metadata. The host's source epoch invalidates results when canonical source data
or runtime aliases change; binding a different Engine, command boundaries and
failures clear them too. `TYPEQL_ENGINE_MEMO=0` disables this reuse for comparison;
trace output includes the number of reused results.
Union, storage-capability and named-path queries also reuse Rust replies for
immutable set keys and an identical known-node inventory. A different inventory needs its own reply;
packets containing new declarations always reach the host.
The same command/Engine boundaries and memory bound apply to both caches.
Set `TYPEQL_ENGINE_ENCODING=json` to compare wire serialization. Both encodings
keep the same bounded Content-Length framing and ordered packet shape.
The host consumes restart/rebind failures, notifies the independent builder and
returns an internal `model-pending` / `binding-pending` retry signal. Callable rebindings execute in
a private overlay and cannot overwrite the saved model.

The application and worker transport use the same sorted JSON object contract.
Enabling `serde_json/preserve_order` only in the embedding application would
change canonical identity keys when Lua tables enumerate keys differently.

Native failures return a message and a stable code: `restart`, `rebind`,
`input-conflict`, `storage`, `invalid-request`, `resource-limit` or `internal`. Lua preserves
these as error objects and never classifies worker control by message substring.
Core functions carry `CoreError` through the call graph; ordinary string errors
become invalid requests, never restart/rebind/input-conflict based on their text.
Rust retains command-invalidating failures even when a user callback catches the
Lua error. Failures are recorded only within the current command and cleared on
begin. Aborted request VMs are discarded before a replacement process serves more work.

Lua/Rust conversion uses mlua serde, preserving the SDK array marker, empty
objects, false and null. Recursive or unsupported values are rejected. No custom
Lua FFI bridge or allocator exists. The optional Rust allocation tracker is
installed by the application executable; the core library declares no global
allocator. Rust panic containment remains at the semantic Engine entry point.

## Wire contract and remaining internal adapters

`protocol/explorer.schema.json` is the Explorer response contract. Rust validates
worker results against it; `web/server/generate-contract.ts` generates the browser
types and detects stale generated output during build/tests. Both compact and full
views, including an expired-session reset, are represented explicitly.

The primary SQL renderer and branch inference match typed formula variants.
Compatibility formula accessors take a closed `Field` enum; required IDs/text
return errors. Internal request adapters still use JSON values in several modules.
Explorer view/session implementation still lives under `core/src/explorer`;
presentation is independent of Explorer, and inspection no longer calls the UI.
Rust embedders create an explicit `Engine`; a production call outside an entered
engine returns an error instead of silently creating an in-memory database.
