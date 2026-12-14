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

Lua passes the predicate in `D:declare("f", T, {when = P})` as a symbolic
input. Rust validates the predicate and infers the property's type on each
receiver according to [semantics §2.4](semantics.md#24-условное-базовое-свойство).
The declaration keeps its original domain and name.

Static formula checks trust the declared data constraints. The consumer's
executor checks each [incoming update](fact-contracts.md#хранение-и-проверки)
before combining operations on a key. Independently, [`data-tests`](data-validation.md)
generates checks against published data. Neither process supplies values
to Lua or changes the compiler's type assumptions.

## Lua adapter modules

The modules under `lua/typeql/` have the following roles.
The files remain separate where they have distinct callers or lifetimes.

Lua marshals declarations and reports native failures as API errors. Rust
validates declaration options, names, roles and types and resolves dependencies.
The Lua adapter never reads local variables or upvalues. It sends executed
file-scope facts such as `tq.use` and the access file from `debug.getinfo`.
Positions are used for diagnostics and navigation.

| Modules | Reason for Lua | Rust boundary |
| --- | --- | --- |
| `init`, `runtime/declarations`, `dimensions/core` | Constructors, symbolic handles, overloaded Lua syntax, argument records and callbacks invoked with symbolic arguments. The adapter emits those records in batches. | `module_graph` resolves declarations, member/call/operator nodes, physical sources and reverse bindings. It decides whether a field is prepared locally or published. |
| `dimensions/scope` | Obtains file provenance and declaration positions. | Rust resolves file imports and candidates. |
| `dimensions/set`, `dimensions/builtins` | Lua dimension handles, built-in names and operator overloads. | Set inclusion, equality, emptiness, literal predicates, temporal precision, storage capabilities and result inference are Rust operations. |
| `dimensions/set`, `util` | Normalize named product fields and freeze public tables. | These helpers do not infer types, resolve dependencies or render SQL. |
| `namespaces` | Lua module exports, namespace handles, import arguments and access-file provenance. | Rust validates namespaces and import options and selects metric candidates. |
| `native`, `json` | Load the preloaded `typeql._host` module, marshal Lua tables and serialize external JSON. | Rust implements `request`, protected `command`, and ABI checking. Rust also owns process framing and all engine transport IO. |
| `lsp/session`, `lsp/sandbox` | Load saved modules in a private require graph during rebuild. The optional restricted policy limits file access and Lua heap use. | Rust owns parsing, worker generation invalidation, process deadlines and saved editor queries. |
| `paths` | Normalize paths, file URIs and Lua source locations. | Filesystem paths are adapter data, not type rules. |
| `runtime/run`, `runtime/cli_request`, `runtime/lsp_request` | Execute scripts/callbacks and map CLI object handles to Lua values. | Rust owns the worker loop, process framing, command commit/rollback, cancellation and command failure codes. |
| `runtime/definitions` | Invoke exported Lua functions and marshal callable descriptors and handles. Loose scripts can supply compiled parameter names. | The Rust syntax parser reads saved callable signatures and default-argument syntax. Rust owns constructor eligibility, code versions, canonical arguments and saved whole-call outputs. |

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
- `Domain:case` records an ordinary method call. Rust decodes ordered direct
  receiver, condition, value and default Cell inputs into the same owned body
  used for saved substitution. The receiver is a dimension; conditions are Bool
  expressions, and `e:is(S)` narrows `e` in its branch value (and `e` without `S`
  in later branches). The receiver retains its original domain and source.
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

The worker rejects semantic reads in construction scope before contacting the
engine. The SDK gate constructs each example in a fresh process. The dimension
examples run their value and SQL assertions separately in
'examples/dimensions/verify.lua'.

## Native failures and Lua memory errors

CLI, LSP and HTTP connect to one workspace-owner process. Its dedicated Rust
EngineHost retains the saved redb handle and caches; client Engines use a shared
immutable foundation and private sparse pages. Each context serializes its own
work and retains its stale set through cancellation. Connection closure releases its pools; liveness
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
definition, diagnostics, Explorer and saved SQL read the published revision
without running Lua. SDK navigation uses the callable index paired with that
revision. Project-only edits reuse the index. The editor returns an empty reply
if the model cannot answer at a position. Cancellation kills the active process group.

The SDK uses one backend: native.lua requires typeql._host, registered by Rust
in a worker process using mlua. Lua 5.4.8 is vendored into the executable, with all
standard libraries including debug. [sdk.json](../sdk.json) records the Lua-source/binary ABI.
The [engine IPC version](../protocol/src/engine.rs) covers the MessagePack identity handshake and ordered batches of
calls and results on an inherited Unix socketpair or Windows named pipe. Rust
opens and owns the channel.
The worker registers the declaration transport, protected commands, file facts
and saved-source callable metadata. The protected command sends begin, commit
and abort to the host. Storage operations run inside that command.
The worker observes SDK imports after Begin, including modules already loaded
in the VM. CLI --run uses the same command path.

The Rust worker reads and writes framed messages using binary Rust stdio.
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
preceding notifications and returns the result of that exact call. Metadata
writes that need an immediate result use synchronous requests. A failed metadata
write aborts the command before commit. The transport has no query memo, deferred request queue,
or placeholder replies. Immutable formula results and exported constructor
outputs are reused by the native store.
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

The SQL renderer and branch inference use typed formula variants. The saved
reader derives Explorer views in Rust and serializes them for the browser.
JSON adapters remain at the Explorer response and Lua transport boundaries.
Rust embedders enter an explicit Engine before calling semantic operations.

Begin supplies ordinary Lua export descriptors. A provider can export a
function through a namespace while returning only `true` from `require`. A
cached require restores that return value without rerunning the provider. The
saved descriptor lets `ns.fn` recover the shared callable wrapper. The lookup
emits `namespace_callable_used` to record the provider’s Lua execution version.

Moving these descriptors to the Lua execution layer would allow the worker to
build the callable table from fresh and cached provider exports. That would also
need a project-wide lookup for already saved providers that were never required
in the current worker. It must restore aliases and register the same code
input without replaying providers or asking Rust for semantic state.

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

