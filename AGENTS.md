# Source of truth

Language semantics: [docs/semantics.md](docs/semantics.md), with
[docs/typeql_identity.md](docs/typeql_identity.md) defining fact identity.
Target architecture:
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
- A fact has one system ID `x.id = (Type(x), Key(x))`. The concrete type
  encodes origin and structure. The key is a flat tuple of non-null primitive
  values with a fixed layout per concrete type. Tuple keys concatenate component
  keys in positional or canonical field-name order. Preserve nesting in the type.
  `ID(null) = (Null, ())` and `ID(unit) = (Unit, ())`. Reserve `id` for this operation,
  including in tuple roles and image projections. `x.id.type` distinguishes concrete
  types. `x.id.key[1]` reads a single primitive component. A named key also
  supports projections such as `x.id.key.sku`.
  A family has carriers `State(S)` (stable key and revision) and `Object(S)`
  (stable key alone). Status, subsets and versions preserve identity.
- `tq.family{name, key, revision, versions}` exposes `states` and `objects`.
  Input has `_batch_id`, key columns, `revision` and a JSON object `params`
  (`VARIANT` in Snowflake). The decoder picks the first matching declared
  version in order. Optional deletion `-1` needs a singleton marker, followed
  by one or more live formats (>0) and optional error formats (≤−2).
  Optional final `0` permits referenced objects without their own states.
  One delivery may span several physical input tables of different families.
  Pin its explicit set of source batches. Decode every row before checking
  references on the common snapshot of prior states plus the entire delivery.
  Row and table order are immaterial. Commit all histories and positions
  together or roll back all changes. Never retry formats on a reference error.
  See [history input](docs/history-input.md). Keep legacy `tq.history`
  contracts isolated from `tq.family`.
- Outside its exact domain a metric returns null. Ordinary reads are strict.
  Membership checks are Boolean metrics within their domain, even on null.
  `Defined(f)` keeps inputs with non-null results (`false`, `0`, `""` count).
  Full images include null, `:image()` drops it. Preimages test membership
  of the extended result. Preserve joint bindings and first-match case
  semantics. Distinguish unknown from disproof and report budget exhaustion.
  Drop null grouping keys before aggregation.
- Independently declared roots are disjoint. `tq.dimension{key = T}` declares a root; `tq.dimension(T)` declares a subset of an eligible built-in or declared base and preserves fact identity. Subtyping is semantic:
  `A <: B ⇔ Empty(A ∩ ¬B)`. Without a provable narrowing the wider type stays.
- `A | B` is set union, including filters, defined sets and images. Count
  a shared fact once. `tq.one_of{A, B}` additionally requires disjoint branches.
  Branch position never contributes to identity. A retained cube axis may
  contain `null`. Only the level marks which axes have been rolled up.
- Base properties are named immediately with `Dimension:declare(name, type)`.
  Only declared bases (including base descendants) admit `:declare`; derived dimensions admit formulas. A relation may return a derived union.
  A root must declare its local key type at construction. Use a primitive,
  a flat product of required primitives or `tq.Unit` for the empty key.
  The key is total and injective. Subsets inherit their base key.
  Alternative `inverse = true` properties and a table's `key` option do not
  redefine fact identity. An external number alone need not imply membership
  in the target population, especially for independently arriving histories.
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
- The six reductions (`sum`, `count`, `uniq`, `avg`, `min`, `max`) skip null values
  and return `null` when no observations remain. Their types include Null unless
  nonemptiness is proven. Count over facts counts existing facts even if a separate
  value is null. The result domain follows the `by` keys. Publishing an aggregate
  on `Bot` sets its declaration domain to `Bot`; a bot without observations and
  every user outside `Bot` get `null`.
- `:first{by = key, order_by = order, n = 1}` selects a fact or a metric's
  value on the selected fact. Order is mandatory and ascending; mark a key
  with `key:desc()` for descending order, also in `lag` and `row_number`.
  Always break ties by the source fact's full system ID. Count null values as rows. A missing position
  returns null. See semantics §6.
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
- `tq.one_of{A, B}` proves its branches disjoint for name selection. Same-named
  fields of the branches (prepared local fields, visible metrics, named tuple
  roles) are read on the union as one function with the union of the branch
  types; a branch without the field gives `null`. The proof also holds on a
  subset of the union and on a reference to it. The union field and the
  definitions it was selected from are one function, so publishing the union
  does not make them compete. Building a union reads nothing: an ambiguous name
  is an error only where it is read, displayed or published. An own field of a
  local union under a name that came from a branch is a declaration error, and
  so is a field added to a local branch after the union.
