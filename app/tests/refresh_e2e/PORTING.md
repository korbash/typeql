# Porting refresh tests to state deliveries

Temporary handoff for the test porter. Delete this file when the port is complete.
Compare the original scenarios at `cf2ff1dc` with the removal at `faf53d38` and
the tests already in this base. **Port** means preserve the behaviour. Many
suites already run here. Compare their individual cases with the original
before adding anything. Keep the seeds, assertions, cut points, crash
injection and independent calculations. Use plan jobs, receipts and observed
rows as evidence. Avoid matching SQL text or entire diagnostics.

## Worked example

Read [differential.rs](differential.rs) and [fixture.rs](fixture.rs).
`Case::new(MODEL)` creates the project, registry and raw families USERS and
DEALS. Add fixture payload columns before the first delivery. In the model
declare each branch on `tq.history`, include exactly one `State("deleted")`,
and bind the state, version and batch roles on `<TABLE>_HISTORY` with
`changes`. Put `refresh` on the projection over `H:current()` and on downstream
formulas. Keep the original metric domains and grouping.

| Original operation | State fixture |
|---|---|
| Insert or update | Insert the complete live row with `_batch_id`, `id` and all payload columns. Omit `revision`. For DEALS use `c.stage(batch, &[Deal(id, buyer, amount, status)])`. |
| Sequence within a batch | Insert in scenario order. The fixture allocates revision 1 then successive revisions **per ID**, counting live and deleted rows across batches. |
| Delete | `c.delete("DEALS", batch, id)` appends to DEALS_DELETED. A subsequent live row returns the fact. |
| Initial or replacement snapshot | Deliver a delta. When replacing a population, explicitly delete missing IDs. In differential steps 1 and 4 every ID gets a new state. |
| Register delivery | `c.draft("DEALS", batch, breaking)` writes a draft, including for an empty batch. Call `c.run("DEALS_HISTORY", &[])` to accept. `c.publish("DEALS", batch, breaking)` does both. |
| Refresh consumer | `c.run("DEALS", &[])`, then run each dependent target only at its original cut. `c.ingest(batch, breaking, &deals)` combines staging, acceptance, current refresh and comparison for the standard DEALS model. |
| Expected state | Use `c.compare` against raw `live_users` or `live_deals`. The views select the highest published revision and exclude a winning deletion. Keep a separate raw calculation for the derived result. |

For example, after `let c = super::initial();` the next batch can touch
both branch tables.

```rust
c.delete("DEALS", 2, 17);
c.stage(2, &[Deal(17, 7, Some(1), "paid"), Deal(18, 7, None, "pending")]);
c.publish("DEALS", 2, false);
c.run("DEALS", &[]);
c.check_deals();
```

For another two-branch fixture use `c.family(table, fields)` with a leading
comma on nonempty field lists. For additional physical formats use
`c.register_schema(source, schema_version, version, physical_table, mapping)`
and insert explicit revisions into those tables. The default live and
Deleted tables use schema versions 2 and 1. Their automatic revision allocator
only sees this default pair, so supply explicit positive revisions across
all tables when mixing in another format. For late arrivals, repeated pairs
or a nonstandard model, see [revisioned/supplier.rs](revisioned/supplier.rs).
All paths share the producer in `app/examples/support/history.rs`. It reads
SCHEMAS in schema-version order, hashes nonempty tables and writes a single
draft per batch. Finish raw transactions before calling it.

The differential oracle follows both mentor and sponsor through raw joins.
It runs seeds 17 and 103 over 20 users and six steps, comparing scores at
every cut or only at 1, 3 and 6. Do not replace these comparisons with
another query against the managed targets.

## Inventory

The prototype uses complete affected-group recomputation for all six aggregates.
Do not add merge plans, new scheduling or static append-only optimizations
to this port. Other families may arrive before or after a reference. There
is no acceptance failure for an absent or deleted target. Independent data
tests and query results through references are still useful. The adapter
changes for this decision belong to checkpoint 2d.

