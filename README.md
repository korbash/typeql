# TypeQL

A Lua query and metric API backed by Rust. The SDK includes a native semantic
engine, CLI, LSP, Rust HTTP server, Angular Explorer and a Zed extension.
The public SDK lives on [GitHub](https://github.com/korbash/typeql/tree/main).
Develop and test on `development`. Release batches go through a
[remotely checked PR from development to main](docs/merge-gate.md#remote-sdk-pr-gate).

[Documentation index](docs/README.md) · [Быстрый запуск в Zed](STARTUP.md)

[Language semantics](docs/semantics.md) and [fact identity](docs/typeql_identity.md)
define the public contract.
[Architecture](docs/architecture.md) describes the target engine.
[SQL generation](docs/sql-generation.md) refines its planning and printing rules.
See the [Lua/Rust boundary](docs/lua-rust-boundary.md) for the path from a saved
file to a query against the published revision.

Track implementation and verification in the [architecture review](docs/architecture-review-plan.md)
and [SQL plan](docs/sql-generation-plan.md). The [migration plan](docs/migration-plan.md),
[engine design proposal](docs/engine-design.md) and [rollout](docs/engine-rollout.md)
include earlier design stages and their test scenarios.

In a shared installation, a loader can only append source rows to its open
draft through the approved interface. Once all writes have committed, it
must call [`POST /api/v1/batches/publish`](docs/typeql-server-batches.md).
After a `202` response, the loader can save `Location` and exit without
polling. Only `200 published` confirms publication.
[TypeQL Server](docs/typeql-server.md) validates each delivery, records it
in `BATCHES` and manages releases from `main`.
In a server-managed project, **all changes to shared `main` go through a
pull request and the TypeQL bot**. Direct pushes and manual merges stop
the GitHub-connected server. See [GitHub App setup and recovery](docs/typeql-server-github.md).

[Direct publication by the supplier](docs/materialization-refresh-producer.md#прямая-публикация-в-автономном-режиме)
is limited to the standalone SDK, migration and local tests. The Snowflake
profile is for tests only until [acceptance S6](docs/typeql-server-plan.md#s6-установка-и-сквозная-приёмка).

Follow the [SQLite history walkthrough](docs/materialization-refresh-history.md)
to ingest deltas, inspect a deletion, check late and repeated states against the raw data, and recover a receipt.
See the [refresh contract](docs/materialization-refresh.md),
[worked SQL example](docs/materialization-refresh-example.md) and
[implementation plan](docs/materialization-refresh-plan.md).

**Snowflake refresh.** Select `--dialect snowflake` explicitly. The default is
SQLite, independently of Explorer settings. See the
[adapter setup](docs/materialization-refresh-snowflake-adapter.md).
The [R9 refresh run](docs/typeql-server-snowflake-results.md#отдельная-проверка-r9)
passed on Snowflake on 16 December 2026 at `6052ffba8065`. It covered the
SDK and adapter. The HTTP queue, server roles and Helm rollout require
separate acceptance tests. Translated SQL on SQLite only checks the emulation.

### Primary facts and their history

Declare the payload once on each live variant of the
[primary history](docs/fact-contracts.md). A family has one
[input table](docs/history-input.md): key columns, `revision`, the variant
label `version` (`-1` for a deletion) and the JSON document `params`.
Use the same object name in three namespaces by convention. The compiler
uses the expressions and their types. The namespace names are freely chosen.

| Example | One row per | Use |
|---|---|---|
| `history.User` | Typed key and revision | Analyze all accepted states, including `Deleted` |
| `identity.User = history.User.key:image()` | Known user key | Refer to a user even after deletion |
| `shop.User = history.User:current()` | Live user key | Read the inferred fields of the latest state |

Choose the greatest revision per key across **all** variants before excluding
`Deleted`. A numeric revision needs no row timestamp. Ordinary derived dimensions
need no history. Each state retains the batch that supplied its key and
revision. A repeated key and revision blocks the delivery even if the
payload is identical.

See the [Lua declarations](docs/fact-contracts.md#как-объявить-свойства),
[input format](docs/materialization-refresh.md#2-приём-данных),
[worked SQL example](docs/materialization-refresh-example.md) and
[implementation plan](docs/materialization-refresh-plan.md).
The input table keeps one shape. A new live label needs a declared
variant and a release, see [deliveries](docs/history-input.md#6-поставка). Use
`typeql refresh` with `--plan`, `--run` and `--scope` to preview a decision
without publishing data.

## Structure

- `core/`: Rust semantics, planning and SQL generation for SQLite and Snowflake.
- `protocol/`: shared worker framing, input snapshots, file ownership and the
  Explorer wire schema.
- `lua/typeql/`: public Lua API and adapters ([boundary](docs/lua-rust-boundary.md)).
- `app/`: Rust CLI, language server and HTTP server. Its descriptor parser is
  also compiled into the WASM Zed extension. `tools/typeql-dev` owns SDK
  build, check and packaging commands.
- `web/`: Angular Explorer and frontend tooling.
  `src/` is the application, `shared/` holds generated TypeScript transport types and
  UI helpers, `server/` contains Node build/test tooling (not a backend),
  `e2e/` contains browser tests, and `vendor/` pins the graph layout dependency.
- `lua/typeql/runtime/`: Lua entry points evaluated inside Rust worker processes.
- `spec/` and `examples/`: independent SDK tests and models
  ([built-in types](docs/builtin_dimensions.md)).
- `editors/zed/`: Zed extension; `sdk.json`: SDK compatibility metadata.
- `docs/` contains the SDK reference, implementation plans and historical results.
- `.tangled/` holds CI configuration and `.agents/` holds contributor workflows.

Snowflake is the production backend for analytical queries. Development
checks use SQLite to evaluate translated SQL. The SQLite refresh example
executes native SQLite jobs through the consumer protocol.
Installed SDKs serve prebuilt Angular assets; startup reports missing or stale
assets and requires an explicit `make web-build` in the source SDK.
Use a Snowflake role with read access to the selected analytical data for Explorer
queries. Execution sends parameter values through SQL API bindings separately from SQL.

See [reverse bindings](docs/reverse-sources.md) for implementing one dimension
using several published tables, such as current and archived events.

### Set unions and fact identity

Use `A | B` for any set union, including filters and images. For example,
`Order.buyer:image() | Order.seller:image()` counts each person once,
even if they were both a buyer and a seller. Use `tq.one_of{A, B}` only when the branches
are pairwise disjoint. A shared fact violates that contract. Neither operation
adds a branch number to a fact.

Every fact exposes [system identity](docs/typeql_identity.md) through
`x.id`. Its concrete type `x.id.type` distinguishes independent roots even
when their local keys `x.id.key` coincide. A filter, a new label or an alias
preserves both parts. Check for a missing reference with `Order.buyer:is()`.
Even a missing buyer has a defined `Order.buyer.id`, the ID of `null`.
Reserve `id` for this operation. Use other names for domain properties,
tuple roles and image projections.

In a history, `history.User.id` identifies one state, including its
revision. A live user has the same ID in `identity.User` and `shop.User`
across revisions. Tuple IDs preserve roles and nesting. Cubes also preserve
the grouping level, including when a retained axis is `null` or `tq.unit`.
Every [storage binding](docs/semantics.md#54-ключ-строки-и-восстановление)
used for recovery must preserve this identity. Row order and display
values cannot establish it.

Every independent root declares its local key at construction. The key must
be present and unique for every fact in that root.

```lua
local stock = tq.namespace("stock")
stock.Warehouse = tq.dimension{key = tq.String}
stock.Item = tq.dimension{key = tq.product{warehouse = tq.String, sku = tq.Integer}}
stock.Settings = tq.dimension{key = tq.Unit}
```

Read a warehouse code as `stock.Warehouse.id.key[1]`. Read an item code as
`stock.Item.id.key.sku`. The empty key of `stock.Settings` permits at most
one fact. A subset `tq.dimension(stock.Item)` inherits its key. Other
`inverse = true` properties can identify the same item. A table's `key`
option identifies physical rows.
See the [migration guide](docs/dimensions-and-images.md#как-перенести-старые-объявления)
for existing properties named `id` and for references to versioned inputs.

### Declarations, namespaces and display

A standalone declared base can have properties and formulas. This example
has no external ingestion contract.

```lua
local finance = tq.namespace("finance")
tq.set_default_namespace(finance)
tq.use(finance)
finance.User = tq.dimension{key = tq.Integer}
local User = finance.User

User:declare("salary", tq.Number)
User:declare("bonus", tq.Number)
User.income = User.salary + User.bonus
return User
```

Name base declarations immediately. Computed expressions can remain
anonymous. Each declaration has an exact domain. In a namespace, one
metric name denotes one function. Its definitions must have provably
disjoint domains. For example, definitions of `label` on independent
`User` and `Bot` roots can serve `User | Bot` together. A second definition
on a nonempty subset of `User` conflicts with the first. Use a separate
namespace for a different function with the same name.

When a file sees several functions with one name, their visible domains
decide. Provably disjoint domains act as one function on their union.
Otherwise an unqualified read on a dimension that may fall into both
domains is ambiguous. The import alone is not an error, and a read qualified
with `with_namespace` is always allowed. Neither full coverage nor a
narrower domain gives priority.

`tq.use` returns the namespace for explicit access to objects such as
`finance.User`. Its `only`, `hide`, `rename`, `prefix` and `suffix` options
affect metrics. `tq.file_namespace("storage")` creates a named file namespace.
A precise publication key can be used once, even for the same object.

In the [primary source example](docs/fact-contracts.md#как-объявить-свойства),
`V2:declare("discount", tq.Number)` and the matching declaration on V3
require a discount, which may be zero. V1 has no such field. On `shop.Deal`
its type includes null until the version is narrowed. The compiler infers
the current fields without another declaration. Use
[`when`](docs/fact-contracts.md#как-работает-when) for conditions within
a variant or on an ordinary base.

Returning a dimension selects rows. Visible applicable metrics select columns.
With no visible columns the result contains one `id` column. A nominal
reference displays the full system ID, for example
`{"type":{"@base":["finance","User"]},"key":[42]}`. A missing reference
displays SQL NULL. Explicitly projecting its `id` gives
`{"type":"Null","key":[]}`.

Remove any `D._value` assignments when updating a project. Choose what to
show in each report. For an order with a buyer in `finance.User`,
`out.buyer = Order.buyer` shows the reference,
`out.number = Order.buyer.id.key[1]` shows the integer, and
`out.income = Order.buyer:with_namespace(finance).income` shows the
computed income. See [output rules](docs/semantics.md#ссылки-и-системный-id).

### Storage and freshness

**Breaking change for consumers.** Remove every `D:from{...}` call when upgrading.
There is no compatibility alias. Publish each table in a namespace after binding
its columns. Publication makes the table and all its bindings available together.
Unpublished tables stay local. The compiler can combine published tables, follow
references and choose among equivalent ways to obtain a formula. Declaration
order gives no priority. Use `:with_inverse` when recovery needs a manual inverse.

For example, given the `Item` schema in [project.lua](examples/project.lua), a
table with five minutes of maximum lag meets a fifteen-minute requirement.

```lua
local storage = tq.namespace("example_storage")
local items = Item:materialized_as{
    database = "example", table = "ITEMS", max_lag = tq.minutes(5),
}
items.ID = Item.id.key[1]
items.AMOUNT = Item.amount
items.LABEL = Item.label
storage.ITEMS = items
Item:require_storage{max_lag = tq.minutes(15)}
```

Use `Item:require_storage()` for an optional build-time check of enumeration,
identity, visible base properties and required references. A [namespace view](examples/dimensions/storage.lua)
narrows the properties checked. To verify a particular combination, use
`Event:require_storage{from={dwh.OLD,dwh.CURRENT}}` as in
[reverse_sources.lua](examples/reverse_sources.lua). Each check is independent
and leaves queries free to use other tables. Without a check, logical declarations
can stand alone. Executable queries still need a valid implementation.

A table's `max_lag` promises an end-to-end bound measured from the original
events. Use nonnegative integers, as in `tq.minutes(5)` or `tq.hours(2)`.
Supply the query's limit separately.

```sh
typeql sql report.lua --max-lag 15m
typeql sql report.lua --max-lag 2h
```

With no query limit, all suitable tables qualify. A limit excludes tables with
unknown or excessive lag. A plan's lag is the maximum across the tables it uses.
If no plan qualifies, the compiler reports an error. A lag bound does not
guarantee a common snapshot.

See the
[full binding contract](docs/reverse-sources.md) and [migration goals](docs/migration-plan.md#0-что-хотим-получить).


### Checking published data and comparing plans

Run `typeql data-tests` in the model directory to list checks as JSON.
Use `typeql data-tests --sql` to print the queries that return violations.
A substring of a check address narrows the list. Neither command connects to
a warehouse. The [batch workflow](docs/data-validation.md) shows how to run
an explicit consumer adapter, inspect the report and use a saved run.

Ordinary SQL compilation uses the M1–M3 planner. To try the experimental
row-cost search on one request, use `typeql sql report.lua --explain-cost`.
The options `--statistics` and `--budget-ms` also select this mode.
`--max-lag` constrains the eligible sources in either mode.
The [paid deals example](docs/data-validation.md#пример-с-оплаченными-сделками)
uses synthetic SQLite fixtures and a separate test for the million-row estimates.

### Configuration files

| File | Read by / purpose |
| --- | --- |
| `typeql.json` | CLI, LSP and Zed: redirects this source checkout to the example project in `examples/`. It is not included in the SDK package. |
| `examples/typeql.json` | Selects the example's `project` module and this checkout as its SDK. |
| `sdk.json` | Runtime compatibility and packaging: SDK version, Lua-source/binary ABI and embedded Lua version. Packaged copies also identify the source revision and platform. |
| `Cargo.toml` and `Cargo.lock` in each Rust crate | Cargo: dependencies for the semantic core, application and WASM extension. |
| `web/package.json` and `web/package-lock.json` | npm: frontend dependencies and build/test commands. |
| `web/angular.json` | Angular: application assets, build and development server. |
| `web/tsconfig.json` | TypeScript and Angular: browser application and template checks. |
| `web/tsconfig.server.json` | TypeScript: Node build/test tools, with Node module resolution. |
| `web/proxy.json` | Angular development server: forwards `/api` to the Rust server. |
| `web/playwright.config.ts` | Playwright: browser tests and their fixture server. |
| `.luarc.json` | LuaLS: Lua version, SDK module path and test globals for contributors using LuaLS. |
| `.zed/settings.json` and `editors/zed/extension.toml` | Zed: project editor preferences and extension registration. |
| `.gitignore`, `.gitattributes`, `.tangled/workflows/check.yml` | Version control exclusions, portable line endings and CI checks. |

The SDK manifest and project descriptor have separate lifecycles: an installed
SDK serves many consumer projects, each with its own `typeql.json`. A consumer
may also have an ignored `typeql.local.json` override and a committed
`typeql.lock` version pin; the SDK source checkout needs neither by default.

Generated directories (`bin/`, crate `target/`, `web/node_modules/`,
`web/dist/`, `.angular/`, `.typeql/` and browser test output) are ignored local
artifacts. `.git/` and `.jj/` hold version-control state, not SDK source.

Runtime data belongs to the resolved consumer workspace: `.typeql/explorer.log`,
the Explorer startup lock and `.typeql/previews/`. Opening this checkout uses
`examples/.typeql/`; an external consumer uses its own `.typeql/`. Relative
`TYPEQL_PREVIEW_DIR` overrides are also resolved against that consumer's root.
Frontend assets and compiler output remain SDK build artifacts. Graph layout
and navigation caches currently live in browser memory; UI preferences use
browser local storage. The [redb semantic store](docs/architecture.md)
can use a file in the consumer's ignored `.typeql/` directory.

## Build from source

Install Rust/Cargo, a C compiler, pkg-config and the platform OpenSSL development
libraries. Lua 5.4.8 is built from vendored sources through the pinned mlua dependency;
a system Lua installation or Lua headers are unnecessary, including on Windows.
Node/npm are only needed to build and test Angular. LuaRocks and third-party Lua C
modules are unsupported. Scripts run by `typeql --run` can load pure Lua
helpers from the SDK or the project's `.typeql/lua` directory.

Install `cargo-nextest` for `gate` and `check`. Both checks and packaging
build the Zed extension, which requires the `wasm32-wasip2` Rust target.
From the repository root run

```sh
rustup target add wasm32-wasip2
npm --prefix web ci
npm --prefix web run build
cargo run --manifest-path tools/typeql-dev/Cargo.toml -- build
cargo run --manifest-path tools/typeql-dev/Cargo.toml -- check
```

Executables are `bin/typeql` and the optional development SQL runner
`bin/typeql-check` (`.exe` on Windows). Add this SDK's bin directory to PATH.
The build utility `typeql-dev` is a standalone package and stays in
`tools/typeql-dev/target/`; it is not installed into `bin/` or included in SDK packages.
Development and test builds use limited debug information (`debug = 1`) and
retain incremental compilation; third-party dependencies omit debug information.
For local variable/type inspection, explicitly
build with `--profile full-debug`. Dependencies use opt-level 2 in development
builds; typeql-core uses opt-level 1 while retaining its debug information. Build caches persist across commands. Run `make cache` explicitly to
apply the manual 15 GiB debug/full-debug budget across app, core and protocol;
it keeps release artifacts and installed binaries and defers while Cargo holds
its profile locks. No command automatically prunes this build cache.

`make gate` checks Angular assets and runs nextest for the protocol, core
and build tools first. It prepares matching binaries and the Zed extension
before the app tests and Lua/SQL suites. Only app integration tests have
one retry. The summary includes step durations, failures and flaky tests.
`make check` also runs doctests, cold-start and ignored release scaling
checks. See [verification and temporary artifact retention](docs/merge-gate.md).

### Quick saved-model evaluation

With the matching debug worker (`app/target/debug/typeql-lsp`) already built,
run this optional measurement from the checkout. It needs no database,
consumer project or release build.

```sh
cargo test --manifest-path app/Cargo.toml --lib quick_evaluation::profile -- --ignored --nocapture --test-threads=1
```

The test emits one JSON line per phase on stderr. Each size (8, 16, 32) runs
in a fresh process with that many formulas sharing one metric and that many
unrelated modules. Compare a phase across sizes on the same machine and build.
The cold timer starts after fixture creation and includes owner startup and
the first SQL response. The unchanged request (`noop`) resolves the projection
again and prints the retained plan. Each edit timer starts before writing a file,
includes `did_save` and ends when the owner returns compiled SQL. The first edit
changes the shared formula. The second moves the fee binding, switching the
selected table from QUICK_A to QUICK_B. The final edit (`unrelated`) adds an
independent module. The test checks that the new publication can reuse the
previous plan and produce the same SQL. Query execution and Cargo time are
outside these measurements.

`sql_plan_hits` counts successful reprints and `sql_plan_stores` counts admissions.
`sql_plan_bytes` estimates the weight of plans considered for admission during
the phase. A hit still incurs printing work (`sql_printed_nodes`) while skipping
translation and SQL node construction. The `temporary_*` counters distinguish
new evaluations from reads of saved cells, request-local cells and projection
cells retained by live plans (`temporary_retained_hits`). The latter require
matching formula and built-in type identities. A physical binding change can
reuse a projection cell while requiring a new plan. A fresh owner starts with
no retained plans, even when it opens an existing model.
`phase_ns` reports exclusive elapsed nanoseconds per instrumented operation.
Nested operations suspend their callers. Time outside those operations is
excluded and concurrent threads contribute independently.

`touched_fraction` counts distinct cells of the pre-edit graph reached by
the wave, reclamation or evaluation, divided by its original cell count.
It is null without a prior graph snapshot. Repeated evaluations count
evaluations beyond the first per cell in the global context. Cell cache
hits and Lua factory memo hits are separate. Counts and timings include
instrumentation, including retention of the previous graph snapshot.
`owner_vm_hwm_kib` is the raw Linux VmHWM sample for the test process hosting
the engine. Samples can fluctuate, so `owner_peak_rss_kib` reports the maximum
observed for that size through the current phase. Both include the test
harness and exclude the Lua worker and Cargo. Missing data is null.

The optional Snowflake query suite needs `curl` on PATH. After building the SDK, run
`cargo run --manifest-path tools/typeql-dev/Cargo.toml -- snowflake REVISION`.
Use the full commit ID of the SDK under test. See the
[Snowflake conformance journal instructions](spec/snowflake_conformance/README.md).
Append case names from `spec/snowflake_conformance/cases.json` to run a subset.
The command uses the Explorer compile and execute endpoints with finite catalogs.
Set `SNOWFLAKE_ACCOUNT`, `SNOWFLAKE_USER`, `SNOWFLAKE_DATABASE`, and
`SNOWFLAKE_PRIVATE_KEY` in the environment. The merge gate runs without this suite.

To build the Zed extension separately, run

```sh
cargo run --manifest-path tools/typeql-dev/Cargo.toml -- zed
```

Install the development extension from `editors/zed`. Open a consumer directory
as its own project. There is no required parent workspace or sibling checkout.

## Consumer configuration

Commit `typeql.json` with the SDK dependency, for example:

```json
{
  "sdk": {
    "source": "https://tangled.org/korbash.tngl.sh/typeql",
    "revision": "0123456789abcdef0123456789abcdef01234567",
    "version": "0.3.0"
  }
}
```

Replace the illustrative revision with the full commit ID of the selected SDK
(40 lowercase hexadecimal digits for lock version 1).
The initial dependency format uses exact versions and revisions, without version
ranges or branch resolution. Generate and commit the lockfile:

```sh
typeql lock
typeql lock --check
```

`typeql.json` is the source of the dependency declaration. `typeql lock` derives
`typeql.lock` from it, adding the lock format version and SHA-256 of the canonical
SDK declaration. JSON formatting, field order and unrelated project settings do
not affect that hash. `--check` validates the lock without modifying it. Neither
command downloads or builds the SDK, loads the model or executes SQL.

For local development create ignored `typeql.local.json`:

```json
{"library":"/absolute/path/to/typeql"}
```

Relative paths are relative to the descriptor. A local library overrides the
committed library; otherwise the launcher finds its installed SDK. CLI, LSP and
Explorer use that selection. `typeql doctor` reports the actual roots and version.
Lua files are loaded directly; rebuild Rust explicitly in the SDK after changes.
The consumer never builds the SDK or the editor extension as a launch prerequisite.
On Windows close a process using an executable/DLL before replacing its binaries.

The installed package manifest must match the generated pin. A missing or stale
lock is rejected with instructions to run `typeql lock`. A local library selection
is an explicit development override and bypasses the installed SDK version pin;
it does not bypass consistency between `typeql.json` and `typeql.lock`. Declare
`sdk` only in `typeql.json`, never in the local override. Legacy descriptors without
an `sdk` field retain support for their existing manually maintained pins.
Keep model credentials in consumer `.env.local`, never in the SDK or its package.

### Snowflake execution limits

The optional `execution` section of the project's `typeql.json` sets the limits of
Snowflake statements run by Explorer. All values are integers; the defaults are
published in `sdk.json` under `configuration.execution`:

```json
{
  "execution": {
    "statement_timeout_seconds": 120,
    "wait_timeout_seconds": 180,
    "request_timeout_seconds": 10,
    "attempts": 3,
    "max_rows": 2000
  }
}
```

| Key | Environment variable | Meaning | Range |
|---|---|---|---|
| `statement_timeout_seconds` | `SNOWFLAKE_STATEMENT_TIMEOUT_SECONDS` | Snowflake cancels the statement after this time (SQL API `timeout`) | 1–604800 |
| `wait_timeout_seconds` | `SNOWFLAKE_WAIT_TIMEOUT_SECONDS` | Explorer stops waiting, cancels the statement and reports `wait_timeout_seconds` | at least statement + request + 5 |
| `request_timeout_seconds` | `SNOWFLAKE_REQUEST_TIMEOUT_SECONDS` | Limit of one HTTP request to Snowflake | 1–3600 |
| `attempts` | `SNOWFLAKE_ATTEMPTS` | HTTP attempts including the first, for network failures and HTTP 429/5xx | 1–10 |
| `max_rows` | `SNOWFLAKE_MAX_ROWS` | Largest row limit of one result; the default request limit is min(500, max_rows) | 1–100000 |

Precedence, lowest first: default, `typeql.json`, `web/.env`, `web/.env.local`,
`.env`, `.env.local`, process environment; the last source that sets a variable
wins, and an empty value leaves the limit to `typeql.json` or the default. Only the
resolved project's `typeql.json` may declare `execution`: it is rejected in
`typeql.local.json` and in a descriptor that redirects with `project`. An invalid
or inconsistent value is a configuration error naming the key and its source.
`typeql doctor` prints every effective value with its source under `execution`,
or the error under `execution.error` with exit status 1. A running Explorer is
stale after a limit changes. Stop it with `typeql --web-stop`.

Snowflake's HTTP 408 and failure code 000630 are final: the statement was
cancelled by its statement limit, or by a smaller warehouse or session limit,
and is not retried. Every execution error after Snowflake accepted the statement
names its `query_id`. Explorer decodes gzip-compressed SQL API result
partitions. If a partition response cannot be decoded or parsed, the error
names the partition and the server log records its HTTP status, encoding,
content type and body size. The CLI compiles SQL but does not execute it.

## Commands

With the SDK's `bin` on PATH, try these in the [example project](examples/).

```sh
typeql sql
typeql sql dimensions/main.lua --json
typeql sql dimensions/main.lua --explain
typeql data-tests
typeql data-tests --sql row_key
typeql inspect project.lua
typeql inspect example.Item --json
typeql preview example.Item --inspect
typeql schema
typeql --web
```

Use `typeql test` in a project with a `spec/` suite. In this SDK run
`make test` or `typeql-check spec.sql_suite` from the repository root
with the development binaries available. The [SQLite history walkthrough](docs/materialization-refresh-history.md)
creates a separate project for `typeql refresh dwh.DEAL_HISTORY --plan`.

To locate a slow saved rebuild, set `TYPEQL_STORAGE_TRACE=1` before the
workspace owner starts in a test project. In `.typeql/workspace-owner.log`,
`typeql-saved-wave` marks the start of each finalization stage and its
elapsed time since finalization began. During cell substitution,
`typeql-cell-wave` counts reselection and evaluation calls and reports the
cumulative time in completed calls as `selection_ms` and `evaluation_ms`.
The remaining elapsed time includes dependency traversal and name updates.
Reports appear at the start, at the end and on the next call after five seconds. Several calls
can concern the same cell. A long individual operation can delay the next
report. Tracing leaves the rebuild deadline unchanged.

### Namespace navigation

In a saved file, hover over `tq.namespace`, `tq.use` or `tq.file_namespace` for
the function's documentation. When the LSP can resolve the namespace, the
hover links to the first publication in each contributing file. Files that
only import or read the namespace are omitted.

For `local shop = tq.use("shop")`, use **Go to Definition** on `"shop"` or
the local `shop` to see those locations. On `use` the same command opens
the SDK function. On `Item` in `shop.Item` it opens that object's declaration.

### Local Explorer

Run `typeql --web` and open the printed URL, or follow **Открыть в TypeQL**
in a hover or completion. The LSP requests Explorer in the background on
the first editor read. The link appears when startup finishes. The project
catalog at `/` searches public dimensions, metrics and saved Lua files.
The default origin is `http://localhost:4310`. Set `PORT` to choose a
different starting port. If busy, Explorer tries the next nine ports.

| Path | Opens |
| --- | --- |
| `/m/example.Item` | Current dimension |
| `/metric/example/adjusted` | Current metric or a choice of declaration domains |
| `/metric/shop/total/shop.Deal` | Metric on a particular named domain |
| `/m/project.lua` | Returned dimension of a saved query file |
| `/code` | Saved project sources |

Append `?view=data` to a declaration URL to open **Данные**. A data view
compiles the saved declaration in its file scope and runs parameter-free
SQL immediately. A metric shows its own column on the exact declaration
domain. A dimension shows its directly visible metrics. Opening a description
or graph does not execute SQL. The generated SQL is available even if the
connection fails. A successful result shows the statement used by the reader.
Search, row windows, column visibility and chart settings operate on the
loaded rows. Requesting more rows runs a new query subject to `execution.max_rows`.

Use the short paths within an authenticated tab. The exact declaration link
in LSP (`/c/…`) also pins the cell and rejects a replaced declaration. Explorer
keeps the launch key in a URL fragment, removes it on entry and uses tab
storage when available. Start a fresh session with `typeql --web-start` or
a new editor link. Never share a URL containing `#typeql-token`.
`TYPEQL_EXPLORER_URL` and `TYPEQL_EXPLORER_TOKEN` select another Explorer.
`TYPEQL_EXPLORER_AUTOSTART=0` disables the LSP startup request.

Explorer is a separate local client of the workspace owner. Only the client
needs the database connection settings. To change them, run `typeql --web-stop`
and reopen Explorer. The model owner and LSP stay available. Stopping the
owner also closes its Explorer. Local discovery uses the private
`.typeql/explorer.json` while the client is running.

For a configured Snowflake client, **Данные → Обновить подключение** creates
a fresh HTTP client and authorization cache with the current settings.
Running queries keep their client. If local setup fails, Explorer keeps the
previous client for new requests too. The action sends no SQL and leaves
external secret lookup and database access checks until the next request.
To load changed environment variables, use `typeql --web-stop` and reopen
Explorer with the new environment.

Inspection addresses a saved file's returned dimension or a namespace-qualified
name. Use a returned filtered dimension to inspect a subset. The legacy
`--filter` flag and Explorer benchmark were removed.

`typeql --run` resolves the script and its relative file operations from the calling
directory; model modules and runtime data still use the resolved project root.
`typeql refresh --help` describes how to select a consumer executable and access
scope. A target run requests a write. `--plan`, `--recover PLAN_ID` and
`--verify-release [--expect ID]` are read-only. Exit code 3 on ingestion
means the reported prefix committed and more batches were available.

The schema commands consume explicit declarations/catalogs. They do not connect
to a database to generate models. `typeql schema` lists each saved table with its
fields; a table whose binding is invalid is listed with `skipped` and its cause.
Test modules register `describe`/`it` callbacks;
Rust owns execution/reporting and isolates each module in a fresh Lua process.
SQL fixtures return named groups `{project,tables,queries,rows,expected,bindings}`; Rust
exports metadata/SQL and checks seeded results. Optional `bindings` maps SQL
parameter names to values (including arrays for set parameters); each fixture owns
its inputs and expected rows. The SQL adapter is a development
binary and is not linked into the normal CLI/LSP/HTTP binary.

## Distribution

The complete SDK is a relocatable directory containing the typeql executable with
embedded Lua, Lua SDK sources, prebuilt Angular and editor artifacts. The Rust
workspace owner manages the database and delegates model execution to a Lua
worker. Saved-model requests from CLI, LSP and HTTP wait for pending changes
to be built, then read the published model without executing Lua. Set
`TYPEQL_SOURCE_REVISION` to the exact source commit and run
`cargo run --manifest-path tools/typeql-dev/Cargo.toml -- package`.
The resulting `dist/typeql-OS-ARCH` includes version metadata and SHA-256 checksums.
Users of a built package need the binary's platform libraries, but no Lua, Cargo,
Node or Python. Build and verify each package on its target host. External Lua
interpreters, LuaRocks and third-party Lua C modules are unsupported.

Before publishing versioned platform archives, select an explicit redistribution
license and pass acceptance on each target host. Windows/macOS are supported in
source; their native builds and packages have not yet been verified.

## Tests

`make check`, `make layout-check`, `make web-check` are Unix conveniences.
The equivalent portable Cargo/npm commands above are authoritative.
Use TYPEQL_TEST_PACKAGE to run the layout integration against a packaged SDK.
Frontend development can test an explicit external consumer using
`npm --prefix web run test:consumer -- /absolute/consumer`.
Consumer tests live in its `tests/web/server` and `tests/web/e2e` directories;
they are never a dependency of this repository's normal checks.
An optional external Rust HTTP contract is selected at build time with
TYPEQL_HTTP_CONTRACT and at runtime with TYPEQL_TEST_PROJECT.

### Local SDK store

For routine development compile the changed targets, test the affected behavior
and [integrate without the full gate](docs/merge-gate.md#integrating-a-saved-change).
The local queue integrates parallel work into `development`. Build a local
package only on explicit request. A single build can cover multiple commits
and is available for testing before the release PR passes the remote gate.

For a requested local build, select the current development revision.
Use a clean leased workspace at the exact merged revision returned by
`submit_status`. Set `REVISION` to that full commit ID. Verify that the
workspace base matches it and the source diff is empty. Prepare current
[Angular assets](#build-from-source) if needed. Run these commands in the
leased copy, with the workspace process helper when required.

```sh
set -eu
test -n "$REVISION"
export TYPEQL_SDK_STAGE_REVISION="$REVISION"
typeql_dev() { cargo run --manifest-path tools/typeql-dev/Cargo.toml -- "$@"; }
typeql_dev zed
typeql_dev build
typeql_dev sdk stage "$REVISION"
```

Recheck the local `development` bookmark before promotion. If a newer implementation
has already landed, build that revision in its own clean copy. Never roll
the store back over a newer release. For the current revision, finish with

```sh
typeql_dev sdk promote "$REVISION"
typeql_dev sdk verify "$REVISION"
```

Verify the store link and release the build workspace without submitting
an empty change. If the exact revision is already installed, verify it.

The store root is `TYPEQL_SDK_STORE`, else `$XDG_DATA_HOME/typeql/sdk`, else
`~/.local/share/typeql/sdk`:

```text
install.sh            installer (sh, GNU coreutils, find, awk, grep, jq and flock)
main -> REVISION      compatibility link to the latest local development package
consumers             typeql.lock files registered by install.sh
.staging/REVISION/    built and verified, awaiting promotion
REVISION/             immutable: store.json, SHA256SUMS, sdk/ (the package)
```

The store's `main` link is a local installer convention. It can point to
a development commit before the release PR reaches GitHub `main`. Pin an
exact revision when testing. The PR gate never promotes a test merge.

The release executables embed the SHA-256 of `checksums.json` for their
revision. The manifest authenticates `sdk.json`, Lua and Explorer assets.
`SHA256SUMS` in the SDK store also covers the executables and editor files.

Pruning keeps `main`, the five most recently promoted revisions (`--keep N`)
and every revision pinned by a registered `typeql.lock`. Stale, unpinned
staging entries expire after a day. Missing, unreadable or malformed registered
locks stop cleanup before it removes any revision. Installation, promotion
and pruning reject duplicate JSON keys, including escaped or nested names.
For a version 1 lock they also verify the manifest digest. A legacy pin with
only a revision still protects a local package. Server releases require the
complete version 1 lock. Restore a broken lock, or remove
only its exact line from `consumers` if the project was retired. Serialize manual
edits with the same exclusive `flock` on the store directory. `typeql-dev sdk list`, `verify REVISION` and `prune`
inspect and maintain the store.

Install the revision pinned by a consumer:

```sh
~/.local/share/typeql/sdk/install.sh --lock typeql.lock .typeql/sdk-main
```

Installation, promotion and cleanup use the same exclusive store lock.
The installer checks `SHA256SUMS` and the SDK revision, prepares a copy next
to the destination and registers the consumer before replacing its directory.
A failed replacement restores the previous SDK. If restoration fails too,
the installer prints the preserved backup path. After a hard interruption,
check the sibling `.typeql-sdk-install.*/old` directory before retrying.
A registered lock can conservatively retain a revision after a failed install.
The installer never builds missing revisions.

### Install a pinned source revision

On a machine without that store, obtain the source from the consumer's
`typeql.lock` using your version-control client. Select the exact full
`revision` in a fresh SDK directory. In that directory run

```sh
rustup target add wasm32-wasip2
npm --prefix web ci
npm --prefix web run build
cargo run --manifest-path tools/typeql-dev/Cargo.toml -- build
```

Set `TYPEQL_SOURCE_REVISION=EXACT_COMMIT_ID` in your shell (PowerShell uses
`$env:TYPEQL_SOURCE_REVISION`), then run the package command above. Move the
resulting complete directory to your installation location and add its `bin`
to PATH. Keep the previous complete directory to roll back; replace the SDK
as a unit. Commands compare the revision built into their executable with
the SDK manifest and the consumer lock. Each process verifies the Lua sources
once. Explorer verifies the web bundle at startup. `typeql doctor` identifies
the active SDK.

### Model source layout

Every saved Lua file under the resolved `typeql.json` directory is part of the
model, including subdirectories. Service directories and the installed SDK are
excluded. Model files have a global `tq` and no `require`. Publish a Lua helper as
`tq.namespace('acme.helpers').build = function(...) ... end`, then import its
namespace at file scope with `local helpers = tq.use('acme.helpers')` and call
`helpers.build(...)`. Use `typeql sql FILE.lua` to compile the returned view
from a particular file. With the path omitted, SQL displays `project.lua`.
Use [`--max-lag`](#storage-and-freshness) to limit the lag of selected tables.
Use `--explain` to append SQL comments describing table choices. Each explanation
shows the requested values, selected tables and rejected alternatives.

See the Lua guide to [values, constants and source dimensions](docs/lua-values.md).
For a finite set of inline rows, use [`tq.catalog`](docs/reverse-sources.md#конечный-каталог),
bind columns to formulas and publish the resulting local table in a namespace.
