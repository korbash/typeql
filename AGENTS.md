# Source of truth

Language semantics: [docs/semantics.md](docs/semantics.md). Target architecture:
[docs/architecture.md](docs/architecture.md); its SQL planning and printing part is refined by
[docs/sql-generation.md](docs/sql-generation.md), reached by [docs/sql-generation-plan.md](docs/sql-generation-plan.md).
They override every other document,
comment, plan and the existing code. Read the relevant one before changing
semantics, the engine, storage, recomputation or the Lua/Rust boundary. If code or a
task contradicts them, follow them and report the conflict; do not silently keep
the old behaviour.

Key rules:

- Facts, dimensions (sets of facts) and metrics (functions). There is no "model"
  entity; the metrics of a dimension are determined by their domains and visibility.
- `f(null) = null`; `x ∉ A ⇒ f(x) = null`. A metric used as a dimension means
  `Defined(f)`; `false`, `0` and `""` are values. `contains`/`is_null` are checks,
  not metrics. Null grouping keys are dropped before aggregation.
- Independently declared roots are disjoint. `tq.dimension()` declares a root; `tq.dimension(T)` declares a subset of an eligible built-in or declared base and preserves fact identity. Subtyping is semantic:
  `A <: B ⇔ Empty(A ∩ ¬B)`. Without a provable narrowing the wider type stays.
- Base properties are named immediately with `Dimension:declare(name, type)`.
  Only declared bases (including base descendants) admit `:declare`; derived dimensions admit formulas. A relation may return a derived union.
  Anonymous base properties are absent; computed expressions may be anonymous.
  For a published receiver, `Receiver.name = expression` publishes a metric on that exact domain, using
  `tq.set_default_namespace(ns)` or `Receiver:with_namespace(ns)`.
- Object keys are `(namespace, name)`; metric keys include the exact declaration domain.
  A static type hash cannot identify that domain; different formula hashes do not
  prove unequal sets. Report a duplicate only for proven equal domains, and
  distinguish unproved compatibility from equality.
  `ns.user` reads a non-metric object; `Purchase.user` resolves a metric. A precise
  key permits one publication, even for the same object. Factories need distinct
  keys. Rebuilding replaces the module's previous declarations atomically.
- `tq.file_namespace(name?)` returns an ordinary globally addressable namespace
  keyed by the file path and optional suffix name. Creation does not import it.
- All six aggregates (`sum`, `count`, `uniq`, `avg`, `min`, `max`) skip null values
  and return `null` when no observations remain. Their types include Null unless
  nonemptiness is proven. Count over facts counts existing facts even if a separate
  value is null. The result domain follows the `by` keys. Publishing an aggregate
  on `Bot` sets its declaration domain to `Bot`; a bot without observations and
  every user outside `Bot` get `null`.
- Relations are declared only on the many side as single-valued metrics
  (`Deal.buyer`). There are no reverse collections such as `User.deals`;
  aggregate with `by` and publish the result as an ordinary metric.
- `by = key` uses a scalar metric or a tuple-valued metric. Aggregates introduce no names. `key:image()` enumerates distinct non-null output facts; `:defined()` selects input facts. Named tuples supply roles; `key:image{"buyer", "day"}` names positional projections and `email:image{"address"}` names the scalar identity projection. A tuple with a null component is still a fact.
- Prepare image fields and measures locally. Assigning the dimension to a namespace publishes the object and all prepared fields atomically, in the default metric namespace or in `reports` with `shop:with_fields_in(reports).Days = Days`. A published alias adds only an object key. Returning a local image displays its prepared fields and applicable visible metrics using the ordinary candidate selection. A qualified receiver view reads only published metrics from that view.
- The public API has one spelling per operation. Absent: `tq.cube`, `:cube()`, `:keys`, `tq.pair`, `tq.ns`, `tq.intersect_types`,
  the function forms `tq.defined`, `tq.as_type`, `tq.literal`, `tq.second`…`tq.year`,
  `tq.is_dimension`, `tq.is_metric`, and the methods `nest`, `assign`, `drop`,
  `describe`, `alias`. Use `tq.namespace` and the methods `x:defined()`,
  `x:as_type(T)`, `a:literal(v, T)`, `x:to_second()`…`x:to_year()`.
- `tq.String(T)` denotes strings that can be parsed as a supported target type
  such as `tq.Date`, `tq.Number`, `tq.Integer` or `tq.Time`.
  `tq.String` is the unrestricted string type. `tq.NonZeroNumber` is a separate promise.