### Files in app/tests/refresh_e2e

| Original file or module | Verdict | Coverage to keep or reason |
|---|---|---|
| backlog.rs | port | Numbered batches including empty ones, breaking and delayed consumption. No ingestion prefix limit. |
| candidates.rs | port | Empty journals, changed slots and affected group bounds. |
| catalog_fk.rs | behaviour removed | Publication no longer checks links against another table. Keep the catalogue reader fixture in release.rs. |
| differential.rs | port | Worked example above, both seeds and both schedules. |
| fact_contracts.rs | port | Version branches, conditional fields, late states and physical mapping changes. |
| fact_contracts.rs reference rejection | behaviour removed | Cross-family existence and deletion restrictions are out of scope. |
| fact_contracts.rs operation arrival rules | behaviour removed | No mandatory ingestion timestamp or first-operation identity. |
| fact_impact.rs | port | Conditional inputs, reference changes and group membership. |
| fallback.rs | port | Invalid selected evidence and inconsistent intermediate heads. |
| fk_rules.rs | behaviour removed | Incoming and outgoing links no longer gate publication. |
| generated.rs | port | Generated streams, windows, aggregates, delayed consumption and replay. |
| history.rs | port | Conditional facts, verification, report and cost evidence. |
| migration_equations.rs | port | Retained equations, nullable values and predicate domains. |
| migrations.rs | port | Changing formulas, groups, columns and overloads without input events. |
| nested.rs | port | Named hops, related values, filters and both sides of moved groups. |
| numeric.rs | port | Numeric observation classes, nulls, keys and full aggregate comparisons. |
| numeric.rs old snapshots and receipts | behaviour removed | No legacy snapshot repair or wire compatibility. |
| portability.rs | port | SQLite and emulated Snowflake observations. |
| producer.rs | port | Invisible drafts, gaps, publication boundaries and independent audit. |
| release.rs | port | Closed copies, physical bindings, cutover and recovery. |
| schema_policy.rs | port | Format transitions, approval identity, rollback, replay and nullability. |
| schema_policy.rs supplied aggregate | behaviour removed | Only a history can declare changes. |
| singleton.rs | port | Read-only optional singleton and formula-derived Unit, including a NULL row versus no row. |
| singleton.rs supplied rows | behaviour removed | Operation-fed singleton snapshots no longer exist. |
| fact_migrations.rs | port | Also check revisioned/reset.rs for accepted states, ownership, mappings and generation transfer. |
| recovery.rs | port | Preserve retry, lost replies, predecessor evidence and failed commits. |
| fixture.rs and example.rs | port | Reuse the shared producer and current projection. No second operation decoder. |
| revisioned.rs and revisioned/scheduler.rs rejection cases | behaviour removed | Neither missing buyers nor referrers block delivery. Preserve positive delivery order and timer cases. |

### Other deleted modules and related coverage

Paths are relative to the repository. Where a parent file survived, the
entry identifies the affected tests inside it.

