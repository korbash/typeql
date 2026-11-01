# Change propagation

An editor edit immediately makes affected objects unavailable to semantic readers.
A writer wave then checks their saved input versions, executes the necessary Lua
units, and publishes each completed unit. The saved builder and private contexts
use the same graph and proof algorithm.

The wave has explicit boundaries: select source inputs, publish changed modules,
select and execute construction recipes, check dependent values, then publish
their results. Each phase reads the graph produced by the preceding commit.
Rust owns work selection, input proofs, dependency ordering and cycle detection.
Lua executes the selected unit and exports its SDK descriptors. The worker does
not retain a speculative plan for a later phase.

## Selecting source inputs

Tree-sitter token streams distinguish semantic edits from comments and whitespace.
The token diff retains independent edits and bounds the cost of large rewrites.
`sources.regions` stores the statement interval, source fingerprint and owner of
an observed declaration, including named fields inside table constructors.
`sources.by_file` selects the intervals of the edited
module. An edit inside a declaration invalidates that input and its reverse
transitive dependents. An edit outside observed declarations, invalid syntax or a
missing file invalidates the module's declaration inputs conservatively.

Positions are presentation data. A token-equivalent source keeps its canonical
semantic anchor; reads and writes map line and byte positions between that anchor
and the current text. This includes native binding ranges and function line
ranges. Trivia therefore needs no semantic execution or model writes.

File observations are cached within one command after checking their filesystem
stamp. Validation at publication still verifies the observed inputs. Source
analysis is shared across declarations of the same module. Neither repeated
observations nor commit validation decode every stored source body.
The transport shares source fingerprints across disposable Lua VMs, keyed by
the observed byte digest and read mode. It still reads and validates actual bytes.
The scheduler seeds its module policies from saved native metadata after verifying
the current byte digest. A leaf edit does not reparse every unchanged Lua module.

## Readiness and proofs

`objects.readiness` is the authority for each object's readiness. Zero means
current, one means dirty, and higher values identify successive editor signals.
`objects.dirty_index` is a derived work index. Object payloads contain no readiness
field, and published models do not own independent copies of readiness flags.

Invalidation visits reverse dependencies and writes flags without copying model
bodies. Input proofs record semantic versions separately. If those versions still
match, a writer clears the flag without executing Lua or rewriting the object.
A semantic no-op can execute its module while writing zero declaration rows.

A transaction retains the layer on which it began. At commit it incorporates
newer signal generations from the shared publication; completing an older unit
cannot erase an edit which arrived during that unit. Readers trust current flags
and never repair a dirty graph themselves. While an input signal holds the
publication lock, readers report `preparing` without waiting for that traversal.
The adapter tags requests with their input revision and applies signals on its
background queue. Until that revision is acknowledged, semantic requests report
`preparing`; an older acknowledgement cannot expose a newer unprocessed edit.

Missing names have presence inputs in `names.inputs` and `names.versions`.
Creating or removing a binding changes that input and wakes unresolved consumers.
Deleted declarations retain tombstones and invalidate their dependents; restoring
the declaration can reuse its identity.

## Executing modules

Modules reuse clean Rust export descriptors for `require`. Exported construction
functions have saved application recipes. Their project arguments are handles;
their result identities and other inputs are checked independently of the whole
project catalogue. A change wave executes construction recipes before loading the
project registry, allowing unchanged results to cut off propagation before a
parent needs execution.
The registry retains its factory's identity, separating that factory's value
captures from imported constructor handles when checking changed module inputs.

Construction recipes hash the returned SDK handle independently of their input
proof lists. Ordinary applications hash the returned value. Stable source symbols
and named model plan identities preserve internal references when a module is
replayed outside the original factory's construction order.

Source binding and result publication stay inside the child's input group. Their
file reads must not flatten into the factory's construction inputs. The ordinary
supported update executes the edited module and its affected saved calls without
calling the project factory again.