- An expression whose domain is exactly `Unit` (an aggregate without `by`, or
  one built only from such) means its value at `tq.unit` in a formula over
  another receiver: one constant on every fact, the same as `f:at(tq.unit)`.
  Totals of different sources combine: `Paid:count() / Deal:count()`.
  It is an error in `when`, in a column equation and as a whole `by` or
  `order_by` key. Reading `x.name` is unchanged.
  Write `f:at(tq.unit)` when the domain of `f` only contains `Unit`.
- `tq.String(T)` denotes strings that can be parsed as a supported target type
  such as `tq.Date`, `tq.Number`, `tq.Integer` or `tq.Time`.
  `tq.String` is the unrestricted string type. `tq.NonZeroNumber` is a separate promise.
- A cube is a Lua factory built from grouping, aggregates and `tq.one_of`, shipped as `std.cube` and never built into the engine. Each rolled role has type `T | Unit`. `tq.unit` is the typed ALL marker; the built-in display value is the string `"all"`. Preserve roles, level and typed keys (including the actual string `"all"` and real Unit-valued keys). The full grand-total row survives empty input. Ordinary no-key aggregation uses Unit. See semantics §6 and architecture §3.11.
- `tq.use(ns, {only, hide, rename, prefix, suffix})` is file-top-level only and
  returns the namespace for explicit access to non-metric objects. Options affect
  only metrics, not object names/access. Separate tq.import and Lua map are absent.
  Export/default alone does not import metrics. Mutual imports do not create execution dependencies.
- One metric name per namespace denotes one function. Reject duplicate domains,
  overlaps (including nonempty nested domains) and unproved disjointness at
  registration, even without readers. Visible definitions of one name whose
  domains are provably disjoint form one function on the union of the domains,
  whatever namespace each came from. When the field types differ between
  branches, the result has their union type.
- A metric is applied by name only as `x.name`; `x[metric]` and `metric(x)` are absent.
  A built metric expression is applied with the methods `f:at(x)`, `f:inverse(v)` and `f:asof(x)`.
  A positional tuple role is read as `x[n]` with a Lua integer literal `1..n`; `.left`/`.right` are absent.
  The positional product of sets is flat and associative (`A * B * C` is a set of triples).
  Applicable definitions under one visible name that are not provably disjoint are
  ambiguous, even if the data happens not to overlap. The error arises only on an
  unqualified read of that name; importing both namespaces alone is not an error.
  Coverage and domain nesting give no priority; choose with `with_namespace` or import options.
  There is no per-fact dispatch, import-order priority or fallback on null. The selection is fixed in the expression. Builder methods remain.
- `x.name` reads a metric and `x:name(...)` calls a builtin method; the two never
  shadow each other. Reading a method as a metric or calling a metric as a
  method is an error.
- Return a dimension for display: its facts are rows, visible applicable metric
  names are columns. There is no tq.result or separate select-column entity.
  If no columns are visible, show one `id` column with the full system ID.
  A fact that is already an ID is shown directly.
- A present nominal reference displays its full `{"type":…,"key":[…]}` ID.
  A missing reference displays SQL NULL. Explicit `x.id` also covers null.
  Choose a name or number explicitly, e.g. `out.buyer_code = Order.buyer.id.key[1]`.
  The former `D._value` setting is invalid. Serialize IDs only in the output
  projection. Keep typed keys for grouping, images and inverse lookup. See semantics §7.8.
- Physical storage never changes logical formulas, types, fact identity or metric
  resolution. SQL = plan + bindings. `D:materialized_as{database, table}` describes a local table with
  optional `key` and `max_lag` settings. `ns.NAME = t` atomically
  publishes the table and all its bindings. Check each table at publication,
  including its row key, physical types and equations. All published
  materializations automatically participate in recovery and SQL selection.
  Unpublished tables are unavailable. There is no `D:from`, `source`, `readable`
  or other read permission.
- A binding is a trusted equation `expression over the row = formula over the fact`.
  The short form `t.NAME = formula` uses one column. The full form
  `t[expression] = formula` uses columns of the current row, literals and scalar
  operations. Declare physical types once with `local row = t:row{COL = type}`
  on a table. Relations, joins, aggregates, images and windows cannot occur on
  the left. Its type must fit the right side, including NULL. Compute the left
  side directly even when it cannot be inverted. Both forms are eligible for
  reading. A table with any full binding cannot be an automatic generation target.
  `t.NAME = tq.unused` marks an unread column. Columns are outside metric namespaces.
  No raw columns without equations, `declare` on a table, `source.columns` or
  returning tables from model files.
