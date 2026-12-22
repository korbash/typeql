# Lua and Rust responsibilities

Lua runs the author's code and records symbolic declarations. Rust resolves
names, infers types, tracks dependencies and selects SQL plans. For instance,
Lua sends the predicate in `D:declare("f", T, {when = P})` as an input.
Rust uses it to infer the property's type on each receiver while retaining
the original name and declaration domain ([semantics §2.4](semantics.md#24-условное-базовое-свойство)).

This guide maps [architecture §§4–7](architecture.md#4-lua-и-граница-с-rust) to the implementation.
The [architecture review](architecture-review-plan.md) tracks checks for the
invariants below.

## From a save to a read

1. **Record.** A save records pending work. The Rust [workspace builder](../app/src/model_builder.rs)
   also checks for changed, added and removed files before servicing requests,
   so it can recover missed notifications. Only saved sources participate.
2. **Build on demand.** The next request or explicit `rebuild` triggers a
   rebuild if needed. Rust schedules [module execution](../core/src/storage/modules.rs)
   and recomputation of affected cells. The [Lua worker](../app/src/lua_worker.rs)
   runs the modules that need execution. Changes to semantic results propagate
   through the graph without replaying Lua readers.
3. **Publish.** The builder replaces a module's previous declarations
   atomically. The [host](../app/src/engine_host.rs) pairs the published model
   with the SDK index for that revision. A failed transaction cannot publish
   a partial revision. A source error can yield a revision with diagnostics.
   Only declarations known to be valid for the saved source can survive recovery.
4. **Read.** CLI, LSP and HTTP requests wait for the rebuild covering their
   saves. A [published reader](../core/src/read_model.rs) holds a consistent
   snapshot for the request. Hover, definition, completion, diagnostics,
   Explorer and SQL read that revision without running Lua. An unresolved
   editor position can yield an empty answer.

## What crosses the boundary

Each [saved module](../lua/typeql/lsp/session.lua) runs in its own
[environment](../lua/typeql/lsp/sandbox.lua) with global `tq` and private
copies of the allowed standard library tables. Model code has no `require`,
`io` or `os`. Its inputs are the saved sources. Ordinary Lua
values can drive loops and branches. Metric values, inferred types and
semantic checks stay symbolic. Express dependent choices with TypeQL
`case` or `choose`. Using symbolic objects in Lua conditions, logical
operations or loop controls violates
[semantics §3.3](semantics.md#33-условия-typeql-и-выполнение-lua).
Automatic diagnosis of these uses is deferred.

| Lua adapter | Information sent to Rust | Rust responsibility |
| --- | --- | --- |
| [Dimensions](../lua/typeql/dimensions/core.lua) and [declarations](../lua/typeql/runtime/declarations.lua) | Constructors, operators, member accesses, method calls and symbolic arguments in ordered batches | Validate [message types](../core/src/lua_boundary.rs) and construct the [declaration graph](../core/src/module_graph.rs). |
| [Namespaces](../lua/typeql/namespaces.lua) and [source locations](../lua/typeql/dimensions/scope.lua) | Executed file-level `tq.use`, default namespace, qualified views, access file and positions | Resolve visible candidates using the file and receiver. Positions support diagnostics and navigation. Lua locals and captured values play no part in metric selection. |
| [Exported functions](../lua/typeql/runtime/definitions.lua) | Callable descriptors, reads, calls, arguments and results | Track execution dependencies and validate reuse of [whole-call outputs](../core/src/storage/calls.rs). |
| [Tables](../lua/typeql/table.lua) | Row declarations, binding equations and publication requests | Check [physical contracts](../core/src/cell_evaluation/contracts.rs) against completed logical results. Planning selects an implementation at query time. |

A provider publishes a Lua function in a namespace. A consumer can get
the namespace explicitly with `tq.namespace` or import metrics with a
top-level `tq.use`. Creating a namespace, publishing an object or calling
`tq.set_default_namespace` leaves metric visibility unchanged. The import
options affect metric names only. For example, a prefix leaves the name
of an exported function intact.

The SDK ships standard modules. They are ordinary model Lua files included
in every project and publish functions in the reserved namespace `std`,
for example `local cube = tq.use("std").cube`. The cube factory is such a
function and is not built into the engine. Model code still has no `require`.

An import by itself creates no execution dependency. Reading or calling
an exported function creates one on its provider. If the function is
unavailable, the builder can defer the caller until the provider is
available. See [architecture §4.3](architecture.md#43-модули-и-вызовы-между-модулями)
for missing exports and cycles. See [Lua values](lua-values.md) for the
distinction between an omitted field and an explicit null argument.

### Reusing exported calls

[Architecture §4.3](architecture.md#43-модули-и-вызовы-между-модулями) permits
reuse only when the result is provably independent of mutable state. Rust
keys an eligible call by its exported function, environment version and
[canonical arguments](../core/src/storage/calls/code.rs).

For example, after `local cost = D:declare('cost', T)`, a call `fx.mk(cost)`
executes again. The declaration key omits the type and condition. Its domain
can also change during recomputation. The key alone cannot establish that the
argument still denotes the same declaration cell. The ordinary read in
`fx.mk(D.amount)` supplies an expression cell and its view. An unchanged
read can still yield a hit.

[Saved outputs](../core/src/storage/calls.rs) use private slots in first
publication order. A slot stays with its result when a name changes during
recomputation. A hit also retains the private roots of nested calls. Neither
the slot nor the publication order enters a formula or a public key.

Rust can restore saved result cells and names without invoking a closure.
If execution needs a missing closure after a worker restart, the builder
can run the provider again.
Each cross-file invocation gets its own [copy of captured Lua state](../lua/typeql/lsp/callable_environment.lua).
This covers the sandbox's ordered `pairs` iterator. Arbitrary stateful
iterators implemented in C have no such guarantee.

The [model sandbox](../lua/typeql/lsp/sandbox.lua) orders ordinary table
keys by number, string, boolean, then object. Preloaded functions and the
main thread have fixed positions. For other objects the
[Lua worker](../app/src/lua_worker/protected_call.rs) compares creation
order. Copies of captured state are created in deterministic key order.
The worker forgets an object's place when Lua frees it. Addresses and
allocation counters stay private to the worker.

For objects without an explicit `__tostring`, `tostring` and `%s` use the
type or `__name` and a number assigned on first display, e.g. `Item: #1`.
Each module execution and each exported call starts its own display count.
Iterating a table does not consume display numbers.

## Ownership and identity

- **Transport.** Temporary addresses connect records during construction.
  Rust discards them at the end of the Lua execution unit.
  Exported closures retain references to cells or names for the objects
  they capture. A transport address, ordinal, UUID or source position must
  never contribute to a semantic hash.
- **Model.** Rust computes `CellId` from the operation, inputs and literals.
  [Formula cells and their results](../core/src/storage/cells.rs) are immutable.
  Type inference uses input types and, for narrowing, the relevant formulas.
  The result belongs to the cell. Reusing the cell also reuses its type.
  Mutable names and source regions are separate. The reverse links are
  `cells.users` and `names.users`. Rust can check a local dimension's parent
  before publication using the structural `CheckDimensionParent` operation.
- **Selection.** The [name reader](../core/src/storage/name_reader.rs) takes
  its view of names from the current revision. Each access retains its own
  namespace view ([semantics §§7–8](semantics.md)).
- **Query.** Published bindings provide physical alternatives. Query
  freshness, statistics and budgets constrain planning independently of
  logical identity. [SQL generation](sql-generation.md) describes the
  direction of these dependencies. M1–M3 remain the default. Row-cost
  search requires [explicit selection](data-validation.md).

### Model revisions and source revisions

A model revision identifies a published graph built from saved code.
In the [target contract for primary facts](fact-contracts.md), a source
revision orders states of one key. A late delivery can add a state to
`history.User` without changing `shop.User`. The identity set
`identity.User` includes keys whose latest state is `Deleted`.

The history contract and `:current()` are planned. The user declares
the history branches and references in Lua. Selecting the latest state
and inferring its live fields belong to TypeQL. A Lua module never reads
batches to decide which fields to declare.

## Navigation

[Source regions](../core/src/storage/source/accesses.rs) associate executed
field tokens with their uses. [Hover](../core/src/read_model/accesses.rs)
shows the published result of the application cell. A narrower type that
exists only during evaluation of a `case` arm has no separate saved result.
Definition follows the selected declaration. Conflicting executions of
one token yield no unique target. Syntax recovery can fill gaps where
execution supplied no evidence, for example in unfinished expressions.

For a prepared image field, Rust records the assignment token on the
`PreparedField` name and indexes it in the file that performed the write.
The [origin lookup](../core/src/storage/selected_member.rs) follows the
receivers even after later fields have been added. All possible origins
must agree on the same assignment site. Distinct tokens on one line can
refer to different writes. Ambiguous sites yield no definition. These
token coordinates serve navigation and stay outside `CellId`.

An exact declaration token follows formatting edits. Some publications
have only a line number. If formatting splits that line's tokens across
several lines, the location becomes unresolved. Paths through a shared
`case` operand reuse common suffixes. A long `case` with many distinct
reads may still require a separate `MemberPath` for each one.

## Formula views

Hover and Explorer show a compact formula for a computed metric, preserving
the selected names. If a local `numerator` refers to `Deal.profit`, the Lua
expression `numerator / Deal.revenue` appears as `Deal.profit / Deal.revenue`.
Explorer can expand definitions on request. Rendering reads the published
graph and may shorten a formula with an ellipsis. The [renderer](../core/src/read_model/formula.rs)
limits traversal to 512 steps and depth 40. The output limits are 1 KiB
for hover and 16 KiB for Explorer.

Explorer can also request the author's saved Lua statement. Rust omits
this optional snippet if the declaration cannot be located unambiguously,
for example when several statements share its line, or if it exceeds
16 KiB. Editing comments or indentation can change the snippet while
leaving the formula's identity intact.

## Runtime and errors

The Rust worker embeds Lua via `mlua`. The SDK's [native adapter](../lua/typeql/native.lua)
loads the preloaded `typeql._host` and checks the ABI recorded in [sdk.json](../sdk.json).
Rust owns the [private channel](../app/src/engine_transport.rs) and
[versioned MessagePack frames](../protocol/src/engine.rs). Declaration
notifications are batched. Calls that need a reply flush preceding
notifications. The [Explorer schema](../protocol/explorer.schema.json)
governs browser responses separately. The [SDK upgrade notes](architecture-review-plan.md#обновление-sdk)
cover the ABI, disposable model cache and versioned fingerprints.

Protected commands delimit commit and abort. The worker monitors execution
and Lua memory. Catching a memory exhaustion in a callback cannot make the
failed command commit. The native adapter preserves the message and
[error code](../core/src/error.rs) for failures such as `input-conflict`,
`storage`, `invalid-request`, `resource-limit` and `internal`.

ABI 27 passes a root's required key type in its dimension declaration.
A subset passes the parent without supplying a key. The worker and Lua library
must be upgraded together. Opening the model rebuilds the disposable cache
(schema 84, semantics 63) from the saved sources. See the [root key and shared
number example](dimensions-and-images.md#единый-номер-для-двух-баз).

## Verification

The [saved rebuild tests](../app/tests/saved_rebuild.rs) cover deferred
execution, coalesced saves, rollback, formatting changes and the historical
2k fixture. The [20k worker test](../app/src/worker/tests.rs)
`change_propagation_full_twenty_thousand_declarations` has a one-second
budget for hover after the save notification and requires a separate
isolated release run.
Track those results separately from new workloads. The
[migration test log](migration-test-decisions.md) records earlier designs
and results for their respective revisions.