- A cube is a Lua factory built from grouping, aggregates and `tq.one_of`. Each rolled role has type `T | Unit`. `tq.unit` is the typed ALL marker; the built-in display value is the string `"all"`. Preserve roles, level and typed keys (including the actual string `"all"` and real Unit-valued keys). The full grand-total row survives empty input. Ordinary no-key aggregation uses Unit. See semantics §6 and architecture §3.11.
- `tq.use(ns, {only, hide, rename, prefix, suffix})` is file-top-level only and
  returns the namespace for explicit access to non-metric objects. Options affect
  only metrics, not object names/access. Separate tq.import and Lua map are absent.
  Export/default alone does not import metrics. Mutual imports do not create execution dependencies.
- For same-name metrics in a namespace, proven inclusion in both directions means
  a duplicate key. Inclusion proved in exactly one direction permits both metrics
  without a witness of strictness. Proven disjointness also permits both.
  Incomparable overlapping domains and unproved compatibility are distinct
  registration errors, even without readers.
- Metric application uses only `x.name`; `x[metric]` and `metric(x)` are absent.
  A positional tuple role is read as `x[n]` with a Lua integer literal `1..n`; `.left`/`.right` are absent.
  The positional product of sets is flat and associative (`A * B * C` is a set of triples).
  Select full coverage before partial applicability, then the most specific domain.
  Ambiguity is an error; there is no per-fact dispatch, import-order priority or
  fallback on null. The selection is fixed in the expression. Builder methods remain.
- `x.name` reads a metric and `x:name(...)` calls a builtin method; the two never
  shadow each other; `_value` is the technical display setting. Reading a name that is only a
  method, or calling a name that is only a metric, is an error.
- Return a dimension for display: its facts are rows, visible applicable metric
  names are columns. There is no tq.result or separate select-column entity.
  Show direct metrics; related facts are references, not recursively expanded fields.