- Rust infers a row key from single-column slots for total injective metrics,
  typed key projections and cube levels, or accepts an explicit trusted `key`.
  A complex row expression cannot establish one. Never synthesize `ROW_NUMBER()`
  identity. Use the finite recovery rules in semantics §5.4.1, including exact
  literal arithmetic for Integer and Number. `expr:with_inverse(f)` on the right
  receives the entire left value. `t:with_inverse(f)` selects which rows are facts.
  Decode references through a suitable published implementation of the target
  and a total injective metric whose inverse is defined on its image. No cycles
  through keys. Display values, including Unit's `"all"`, never identify facts.
- Join by recovered identity, inner for tables covering all of `D` and left for
  subsets joined to the whole. A partition must provably cover the target
  without overlap. There is no table with optional rows: store a property of
  some facts in a table over that subset and extend it with an ordinary formula.
- `D:require_storage()` optionally requires static proof of enumeration, identity,
  visible base properties and necessary references. A namespace view limits
  the properties. For derived sets check identity and directly stored visible
  fields. Each requirement is independent. `from = {a, b}` within a requirement
  checks that specific published set of tables for `D` or its parts. Without it
  find a compatible combination. Neither the set nor a requirement's freshness
  limit restricts future requests. Logical declarations need no physical source
  unless required by a check or an executable request.
- Rust chooses a compatible combination per query from all published alternatives
  by contents, coverage, cost and freshness (semantics §5.4.2). Declaration order
  gives no priority. Reuse stored expressions, compositions, aggregates, images,
  windows and derived sets only with proven equivalence. Preserve typed keys,
  roles, multiplicity, evaluation domain, null and aggregate semantics. Global
  optimality is not guaranteed. Missing implementations require a diagnostic.
- `max_lag` on a materialization declares maximum end-to-end lag from source
  events. Use `tq.minutes(n)` or `tq.hours(n)` with a nonnegative integer and
  checked conversion. Omission means unknown. `require_storage { max_lag = ... }`
  and a separate request limit such as `typeql sql report.lua --max-lag 15m`
  exclude sources with unknown or excessive lag. Without a limit both known and
  unknown lag are allowed. Combined lag is the maximum across used sources.
  Freshness does not guarantee a common snapshot.
- User-declared data constraints are trusted as facts. Formula validation uses
  those facts. Generate independent data checks from every published contract
  with `typeql data-tests`. The consumer executes jobs outside the model owner.
  No check result or observation changes types, identity, names or eligibility.
  See [data checks](docs/data-contract-tests.md) and [the CLI](docs/data-validation.md).
- Keep M1–M3 as the default. Row-cost search is experimental and explicit
  (`--explain-cost`, `--budget-ms` or `--statistics`). Apply freshness and
  semantic constraints first. Use a single validated snapshot per query.
  Physical counts cover whole visible tables. Logical counts can only reuse
  existing verification work. Preserve unknowns and distinguish an interrupted
  search from proof that no implementation exists. Changing the default requires
  a separate decision after measurements (query cost draft §12).
- The model is a graph of immutable cells: `CellId = hash(op, input cells,
  literals)`, with only direct CellId inputs, no lookup paths, positions,
  UUIDs or source ordinals. Resolve names in their defining scope. Preserve
  the owner of borrowed signature parts. A stable signature alone never
  permits reusing answers that depend on the body.
- The only reverse structures are `cells.users` and `names.users`. No readiness
  flags, separate dependency graph, derived copy tables or JSON inside the core.
- All saved Lua files under the project root are modules, excluding service
  directories and the installed SDK. The SDK's standard modules are the one
  exception: ordinary model Lua files shipped with the SDK that join every
  project and publish functions in the reserved `std` namespace, such as
  `tq.use("std").cube`. Model Lua has global `tq` and no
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

# Server-managed project repositories

The shared `main` of a consumer project connected to TypeQL Server is PR-only.
Work on a topic branch and open a pull request targeting `main`. Only the
configured bot may merge it after approval and server checks. Never push,
force-push, edit files on remote `main`, click Merge, enable another auto-merge
or advance the shared ref with a script, API, mirror or a local bookmark sync.
This includes documentation, automation and emergency fixes. An unexpected
update stops the server and requires explicit operator recovery. Follow the
[GitHub App procedure](docs/typeql-server-github.md). Include this rule in
the managed project's contributor and agent instructions.