Project declarations and mutable project members have per-member directories.
Replacing a model owned by a replayed call does not serialize the entire project;
a different owner or a second definition in the same call remains a duplicate.
Recipes retain their owned outputs so omitted declarations and project members
can be removed. Reference containers retain identities without turning all their
members into value dependencies. Ordinary value dependencies retain their
semantic hashing rules.
Appending a declaration in a restored project uses a local overlay; it does not
load the existing project catalogue to obtain its length. Captured statement
locations preserve declaration identities across Lua tail calls.

A declaration's current application carrier and source position are separate
metadata rows. Rebasing a carrier or moving a declaration does not rewrite its
semantic payload. Appending a lowered field retains the existing field handles.

Unsupported effects, dynamic imports and captures remain conservative. Module
policy records its reasons, and a warm factory fallback records `factory.fallback`
in the journal. A failed or interrupted recipe retains dirty work; independent
recipes can still progress. Work is ordered by its dependencies and unchanged
outputs stop further execution.
Construction and ordinary calculations share one dependency graph. Phase
selection happens after ordering and failure propagation, preserving dependencies
between work kinds. Cycles are reported by the phase which owns the affected work.
Metadata revalidation uses a dependency queue and retains observed inputs when
resealing a descriptor. Blocked records do not require another scan after every
successful neighbour. A completed dirty pass can be reused between writer units
until a graph write or a new editor signal changes its epoch.
Module and construction selection check only their reachable input proofs.
Runtime outputs wait until construction has settled, so a blocked output graph
is not walked once before its producer and again after it. Version caches evict
changed IDs using persistent-map differences; a readiness signal changes no
cached semantic hash by itself.

## Publishing sparse layers

Layer rows use persistent ordered maps with the same key ordering as redb.
Snapshots share unchanged map nodes. Byte and record accounting use map
differences. A unit compacts only its changed keys, without sorting or traversing
all private rows.
An exact key/value membership index for each multimap keeps individual edge
updates independent of the number of a shared input's dependents. These derived
indexes are maintained in the same saved transaction as their source edges.
Immutable base snapshots share typed redb table handles; inspecting an edge does
not reopen and validate the same table repeatedly.

Saved publications record changed table keys in `publications.keys`. A context
adopting a newer base reconciles those keys and invalidates their semantic roots.
It does not compact its entire private layer. Source-owned object and module
indexes also allow missing-file handling without scanning every model payload.
Input inventories contain hashes and paths; only changed files load source bodies.
Module source versions use shared immutable metadata rows, separate from export
payloads, so a trivia update does not copy each unchanged module descriptor.
Explorer derives its graph when requested. A semantic publication invalidates an
older derived graph without enumerating the project during each edit wave.

## Verification

The ordinary gate includes generated modules with 2,000 declarations. Full checks
include 200 modules with 20,000 declarations and report warm leaf latency in
release mode. Functional correctness is checked independently of that latency;
the separate strict performance test retains the target of at most one second.
The scenarios also cover trivia, a semantic
no-op, a helper affecting two of one hundred declarations, and deletion/restoration
with dependent diagnostics. Unit tests cover token selection, transitive
invalidation, unresolved names, independent failures and an edit arriving during
an older unit.

A separate isolated release check compares the median commit time of one changed
record and one edge of a shared input in layers containing 2,000 and 20,000 records.
The larger layer may add at
most twenty percent. Structural tests additionally verify snapshot isolation,
unchanged payload sharing and incremental accounting at both sizes.

Wave counters report `marked`, `checked_without_execution`, `models_recomputed`,
`models_checked_without_execution`, `model_writes`, `object_writes`,
`modules_executed`, `recipes_executed` and `factories_executed`. The journal keeps
these counts together with unit durations and explicit fallback reasons.

Run the full checks with:

```sh
cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- check
```

Run the strict latency target separately:

```sh
cargo test --release --manifest-path app/Cargo.toml --lib change_propagation_latency_target -- --ignored --test-threads=1 --nocapture
```