| Original path | Verdict | Coverage to keep or reason |
|---|---|---|
| app/examples/refresh_sqlite/discovery/tests/deliveries.rs | port | See tests/states/deliveries.rs and discovery/states/tests.rs for formats, hashes, nullability and identifiers. |
| app/examples/refresh_sqlite/discovery.rs inline tests | port | Ordinary fingerprints, physical names, keys and publication atomicity. |
| app/examples/refresh_sqlite/history/tests.rs | port | Time precision, identity, retained copies, generation boundaries and verification in states.rs and revisioned/reset.rs. |
| app/examples/refresh_sqlite/tests/approvals.rs | port | See tests/states/approvals.rs for approval withdrawal, replay and ownership. |
| app/examples/refresh_sqlite/tests.rs and tests/states.rs | port | Recovery, concurrency, cut composition, aliases and generation evidence. |
| app/examples/refresh_sqlite/tests/states/publication.rs and publication/probes.rs | port | Atomic publication, bounded lookups, replay and draft isolation. |
| app/src/connectors/snowflake/ingest/draft/tests.rs pending probes | behaviour removed | No pending prefix, snapshot coverage or separate ingest step. |
| app/src/connectors/snowflake/ingest/draft/tests.rs accepted pairs | port | Retain collision and mapping coverage through the single acceptance path. |
| app/src/connectors/snowflake/publish/tests.rs and registry.rs | port | Delivery time, exact replay, metadata and approval checks. |
| app/src/connectors/snowflake/registry/draft.rs pending formats | behaviour removed | There is no published but unaccepted boundary. |
| app/examples/measure_refresh.rs input series | port | Group sizes and equivalent recomputations with state inputs. |
| app/src/model_builder/callable_rebuild_tests/automatic_storage/managed.rs | port | Published schema policies and incremental consumer selection. |
| app/src/model_builder/callable_rebuild_tests/cost_selection/scoped.rs and scoped/fact_contracts.rs | port | Cost observations, domain membership and independent contracts. |
| app/src/server/scheduler/refresh.rs ingestion scheduling | behaviour removed | Acceptance has no separate scheduler cursor. |
| app/tests/cli/refresh.rs | port | Supported CLI options and read-only planning. |
| core/src/module_graph/tests.rs and tests/facts.rs | port | History declarations, binding coverage and rejection of non-history changes. |
| core/src/refresh/migration/tests.rs and tests/revisioned.rs | port | Column copies, physical formats, predicates and generation continuity. |
| core/src/refresh/plan/definition.rs compatibility fingerprint | behaviour removed | No compatibility with operation-era plans. |
| core/src/refresh/plan/tests.rs | port | Consumer proofs, schema policy, identity and stale inputs. |
| core/src/refresh/plan/tests/fact_identity.rs | port | Recovered key, carrier and condition coverage. |
| core/src/refresh/plan/tests/fixed_reset.rs | port | Fixed roles and verifying retained equations. |
| core/src/refresh/transitions/tests.rs | port | Existing transition proofs, condition arguments and reference stability. |
| core/src/refresh/transitions/finite.rs and graph enumeration tests | behaviour removed | Finite operation transition restrictions were deleted. All revisions including resurrection are allowed. |
| core/src/sql/data_tests/integrity.rs | behaviour removed | Operation-specific helper. Independent state checks remain in data_tests/history. |
| core/src/sql/data_tests/fact_predicate/tests.rs and history/tests.rs | port | Independent audits of conditions, membership, links and repeated pairs. |
| core/src/sql/refresh_input/tests.rs operation normalization | behaviour removed | No operation masks, sequence validation, snapshot paths or supplied singleton patches. |
| core/src/sql/refresh_input/history/tests.rs | port | Physical carriers, repeated pairs, several formats and both dialects. |
| core/src/sql/refresh_integrity/tests.rs and history/delivery/tests.rs | port | In-family inverse uniqueness on current winners. |
| core/src/sql/refresh_integrity cross-family and pending probes | behaviour removed | Neither reference existence nor a pending prefix is checked at acceptance. |
| core/src/statistics/verification/tests.rs | port | Exact predecessor chain and verification evidence. |
| core/src/storage/bindings/fact.rs inline tests | port | Version declarations, descendants and Unit ownership where supported. |
| protocol/src/refresh/schema/decision/tests.rs | port | Native numeric and Snowflake carriers. Mapping cases also belong in history/schemas.rs. |
| protocol/src/refresh/tests/facts.rs | port | See tests/history/facts.rs for owners, aliases, copies and retained predicates. |
| protocol/src/refresh/tests/schemas.rs | port | See tests/history/schemas.rs for decisions, exact fields, format changes and approval boundaries. |
| protocol/src/refresh/tests/history/delivery.rs | port | Ordered delivery, approval pinning and physical mapping decisions. |
| protocol/src/refresh/tests.rs | port | Position, evidence, replay, counters and receipt validity for supported states. |

Run builds and tests through `jj-workspace-exec` in the assigned copy. Build
the app binaries and examples before running the integration target.