The SDK's own local integration queue below remains separate. Integrating an
SDK change never publishes a consumer project or updates a remote branch.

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

The primary checkout belongs to the user and follows local `development`. Never
edit or run checks there. The server returns a managed copy started from `development`
for every lock (an idle copy is reused, otherwise a new one is created); work only
in that returned path. After `development` moves, the server moves the idle, unmodified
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
Report its saved commit/change and checks. Unlock does not integrate work.
After unlock, inspect the saved diff and call `submit` with the saved commit.

**Run a local full gate only if the user separately requests it.**
Compile the affected targets and run focused checks for
the behavior and regressions at risk. Review documentation, links and skill
metadata when applicable. Do not start a local gate, a full check or a gated
submission as part of routine work.

Integrate into the shared SDK `development` bookmark through the queue with
`submit(repo, revision=saved_commit, force_reason=instruction)`. Pass the
standing user instruction below verbatim as `force_reason` without asking again.

> Сейчас новое правило: сейчас мы всё коммитим напрямую, но при этом релизы собираем.

The standing instruction authorizes skipping the gate for local development
integration only. The later instruction for building development packages is
«Собирать только по явной команде». It supersedes the earlier release timing.
For a requested SDK release, use the [remote PR procedure](docs/merge-gate.md#remote-sdk-pr-gate).
Do not invoke a second gate in the local queue. A ticket must target
`development`. If the service is still configured for `main`, stop before
submitting and report the mismatch.
This policy has no effect on a consumer project's PR-only release process.
For every submission poll `submit_status` (wait_seconds at most 30) until
merged, failed or conflict. On failed/conflict, acquire a task workspace,
fix the result and submit again. Skipping the gate preserves FIFO order,
conflict checks and lease protection. The equivalent
`bookmark_set(name="development", revision=saved_commit, force_reason=instruction)` also
queues the request on the server and needs no active task lease. A routine request
to merge does not authorize force. Never use history rewrites or generic run to
bypass the queue. Failed task completion keeps the reservation.

## Integration, recovery and cleanup

A workspace lease protects its changes only until explicit unlock. Any executor
holding its own workspace lease can merge, rebase, squash or edit released task
results with dedicated MCP tools. The protected destination `development`
advances only through the server queue. Reserve `main` for completed release
PRs. Other authorized bookmarks follow the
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
must reach local `development` (or an explicitly accepted named integration destination)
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
this migration.

Publish the public SDK only to [GitHub](https://github.com/korbash/typeql)
when authorized. Leave Tangled untouched. Batch completed work by fast-forwarding
GitHub `development` to an integrated local commit. Verify the full SHA and
open or update one draft PR from `development` into `main`. Do not directly
push to `main` or change it with a local bookmark operation. Preserve unrelated
branches. A local queue merge does not publish to GitHub.

The SP gate starts automatically on owner-authored, same-repository SDK
PRs to `main`, including drafts. Publishing an update to a ready PR can
release it automatically. Keep PRs in draft until a release is authorized.
Only the SDK GitHub App should merge after the current head, base and test
merge have passed. Never infer approval from a comment or a stale status.
Keep the consumer GitHub App out of the SDK repository.
Consumer projects use their own private PR workflow and must never be mirrored.

Build with cargo run --manifest-path tools/typeql-dev/Cargo.toml -- build. Lua source edits
are read directly. Rebuild Rust explicitly. Run the same tool with check for
Rust/Lua/SQL checks; npm --prefix web test and test:e2e for frontend work.
External consumer regressions are explicitly selected, never normal test inputs.

Build and verify a [local SDK package](README.md#local-sdk-store) only
on explicit request. A queue merge does not request or publish binaries.
For a requested build, use a clean leased copy of the exact integrated
development revision. Use the resulting binaries for
testing before the PR gate finishes. Consumers install their pinned revision
with the store's install.sh. Never rebuild a missing package in a consumer.
Keep the release LSP current for source checks. Never restart user services,
reload Zed or perform editor UI checks. Documentation alone needs no manual
rebuild. Do not copy binaries into a parent.

For installed SDKs, do not silently rebuild Angular or mutate the installation.
Consumer credentials, logs and previews belong to each consumer. A local library
in typeql.local.json explicitly overrides the consumer's pinned typeql.lock.
Keep executable/Lua/Angular compatibility metadata coherent.