- `D._value = expr` accepts any well-typed TypeQL formula on D that SQL can return as one scalar per fact with a statically known column type. The cell may be NULL. Apply display only in the output projection. Reading `_value` inside a formula is invalid. Keep typed keys for grouping, images and inverse lookup. See semantics §7.8.
- Physical tables describe storage in the forward direction; logical cells and types
  never depend on them. SQL = plan + bindings. `D:materialized_as{database, table[, key]}`
  returns a local table whose rows are facts of `D`. A binding is an equation
  `expression over the row = formula over the fact`: `t.NAME = formula` is the short
  form (one column), `t[expression] = formula` the full form over `row.COL` of
  `local row = t:row{COL = type}` (physical types, once per table, not on a catalog)
  and literals; joins, relations, aggregates, images and windows are not row
  expressions. A `t:row` column with NULL bound short to a property without NULL is
  a check error. A full binding gives no row key; a table with one is only a source.
  `:with_inverse(f)` is the manual mode of the solver for both forms.
  `t.NAME = tq.unused` marks a column nobody reads, and `ns.NAME = t` publishes
  the table with all columns atomically. Columns are not metrics and live in no
  namespace; there are no raw columns without an equation; `declare` on a table is an error.
  Absent: namespace-driven columns, `source.columns`, returning tables from a model file, and builders or options in `from`.
  `D:from{tables}` lists the published tables that store `D` or its parts; a set has
  one `from`. A reference to another set is recovered through that set's own `from`
  (its tables are not repeated; no cycle through keys). Several tables of one set
  join by identity: inner when each stores all of `D`, left for a table declared
  over `D:filter(...)`. `D:materialized_as{database, table[, key], optional = true}`
  stores properties of all of `D` where a fact may lack a row: it is left-joined by
  identity without a presence guard, a missing row reads as all NULL (every `row.COL`
  is `declared | nil`, the short form included; only the join column of the identity
  is checked against its declared type), it lists no facts and gives no set
  key, so `from` also needs an enumerating table; `optional` over `D:filter(...)` is
  a check error. Literal arithmetic on Integer and Number is treated as exactly
  invertible. Rust infers the row
  key of each table (stored total injective metrics, by-key projections, cube levels,
  or an explicit trusted `key`) and recovers the promised properties by the finite
  rules of semantics §5.4.1. Where no rule applies the author attaches the inverse
  with `expr:with_inverse(f)` on the value formula or `t:with_inverse(f)` on the
  table (which rows are facts); there is no other manual recovery form.
  No synthesized `ROW_NUMBER()` row identity (docs/reverse-sources.md).
  Decode through the selected total injective metric. Its inverse is defined on its image. Rendered values (including Unit's `"all"`) do not identify facts or recover an arbitrary source row.
  Tables listed in `from` are a permission, not an order: a property may be stored in
  several of them, several may store the whole set, a binding with a computed formula
  implements that formula cell, and a stored measure of an image serves every read of
  the same aggregate cell (semantics §5.4.2). Matching is identity of formula cells.
  The compiler picks the tables per query by row operations (reads, joins, groupings,
  windows), ties by table name; the choice never changes rows. A table outside `from`
  is never read. Codecs, freshness, storage statistics and recomputing one stored
  measure from another are future work (docs/materialization-planning.md).
  User-declared data constraints are trusted as facts. Formula validation uses
  those facts; reality is not checked now. Generated data-validation tests are
  future work, not a prerequisite for bindings.
- The model is a graph of immutable cells: `CellId = hash(op, input cells,
  literals)`, with no positions, UUIDs or ordinals. Names are the only mutable part.
- The only reverse structures are `cells.users` and `names.users`. No readiness
  flags, separate dependency graph, derived copy tables or JSON inside the core.
- All saved Lua files under the project root are modules, excluding service
  directories and the installed SDK. Model Lua has global `tq` and no
  `require`. Publish shared functions as namespace objects. Reads and calls of
  exported Lua functions create execution dependencies on their providers.
- Lua executes user code and sends declarations and file-scope facts (executed
  top-level `tq.use`, access file through `debug.getinfo.source`); positions serve
  diagnostics and navigation, not visibility. It never reads locals. All semantics
  live in Rust.
- User Lua control flow never depends on metric values, inferred types or semantic
  checks. Such results remain symbolic; use TypeQL case/choose. Symbolic objects
  in Lua conditions, logical operators or loop controls are forbidden by contract;
  automatic diagnosis is deferred. Semantic barriers do not trigger Lua replay.
  Code changes may require re-execution; a model has no external inputs.
- Syntax recovery retains only declarations proven independent of the error and
  valid for the current saved source. Otherwise invalidate the module and affected
  consumers; never serve an old result as the current declaration.
- Only saved files are modelled; there are no unsaved buffers or client layers.
  A save is only recorded; the builder rebuilds on the next client request or an
  explicit `rebuild`. Graph traversal covers affected cells and dependencies;
  parsing, Lua execution and type/plan complexity are budgeted separately. Preserve
  historical 2k/20k performance fixtures alongside new measurement scenarios.

# Jujutsu workspace ownership

## Shared MCP and identity

Use the shared `jj` MCP at `http://127.0.0.1:8765/mcp` for version-control
operations. Do not launch another backend, register a compatibility server,
or bypass ownership with shell git/jj, scripts, libraries or metadata edits.
If the MCP is unavailable, report the failure. User instructions take precedence.

The server persists task leases outside source trees. Call `workspace_identity`
when verifying a client integration: each Codex session and child must have its
own reliable executor identity. A Claude Code session is one executor: its main
conversation and all its subagents share that identity and its leases. The integration forwards identity and any lease
generation; the model must not invent IDs or copy lease tokens. Missing identity
requires an integration fix. A session name is optional display metadata.

## Before editing and through completion

Read/search/plan without a lock. Immediately before the first edit, call
`workspace_lock` with the absolute `repo`, a clear `task` and `expected_seconds`.
On a busy result, wait briefly (at most 30 seconds per call) or use `parallel:
true` for an isolated server-managed copy. Use the returned workspace for every
edit, process and MCP call; creating a copy does not switch the editor or cwd.
Re-read the base, instructions and affected files after acquisition.

The primary checkout belongs to the user and always shows local `main`. Never
edit or run checks there. The server returns a managed copy started from `main`
for every lock (an idle copy is reused, otherwise a new one is created); work only
in that returned path. After `main` moves, the server moves the idle, unmodified
primary checkout onto it.

Keep the lease throughout all edits, checks and saving. Its duration is an
estimate, never permission to take another writer's workspace. Acquisition
retries return the same assignment. Sequential tasks reuse a prepared copy;
additional copies are for concurrent work. Each executor acquires its own lock;
a coordinator does not lend its identity or lease to a worker. Claude subagents
are not separate executors: they work in the session's leased copy under its
lease, the orchestrator assigns them disjoint work and alone unlocks and submits
once for the batch.

MCP ownership does not intercept filesystem tools. Use the participating client
hooks for Edit/Write/apply_patch and shell/build/test activity. Where automatic
hooks are unavailable, bracket file edits with `jj-workspace-activity begin/end`
and run checks through `jj-workspace-exec`; see the project `jj-workspace` skill.
Keep background processes registered until they have actually stopped. These
helpers coordinate cooperating clients and do not sandbox arbitrary commands.
Claude Code hooks check Edit/Write only; run every Claude build, test or other
long command in a leased copy, from the main conversation or a subagent, as
`jj-workspace-exec --repo <assigned workspace> -- command`. It takes the identity
from `CLAUDE_CODE_SESSION_ID`, so unlock waits for the command.

Read tools inspect saved snapshots without capturing live files. Use explicit
commit IDs for consistent handoffs. To capture an authorized checkpoint, use
`describe` while holding your lease; `status` alone does not snapshot edits.
Preserve pre-existing work; do not follow an unexpected current change.

After all edits and processes stop and required checks pass, call
`workspace_unlock` with the assigned `repo`, a final `message` and
`checks_complete: true`. It saves/verifies the task and prepares an empty child.
Report its saved commit/change and checks. Unlock does not integrate work. After unlock, call `submit` with the saved commit,
then poll `submit_status` (wait_seconds at most 30) until merged, failed or conflict.
The server automatically moves local main after its gate passes. On failed/conflict,
acquire a task workspace, fix the result and submit again. If the user explicitly
instructs integration regardless of checks, submit the saved result with
`force_reason` quoting that instruction. This skips the gate for that request only;
FIFO order, conflict checks and lease protection remain. The equivalent
`bookmark_set(name="main", revision=saved_commit, force_reason=instruction)` also
queues the request on the server and needs no active task lease. A routine request
to merge does not authorize force. Never use history rewrites or generic run to
bypass the queue. Failed task completion keeps the reservation.

## Integration, recovery and cleanup

A workspace lease protects its changes only until explicit unlock. Any executor
holding its own workspace lease can merge, rebase, squash or edit released task
results with dedicated MCP tools. The protected destination main advances only
through the server queue, normally after gate success or with a recorded explicit
user instruction to force integration; other authorized bookmarks follow the
ordinary lease rules. Preserve other outstanding leases, including against indirect rewrites.
Changes adopted by the current task remain protected until its own unlock.

Repository-wide undo, fetch and push require every other lease in that repository
to be released. Generic run requires every other lease coordinated by the backend
to be released because aliases and overrides can target another repository.
These operations use the ordinary task lease; no separate operator mode is
required. Do not bypass a refusal with shell git/jj. Publishing still needs
authorization for the specific destination. Legacy quarantine protects its own
changes without blocking unrelated local tasks or integration.

`workspace_cleanup` removes eligible extra server-managed copies, retaining one
warm idle copy. Release alone does not prove integration: every saved task head
must reach local `main` (or an explicitly accepted named integration destination)
by ancestry or exact saved-tree equivalence. Dirty, ignored, untracked or unknown
content is preserved. Do not delete copies merely because they are old.

Legacy copies retained during migration are quarantined reservations in the new
state, not reusable pool entries. This includes old active assignments. Do not
claim, edit, release or remove them without explicit owner/recovery inspection.
The old `jj-workspace-owner` registry is historical; do not use it for new tasks.
After a crash inspect retained work and processes, then resume only the original
identity with `workspace_lock` and `resume: true`. Never force-steal by time.

Service operations and migration records:
`$HOME/.local/share/jj-mcp/README.md`. Do not restart shared services or reload
Zed during ordinary tasks. Create a new conversation if workspace tools are
missing from a client's cached tool list.

# TypeQL SDK

This is an independent SDK repository. All relative paths below are relative to
this root. It has no required parent repository or consumer checkout.

- lua/typeql: public Lua API and minimal bridges to the Rust engine.
- core: Rust semantic engine; app: Rust CLI, LSP and production HTTP.
- lua/typeql/runtime: SDK runtime bridges only; general algorithms and command policy live in Rust.
- web: Angular and its build/browser test tooling. Node is never a backend runtime.
- bin: generated launchers; sdk.json: compatibility and distribution contract.
- spec: SDK tests; examples: independent SDK models.

Do not add private consumer models, credentials, reports or tests to this public
repository. Do not add Python. Database introspection/code generation is outside
this migration. Tangled is the publication target; do not push to GitHub.

Build with cargo run --manifest-path tools/typeql-dev/Cargo.toml -- build. Lua source edits
are read directly. Rebuild Rust explicitly. Run the same tool with check for
Rust/Lua/SQL checks; npm --prefix web test and test:e2e for frontend work.
External consumer regressions are explicitly selected, never normal test inputs.

Local checks are optional; cargo check for affected crates is the recommended
minimum to avoid queueing compilation errors. The server runs typeql-dev gate
before normal integration into main, including matching release binaries and the
Zed extension. Only an explicit user instruction recorded in force_reason skips
that gate. A passing gate stages its own build of the gated commit; once the queue
moves main, `typeql-dev sdk promote` publishes it in the local SDK store
(README "Local SDK store"). Consumers on this machine, including StarPets, install
the revision in their typeql.lock from that store with its install.sh and never
rebuild a gated main revision. A missing revision is an error, not a reason to
build. Full typeql-dev check and make zed-check remain the nightly checks.
The release LSP under app/target/release must be current for source checks.
Never restart user services, reload Zed or perform editor UI checks.
Documentation-only changes need no local rebuild. Do not copy binaries into a parent.

For installed SDKs, do not silently rebuild Angular or mutate the installation.
Consumer credentials, logs and previews belong to each consumer. A local library
in typeql.local.json explicitly overrides the consumer's pinned typeql.lock.
Keep executable/Lua/Angular compatibility metadata coherent.
